//! The ChatGPT connection behind the `chatgpt` story engine: what the
//! settings screen shows, the browser sign-in flow, and the token source the
//! Responses provider polls.

use std::{path::PathBuf, time::Duration};

use nsh_core::prelude::*;
use serde::Serialize;
use story_provider::{
    ChatgptCredentials, ChatgptOAuthEndpoints, ChatgptRegistration, ChatgptTokenSource, OAuthError,
    PendingAuth, bind_callback, exchange_code, load_or_create_host_id, registration_from_callback,
    wait_for_callback,
};

const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    None,
    Pending,
    Connected,
    Error,
}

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

#[doc(hidden)]
pub fn client_path_for_tests() -> PathBuf {
    crate::dirs::chatgpt_client_path()
}

pub fn credentials() -> Option<ChatgptCredentials> {
    ChatgptCredentials::load(&crate::dirs::chatgpt_auth_path())
}

pub fn token_source(credentials: ChatgptCredentials) -> ChatgptTokenSource {
    ChatgptTokenSource::new(
        credentials,
        crate::dirs::chatgpt_auth_path(),
        ChatgptOAuthEndpoints::default(),
        reqwest::Client::new(),
    )
}

/// Forgets the tokens but keeps the host id and the issued client, so the
/// next sign-in reauthorizes the same registration instead of adding another.
pub fn sign_out() -> Result<(), String> {
    match std::fs::remove_file(crate::dirs::chatgpt_auth_path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("로그인 정보를 지우지 못했어요: {e}")),
    }
}

/// Runs the browser sign-in end to end, reporting progress on `view`.
pub async fn sign_in(view: Signal<Connection>) {
    sign_in_with(&ChatgptOAuthEndpoints::default(), move |connection| {
        view.set(connection);
    })
    .await;
}

/// Binds the loopback callback, hands the authorize URL to `progress`, waits
/// for the browser, then registers the client and stores the credentials.
/// Every step reports through `progress`; the last report is `connected` or
/// `error`.
pub async fn sign_in_with(endpoints: &ChatgptOAuthEndpoints, progress: impl Fn(Connection) + Sync) {
    let outcome = run_sign_in(endpoints, &progress).await;
    let next = match outcome {
        Ok(credentials) => connected(&credentials),
        Err(error) => Connection {
            status: Status::Error,
            error: Some(error),
            ..Default::default()
        },
    };
    progress(next);
}

async fn run_sign_in(
    endpoints: &ChatgptOAuthEndpoints,
    progress: &(impl Fn(Connection) + Sync),
) -> Result<ChatgptCredentials, String> {
    let host_id = load_or_create_host_id(&crate::dirs::chatgpt_host_path())
        .map_err(|e| format!("기기 ID를 저장하지 못했어요: {e}"))?;
    let saved = ChatgptRegistration::load(&crate::dirs::chatgpt_client_path());
    let previous = credentials();
    let (listener, port) = bind_callback()
        .await
        .map_err(|e| format!("로그인 응답을 기다릴 수 없어요: {e}"))?;
    let pending = PendingAuth::new(port);
    let url = pending.authorize_url(&host_id, saved.as_ref(), previous.as_ref(), endpoints);
    progress(Connection {
        status: Status::Pending,
        url: Some(url),
        ..Default::default()
    });
    let callback = wait_for_callback(listener, &pending, SIGN_IN_TIMEOUT)
        .await
        .map_err(describe)?;
    let registration =
        registration_from_callback(&callback, &host_id, saved.as_ref()).map_err(describe)?;
    registration
        .save(&crate::dirs::chatgpt_client_path())
        .map_err(|e| format!("등록 정보를 저장하지 못했어요: {e}"))?;
    let credentials = exchange_code(
        &pending,
        &callback,
        &registration,
        endpoints,
        &reqwest::Client::new(),
    )
    .await
    .map_err(describe)?;
    credentials
        .save(&crate::dirs::chatgpt_auth_path())
        .map_err(|e| format!("로그인 정보를 저장하지 못했어요: {e}"))?;
    Ok(credentials)
}

fn describe(error: OAuthError) -> String {
    match error {
        OAuthError::Network(_) => "OpenAI에 연결하지 못했어요. 네트워크를 확인하고 다시 시도하세요.".into(),
        OAuthError::Timeout => "로그인이 시간 안에 끝나지 않았어요. 다시 시도하세요.".into(),
        OAuthError::Denied(_) => {
            "ChatGPT 플랜 사용이 허용되지 않았어요. 다시 시도하고 'Use your ChatGPT plan'을 허용하세요.".into()
        }
        OAuthError::StateMismatch => "로그인 응답이 올바르지 않아요. 다시 시도하세요.".into(),
        OAuthError::Identity(detail) => format!("계정을 확인하지 못했어요: {detail}"),
        OAuthError::Protocol(detail) if detail.contains("invalid_grant") => {
            "인증 코드가 만료되었어요. 다시 시도하세요.".into()
        }
        OAuthError::Protocol(detail) if detail.contains("registration incomplete") => {
            "등록이 완료되지 않았어요. 다시 시도하세요.".into()
        }
        OAuthError::Protocol(detail) => format!("로그인을 처리하지 못했어요: {detail}"),
        OAuthError::Io(e) => format!("로그인 정보를 다루지 못했어요: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_reflects_stored_credentials_and_sign_out_keeps_registration() {
        let root = tempfile::tempdir().unwrap();
        crate::dirs::set_root_override(root.path().to_owned());
        let chatgpt: crate::settings::Settings =
            serde_json::from_str(r#"{"mode":"chatgpt"}"#).unwrap();
        assert_eq!(current().status, Status::None);
        let missing = crate::settings::build_engine(&chatgpt).err().unwrap();
        assert!(missing.contains("로그인"), "{missing}");
        let mut credentials = ChatgptCredentials {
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
        };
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
        assert_eq!(
            crate::settings::build_engine(&chosen).ok().unwrap().id(),
            "openai-responses"
        );
        sign_out().unwrap();
        assert_eq!(current().status, Status::None);
        assert!(
            crate::settings::build_engine(&chosen)
                .err()
                .unwrap()
                .contains("로그인")
        );
        assert!(ChatgptRegistration::load(&crate::dirs::chatgpt_client_path()).is_some());
        sign_out().unwrap();
    }

    #[test]
    fn protocol_errors_read_as_korean_guidance() {
        let denied = describe(OAuthError::Protocol(
            "token endpoint HTTP 400: {\"error\":\"invalid_grant\"}".into(),
        ));
        assert!(denied.contains("만료"), "{denied}");
        let mismatch = describe(OAuthError::Protocol(
            "callback client_id does not match the selected account's registration".into(),
        ));
        assert!(mismatch.contains("client_id"), "{mismatch}");
    }
}
