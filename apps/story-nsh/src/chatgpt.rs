//! The ChatGPT connection behind the `chatgpt` story engine: what the
//! settings screen shows, the browser sign-in flow, and the one token source
//! every Responses provider in this process shares.

use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, OnceLock, PoisonError},
    time::Duration,
};

use nsh_core::prelude::*;
use serde::Serialize;
use story_provider::{
    ChatgptCredentials, ChatgptOAuthEndpoints, ChatgptRegistration, ChatgptTokenSource, OAuthError,
    PendingAuth, bind_callback, exchange_code, invalidate_authorizations, load_or_create_host_id,
    registration_from_callback, wait_for_callback, with_authorizations,
};
use tokio_util::sync::CancellationToken;

const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(600);

/// Opens the browser on the authorize URL; answers whether it did. The
/// platform opener is not `Send`, so callers run it where they were spawned.
pub type UrlOpener = Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = bool>>> + Send + Sync>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    None,
    Pending,
    Connected,
    Error,
}

/// What the settings screen shows. `url` is only set when the browser could
/// not be opened, so the authorize URL never reaches the UI otherwise.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Connection {
    pub status: Status,
    pub email: Option<String>,
    pub sharing: bool,
    pub url: Option<String>,
    pub error: Option<String>,
}

pub fn current() -> Connection {
    credentials().map_or_else(Default::default, |credentials| connected(&credentials))
}

fn connected(credentials: &ChatgptCredentials) -> Connection {
    Connection {
        status: Status::Connected,
        email: credentials.email.clone(),
        sharing: credentials.sharing_enabled(),
        url: None,
        error: None,
    }
}

pub fn credentials() -> Option<ChatgptCredentials> {
    ChatgptCredentials::load(&crate::dirs::chatgpt_auth_path())
}

type SharedSource = Option<(u64, ChatgptTokenSource)>;
static SOURCE: OnceLock<std::sync::RwLock<SharedSource>> = OnceLock::new();

/// Every provider (the live session and model discovery) draws from one
/// credential record, so a rotated refresh token is never missed by a copy.
/// The record is rebuilt whenever the authorization epoch moves on.
pub fn shared_token_source(credentials: ChatgptCredentials) -> ChatgptTokenSource {
    let slot = SOURCE.get_or_init(|| std::sync::RwLock::new(None));
    let epoch = story_provider::auth_epoch();
    // Lookup and creation under one write lock: concurrent callers in the
    // same epoch must all land on the same record.
    let mut slot = slot.write().unwrap_or_else(PoisonError::into_inner);
    if let Some((created, source)) = slot.as_ref()
        && *created == epoch
    {
        return source.clone();
    }
    let source = ChatgptTokenSource::new(
        credentials,
        crate::dirs::chatgpt_auth_path(),
        ChatgptOAuthEndpoints::default(),
        reqwest::Client::new(),
    );
    *slot = Some((epoch, source.clone()));
    source
}

/// Forgets the tokens but keeps the host id and the issued client, so the
/// next sign-in reauthorizes the same registration instead of adding another.
/// Retires every live token source first; a refresh that started earlier
/// waits for this and then finds itself revoked.
pub async fn sign_out() -> Result<(), String> {
    let removed = with_authorizations(|| {
        invalidate_authorizations();
        std::fs::remove_file(crate::dirs::chatgpt_auth_path())
    })
    .await;
    if let Some(slot) = SOURCE.get() {
        *slot.write().unwrap_or_else(PoisonError::into_inner) = None;
    }
    match removed {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("로그인 정보를 지우지 못했어요: {e}")),
    }
}

/// How a sign-in attempt ended. `Cancelled` means the attempt was cancelled
/// or replaced: nothing was stored and the caller owns the screen state.
#[derive(Debug, PartialEq)]
pub enum SignInOutcome {
    Connected(Box<ChatgptCredentials>),
    Cancelled,
    Failed(String),
}

/// Runs the browser sign-in end to end, reporting progress on `view`. The
/// final state is written unless the attempt was cancelled, in which case
/// the caller owns the screen.
pub async fn sign_in(view: Signal<Connection>, cancel: CancellationToken) -> SignInOutcome {
    let opener: UrlOpener =
        Arc::new(|url| Box::pin(async move { nsh_core::element::open_url(url).await }));
    sign_in_with(
        &ChatgptOAuthEndpoints::default(),
        move |connection| view.set(connection),
        opener,
        cancel,
    )
    .await
}

/// The flow behind [`sign_in`] with explicit endpoints and opener. Reports
/// `pending` while the browser is out and the final state on success or
/// failure; a cancelled attempt reports nothing more.
pub async fn sign_in_with(
    endpoints: &ChatgptOAuthEndpoints,
    progress: impl Fn(Connection) + Sync,
    open_url: UrlOpener,
    cancel: CancellationToken,
) -> SignInOutcome {
    let outcome = run_sign_in(endpoints, &progress, &open_url, &cancel).await;
    match outcome {
        Ok(credentials) => {
            progress(connected(&credentials));
            SignInOutcome::Connected(Box::new(credentials))
        }
        Err(SignInEnd::Cancelled) => SignInOutcome::Cancelled,
        Err(SignInEnd::Failed(error)) => {
            progress(Connection {
                status: Status::Error,
                error: Some(error.clone()),
                ..Default::default()
            });
            SignInOutcome::Failed(error)
        }
    }
}

enum SignInEnd {
    Cancelled,
    Failed(String),
}

type SignInResult = Result<ChatgptCredentials, SignInEnd>;

/// Every await after the browser opens is cancellable, and the credentials
/// are stored only while this attempt is still the live one: a cancel or a
/// sign-out that raced the exchange must never be undone by a late save.
async fn run_sign_in(
    endpoints: &ChatgptOAuthEndpoints,
    progress: &(impl Fn(Connection) + Sync),
    open_url: &UrlOpener,
    cancel: &CancellationToken,
) -> SignInResult {
    let start_epoch = story_provider::auth_epoch();
    let failed = |error: String| SignInEnd::Failed(error);
    let host_id = load_or_create_host_id(&crate::dirs::chatgpt_host_path())
        .map_err(|e| failed(format!("기기 ID를 저장하지 못했어요: {e}")))?;
    let saved = ChatgptRegistration::load(&crate::dirs::chatgpt_client_path());
    let previous = credentials();
    let (listener, port) = bind_callback()
        .await
        .map_err(|e| failed(format!("로그인 응답을 기다릴 수 없어요: {e}")))?;
    let pending = PendingAuth::new(port);
    let url = pending.authorize_url(&host_id, saved.as_ref(), previous.as_ref(), endpoints);
    let opened = open_url(url.clone()).await;
    if cancel.is_cancelled() {
        return Err(SignInEnd::Cancelled);
    }
    progress(Connection {
        status: Status::Pending,
        url: (!opened).then_some(url),
        ..Default::default()
    });
    let callback = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(SignInEnd::Cancelled),
        callback = wait_for_callback(listener, &pending, SIGN_IN_TIMEOUT) => {
            callback.map_err(|e| failed(describe(e)))?
        }
    };
    let registration = registration_from_callback(&callback, &host_id, saved.as_ref())
        .map_err(|e| failed(describe(e)))?;
    registration
        .save(&crate::dirs::chatgpt_client_path())
        .map_err(|e| failed(format!("등록 정보를 저장하지 못했어요: {e}")))?;
    let http = reqwest::Client::new();
    let credentials = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(SignInEnd::Cancelled),
        exchanged = exchange_code(&pending, &callback, &registration, endpoints, &http) => {
            exchanged.map_err(|e| failed(describe(e)))?
        }
    };
    with_authorizations(|| {
        if cancel.is_cancelled() || story_provider::auth_epoch() != start_epoch {
            return Err(SignInEnd::Cancelled);
        }
        // A new login retires every token source of the previous session.
        invalidate_authorizations();
        credentials
            .save(&crate::dirs::chatgpt_auth_path())
            .map_err(|e| failed(format!("로그인 정보를 저장하지 못했어요: {e}")))
    })
    .await?;
    Ok(credentials)
}

fn describe(error: OAuthError) -> String {
    match error {
        OAuthError::Network(_) => {
            "OpenAI에 연결하지 못했어요. 네트워크를 확인하고 다시 시도하세요.".into()
        }
        OAuthError::Timeout => "로그인이 시간 안에 끝나지 않았어요. 다시 시도하세요.".into(),
        OAuthError::Cancelled => "로그인을 취소했어요.".into(),
        OAuthError::Denied(_) => {
            "ChatGPT 플랜 사용이 허용되지 않았어요. 다시 시도하고 'Use your ChatGPT plan'을 허용하세요.".into()
        }
        OAuthError::Revoked => "로그인이 해제되었어요. 다시 로그인하세요.".into(),
        OAuthError::PlanWithdrawn => {
            "ChatGPT 플랜 사용이 더 이상 허용되지 않아요. ChatGPT 설정의 사용량에서 다시 허용하세요.".into()
        }
        OAuthError::Identity(detail) => format!("계정을 확인하지 못했어요: {}", brief(&detail)),
        OAuthError::Protocol(detail) if detail.contains("invalid_grant") => {
            "인증 코드가 만료되었어요. 다시 시도하세요.".into()
        }
        OAuthError::Protocol(detail) if detail.contains("registration incomplete") => {
            "등록이 완료되지 않았어요. 다시 시도하세요.".into()
        }
        OAuthError::Protocol(detail) => format!("로그인을 처리하지 못했어요: {}", brief(&detail)),
        OAuthError::Io(e) => format!("로그인 정보를 다루지 못했어요: {e}"),
    }
}

/// One line, at most 160 chars: server bodies never reach the screen whole.
fn brief(text: &str) -> String {
    let mut line: String = text
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if line.chars().count() > 160 {
        line = line.chars().take(160).collect();
    }
    line
}

#[doc(hidden)]
pub fn client_path_for_tests() -> PathBuf {
    crate::dirs::chatgpt_client_path()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_credentials() -> ChatgptCredentials {
        ChatgptCredentials {
            email: Some("me@example.com".into()),
            issuer: "https://auth.openai.com".into(),
            subject: "s".into(),
            client_id: "oaiapp_1".into(),
            ext_agent_host_id: "urn:uuid:1".into(),
            id_token: "i".into(),
            access_token: "at".into(),
            refresh_token: "rt".into(),
            token_type: "Bearer".into(),
            expires_at: i64::MAX,
            scopes: vec!["openid".into()],
            saved_at: 0,
        }
    }

    #[tokio::test]
    async fn connection_reflects_stored_credentials_and_sign_out_keeps_registration() {
        let root = tempfile::tempdir().unwrap();
        crate::dirs::set_root_override(root.path().to_owned());
        let chatgpt: crate::settings::Settings =
            serde_json::from_str(r#"{"mode":"chatgpt"}"#).unwrap();
        assert_eq!(current().status, Status::None);
        let missing = crate::settings::build_engine(&chatgpt).err().unwrap();
        assert!(missing.contains("로그인"), "{missing}");
        let mut credentials = test_credentials();
        credentials.save(&crate::dirs::chatgpt_auth_path()).unwrap();
        credentials
            .registration()
            .save(&crate::dirs::chatgpt_client_path())
            .unwrap();
        let view = current();
        assert_eq!(view.status, Status::Connected);
        assert_eq!(view.email.as_deref(), Some("me@example.com"));
        assert!(!view.sharing, "identity alone never reads as plan usage");
        let no_plan = crate::settings::build_engine(&chatgpt).err().unwrap();
        assert!(no_plan.contains("플랜 사용"), "{no_plan}");
        credentials
            .scopes
            .push(story_provider::chatgpt_oauth::PLAN_USAGE_SCOPE.into());
        credentials.save(&crate::dirs::chatgpt_auth_path()).unwrap();
        let no_model = crate::settings::build_engine(&chatgpt).err().unwrap();
        assert!(no_model.contains("모델을 선택"), "{no_model}");
        let chosen: crate::settings::Settings =
            serde_json::from_str(r#"{"mode":"chatgpt","chatgpt_model":"gpt-x"}"#).unwrap();
        let provider = crate::settings::build_engine(&chosen).ok().unwrap();
        assert_eq!(provider.id(), "openai-responses");
        let before = shared_token_source(credentials.clone());
        sign_out().await.unwrap();
        assert_eq!(current().status, Status::None);
        assert!(matches!(
            before.access_token().await,
            Err(OAuthError::Revoked)
        ));
        // A later login lives in a new source; the retired one stays revoked.
        credentials.save(&crate::dirs::chatgpt_auth_path()).unwrap();
        let after = shared_token_source(credentials.clone());
        assert_eq!(after.access_token().await.unwrap(), "at");
        assert!(matches!(
            before.access_token().await,
            Err(OAuthError::Revoked)
        ));
        sign_out().await.unwrap();
        assert!(
            crate::settings::build_engine(&chosen)
                .err()
                .unwrap()
                .contains("로그인")
        );
        assert!(ChatgptRegistration::load(&client_path_for_tests()).is_some());
        sign_out().await.unwrap();
    }

    #[test]
    fn protocol_errors_read_as_brief_korean_guidance() {
        let expired = describe(OAuthError::Protocol(
            "token endpoint HTTP 400: {\"error\":\"invalid_grant\"}".into(),
        ));
        assert!(expired.contains("만료"), "{expired}");
        let mismatch = describe(OAuthError::Protocol(
            "callback client_id does not match\nthe selected account's registration".into(),
        ));
        assert!(
            mismatch.contains("client_id") && !mismatch.contains('\n'),
            "{mismatch}"
        );
        assert!(describe(OAuthError::Revoked).contains("해제"));
        assert_eq!(brief(&"x".repeat(200)).chars().count(), 160);
    }
}
