#![allow(clippy::await_holding_lock)] // each test runs on its own single thread

use std::{
    sync::{Mutex, PoisonError},
    time::Duration,
};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::json;
use story_provider::chatgpt_oauth::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_string_contains, method, path},
};

const RSA_PEM: &str = "-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQDPbnVGLoY7+FHP
P3DaArJO6u1jVsZ9j3+vmymH+ydnL36QLY4Nq060K1Xwbg926vH/vabEdhXyDOjq
cKDdrxbvWw9TIRE7vWV2iOwcsj8jcu/x7RYa+zjhIqk35XRA5fE5JhofNTie3+dv
1ABfBkSQISdX7+rt2lJ7ERgWKeZz0qcwt/jmGxMIt49SIvuV67041VNXz0OR4Mex
4eHtrNF801rC7u3Nt7aKwpwxyDu2Zx/cusXSA+0D5ZCqMwkKjxNEIlWLRf6LVnxc
D8LdXaZejTjWZfsdnkqp2KNpXOYW0boaGMrSzlaileOSqrCJHBRUC0Lt+oi8HEB5
wQMAffB/AgMBAAECggEAKz5FT4y6aj0h3PlGTwS55G7gb1GzTpDAVz0bIuCOfdnu
YiNFFn9siG3yXA2txqZDLgP9BL7zY0MiuWEigCSUvPB4WOWvYIti4Bu6UV8tf3fi
IsbA0X4nBPRDX8ZDfpYRPE8/qdrgA2r9JhiFvUmiuINY3uHC0bQudr6BDXnNs75J
lcH0VWPIfQaz1mcG3jpA3R5hJ4xa4k/cbthCzb5fRwbc7fp1sf+krn58Tr50sW0w
kXNnJ3GNb2BYLJ8V8lbnXt8aEdD4Xj9WJIHSVZDoN/pl5M/yQ2rAfWGXCa0zfqff
uRc4jwksJaMBBoepfSiIyJ0KY9YVkRnfrPpwW1/eZQKBgQD+QHHe8GeMgThadStm
UPbOViwMExR7UAjG7Bam/izv1AwVT1/JfnJuUNIqqS/2GzNIYWxnCfujvZdZOR+j
ozLN5tH34+YDiHWkzV+FtSPHRxeML3kize9uZJiN3uogo8ZPQeC7l2PM1XN+KnMp
utaF38E7CWI/3nrIiZkcB++5IwKBgQDQ25iqiAA4VQ1cSONJDzv71dmDRF0zERWb
aKC2VKs/tEyd8Rx+YZboiCCaNU1Syk0b9tx5Ddp+hxgjsW8WHiWSjrmbDGpsVMHJ
bES5/07yGlfRmSpgkoTmVHt7uGggDo7rOYYBHjWmA5no4w5QMutYozrOfkBmCVPX
85BdzqBW9QKBgQDidnh2wN8asUaGm/LKMbeD1hFpt9z4cTNAK62JlMBl5hPVL1v8
V1qJlAd+5C/KIDQvdkdeB/BRyl9yo4Tg9k4cREolaKLJ5tQStLMun0d9Cn+Y5/gX
3iIzy/pt823LINVUZzNLI+9K1Z0HdbwaIUdO+xxb/2G5zerDkHwGEbOezQKBgFYB
2ECBePW5sKLMMSyo5V6zlbsEsAyTgH5a+7OZ8ltteA+idsVkkqx3QlW+lXT+cfqO
EgSXu95W643nR4OoLnjH5Y7/8eNik9rKhxLBHFV+m6Nom5bhP3FKYP911Qs+c4RS
T+it9BHFceABgKduEJSTw2e9fe+G78wCNPUsXcLxAoGABRBScwHpUu9J4TsMJsi8
og9xxEBlNsAmFSEtlJSydAbj9guULaAU9CJGUWVI8ZEzzrzJcGLYZg49VOXnfXt4
Bukjp07lAjABF34wWROQpmuM3JHvG8s3rda6n3XRtbkFBFk6ekXyiF3k15dUg7rZ
dFY/u2pa5u+vLX6ro4dRUnw=
-----END PRIVATE KEY-----";

const JWK_N: &str = "z251Ri6GO_hRzz9w2gKyTurtY1bGfY9_r5sph_snZy9-kC2ODatOtCtV8G4Pdurx_72mxHYV8gzo6nCg3a8W71sPUyERO71ldojsHLI_I3Lv8e0WGvs44SKpN-V0QOXxOSYaHzU4nt_nb9QAXwZEkCEnV-_q7dpSexEYFinmc9KnMLf45hsTCLePUiL7leu9ONVTV89DkeDHseHh7azRfNNawu7tzbe2isKcMcg7tmcf3LrF0gPtA-WQqjMJCo8TRCJVi0X-i1Z8XA_C3V2mXo041mX7HZ5KqdijaVzmFtG6GhjK0s5WopXjkqqwiRwUVAtC7fqIvBxAecEDAH3wfw";
const JWK_E: &str = "AQAB";

const GRANTED: &str =
    "chatgpt.tokens.use.direct email offline_access openid profile resource.invoke";

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn signed_with_kid(kid: &str, claims: serde_json::Value) -> String {
    signed_header(Some(kid), claims)
}

fn signed_header(kid: Option<&str>, claims: serde_json::Value) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = kid.map(str::to_owned);
    jsonwebtoken::encode(
        &header,
        &claims,
        &EncodingKey::from_rsa_pem(RSA_PEM.as_bytes()).unwrap(),
    )
    .unwrap()
}

fn signed_claims(claims: serde_json::Value) -> String {
    signed_with_kid("test-key-1", claims)
}

fn signed_id_token(aud: &str, nonce: &str) -> String {
    signed_claims(json!({
        "iss": "https://auth.openai.com",
        "sub": "auth0|abc",
        "aud": aud,
        "iat": now(),
        "exp": now() + 3600,
        "nonce": nonce,
        "email": "user@example.com",
    }))
}

/// The authorization epoch is process-wide: tests that read or bump it run
/// one at a time.
static TOKEN_SOURCE_TESTS: Mutex<()> = Mutex::new(());

struct MockOAuth {
    server: MockServer,
}

impl MockOAuth {
    async fn start() -> Self {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/.well-known/openid-configuration"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issuer": "https://auth.openai.com",
                "jwks_uri": format!("{}/jwks", server.uri()),
            })))
            .mount(&server)
            .await;
        // Two keys: a `kid` must select one, and a token without one is not
        // trusted against an ambiguous set.
        Mock::given(method("GET"))
            .and(path("/jwks"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "keys": [
                    {"kty": "RSA", "use": "sig", "alg": "RS256", "kid": "test-key-1",
                     "n": JWK_N, "e": JWK_E},
                    {"kty": "RSA", "use": "sig", "alg": "RS256", "kid": "retired-key",
                     "n": JWK_N, "e": JWK_E},
                ],
            })))
            .mount(&server)
            .await;
        Self { server }
    }

    fn endpoints(&self) -> OAuthEndpoints {
        OAuthEndpoints {
            authorize: format!("{}/authorize", self.server.uri()),
            token: format!("{}/oauth/token", self.server.uri()),
            openid_configuration: format!("{}/.well-known/openid-configuration", self.server.uri()),
            ..OAuthEndpoints::default()
        }
    }

    fn registration(&self) -> Registration {
        Registration {
            client_id: "oaiapp_test".into(),
            ext_agent_host_id: "urn:uuid:00000000-0000-0000-0000-000000000000".into(),
        }
    }

    /// Token endpoint answering `body`, matched on a form fragment so
    /// successive cases in one test never shadow each other.
    async fn mock_token(&self, body: serde_json::Value, status: u16, form: &str, times: u64) {
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .and(body_string_contains(form))
            .respond_with(move |_: &wiremock::Request| {
                let status = status;
                ResponseTemplate::new(status).set_body_json(body.clone())
            })
            .expect(times)
            .mount(&self.server)
            .await;
    }
}

async fn send_raw(port: u16, request: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

async fn spawn_waiter(
    pending: &PendingAuth,
    listener: TcpListener,
    timeout: Duration,
) -> tokio::task::JoinHandle<Result<Callback, OAuthError>> {
    let pending = pending.clone();
    tokio::spawn(async move { wait_for_callback(listener, &pending, timeout).await })
}

#[tokio::test]
async fn callback_success_returns_code_and_client_id_and_serves_a_page() {
    let (listener, port) = bind_callback().await.unwrap();
    let pending = PendingAuth::new(port);
    let waiter = spawn_waiter(&pending, listener, Duration::from_secs(5)).await;
    let request = format!(
        "GET /auth/callback?code=abc%20123&state={}&client_id=oaiapp_1 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        pending.state
    );
    let response = send_raw(port, &request).await;
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert!(response.contains("StoryTUI"));
    assert_eq!(
        waiter.await.unwrap().unwrap(),
        Callback {
            code: "abc 123".into(),
            client_id: Some("oaiapp_1".into())
        }
    );
}

#[tokio::test]
async fn callback_ignores_forged_malformed_and_slow_attempts_until_the_real_one() {
    let (listener, port) = bind_callback().await.unwrap();
    let pending = PendingAuth::new(port);
    let waiter = spawn_waiter(&pending, listener, Duration::from_secs(5)).await;
    let forged = send_raw(
        port,
        "GET /auth/callback?code=abc&state=forged HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    )
    .await;
    assert!(forged.starts_with("HTTP/1.1 400"), "{forged}");
    let duplicated = send_raw(
        port,
        &format!(
            "GET /auth/callback?code=a&code=b&state={} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            pending.state
        ),
    )
    .await;
    assert!(duplicated.starts_with("HTTP/1.1 400"), "{duplicated}");
    let post = send_raw(
        port,
        &format!(
            "POST /auth/callback?code=a&state={} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n",
            pending.state
        ),
    )
    .await;
    assert!(post.starts_with("HTTP/1.1 405"), "{post}");
    let favicon = send_raw(port, "GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
    assert!(favicon.starts_with("HTTP/1.1 404"), "{favicon}");
    // A connection that never finishes its headers must not block the listener.
    let mut slow = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    slow.write_all(b"GET /auth/callback?code=x&state=")
        .await
        .unwrap();
    let real = send_raw(
        port,
        &format!(
            "GET /auth/callback?code=the-one&state={} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            pending.state
        ),
    )
    .await;
    assert!(real.starts_with("HTTP/1.1 200"), "{real}");
    assert_eq!(waiter.await.unwrap().unwrap().code, "the-one");
}

#[tokio::test]
async fn callback_reports_access_denied_without_exchanging() {
    let (listener, port) = bind_callback().await.unwrap();
    let pending = PendingAuth::new(port);
    let waiter = spawn_waiter(&pending, listener, Duration::from_secs(5)).await;
    let request = format!(
        "GET /auth/callback?error=access_denied&state={} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        pending.state
    );
    let response = send_raw(port, &request).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(matches!(
        waiter.await.unwrap(),
        Err(OAuthError::Denied(error)) if error == "access_denied"
    ));
}

#[tokio::test]
async fn callback_accepts_a_request_line_terminated_by_a_bare_lf() {
    let (listener, port) = bind_callback().await.unwrap();
    let pending = PendingAuth::new(port);
    let waiter = spawn_waiter(&pending, listener, Duration::from_secs(5)).await;
    let response = send_raw(
        port,
        &format!(
            "GET /auth/callback?code=lf&state={} HTTP/1.1\nHost: 127.0.0.1\n\n",
            pending.state
        ),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert_eq!(waiter.await.unwrap().unwrap().code, "lf");
}

#[tokio::test]
async fn callback_times_out_when_nothing_valid_arrives() {
    let (listener, port) = bind_callback().await.unwrap();
    let pending = PendingAuth::new(port);
    let waiter = spawn_waiter(&pending, listener, Duration::from_millis(600)).await;
    let response = send_raw(port, "GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
    assert!(response.starts_with("HTTP/1.1 404"), "{response}");
    assert!(matches!(waiter.await.unwrap(), Err(OAuthError::Timeout)));
}

#[tokio::test]
async fn exchange_code_sends_the_pkce_form_and_builds_sharing_credentials() {
    let oauth = MockOAuth::start().await;
    let pending = PendingAuth::new(1455);
    let nonce = pending.nonce.clone();
    oauth
        .mock_token(
            json!({
                "access_token": "at-1",
                "refresh_token": "rt-1",
                "id_token": signed_id_token("oaiapp_test", &nonce),
                "expires_in": 3600,
                "scope": GRANTED,
                "token_type": "Bearer",
            }),
            200,
            "code=the-code",
            1,
        )
        .await;
    let registration = oauth.registration();
    let callback = Callback {
        code: "the-code".into(),
        client_id: Some(registration.client_id.clone()),
    };
    let credentials = exchange_code(
        &pending,
        &callback,
        &registration,
        &oauth.endpoints(),
        &reqwest::Client::new(),
    )
    .await
    .unwrap();
    assert_eq!(credentials.email.as_deref(), Some("user@example.com"));
    assert_eq!(credentials.subject, "auth0|abc");
    assert_eq!(credentials.client_id, "oaiapp_test");
    assert_eq!(credentials.access_token, "at-1");
    assert_eq!(credentials.refresh_token, "rt-1");
    assert!(credentials.sharing_enabled());
    assert!(credentials.expires_at >= now() + 3500);
    let requests = oauth.server.received_requests().await.unwrap();
    let form = String::from_utf8(requests[0].body.clone()).unwrap();
    for fragment in [
        "grant_type=authorization_code",
        "client_id=oaiapp_test",
        "code=the-code",
        &format!("code_verifier={}", pending.verifier),
        "redirect_uri=http%3A%2F%2F127.0.0.1%3A1455%2Fauth%2Fcallback",
        "resource=https%3A%2F%2Fapi.openai.com%2Fv1",
    ] {
        assert!(form.contains(fragment), "{form}");
    }
    let paths: Vec<String> = requests.iter().map(|r| r.url.path().to_owned()).collect();
    assert_eq!(
        paths,
        vec![
            "/oauth/token".to_owned(),
            "/.well-known/openid-configuration".to_owned(),
            "/jwks".to_owned()
        ]
    );
    oauth.server.verify().await;
}

#[tokio::test]
async fn exchange_code_rejects_tokens_that_are_not_this_attempt_and_account() {
    let oauth = MockOAuth::start().await;
    let pending = PendingAuth::new(1455);
    let registration = oauth.registration();
    let nonce = pending.nonce.clone();
    let cases: [(&str, String); 8] = [
        (
            "another nonce",
            signed_id_token("oaiapp_test", "another-attempt"),
        ),
        (
            "another audience",
            signed_id_token("oaiapp_someone_else", &nonce),
        ),
        (
            "no issuer",
            signed_claims(
                json!({"sub": "s", "aud": "oaiapp_test", "exp": now() + 600, "nonce": nonce}),
            ),
        ),
        (
            "no audience",
            signed_claims(
                json!({"iss": "https://auth.openai.com", "sub": "s", "exp": now() + 600, "nonce": nonce}),
            ),
        ),
        (
            "expired",
            signed_claims(
                json!({"iss": "https://auth.openai.com", "sub": "s", "aud": "oaiapp_test", "exp": now() - 600, "nonce": nonce}),
            ),
        ),
        (
            "unknown kid",
            signed_with_kid(
                "not-in-jwks",
                json!({"iss": "https://auth.openai.com", "sub": "s", "aud": "oaiapp_test", "exp": now() + 600, "nonce": nonce}),
            ),
        ),
        (
            "no exp",
            signed_with_kid(
                "test-key-1",
                json!({"iss": "https://auth.openai.com", "sub": "s", "aud": "oaiapp_test", "nonce": nonce}),
            ),
        ),
        (
            "no kid against two keys",
            signed_header(
                None,
                json!({"iss": "https://auth.openai.com", "sub": "s", "aud": "oaiapp_test", "exp": now() + 600, "nonce": nonce}),
            ),
        ),
    ];
    for (index, (label, token)) in cases.into_iter().enumerate() {
        let code = format!("code-{index}");
        oauth
            .mock_token(
                json!({"access_token": "at", "refresh_token": "rt", "id_token": token}),
                200,
                &code,
                1,
            )
            .await;
        let callback = Callback {
            code: code.clone(),
            client_id: Some(registration.client_id.clone()),
        };
        let result = exchange_code(
            &pending,
            &callback,
            &registration,
            &oauth.endpoints(),
            &reqwest::Client::new(),
        )
        .await;
        assert!(
            matches!(&result, Err(OAuthError::Identity(_))),
            "{label}: {result:?}"
        );
    }
    oauth
        .mock_token(
            json!({"access_token": "at", "refresh_token": "rt"}),
            200,
            "code-none",
            1,
        )
        .await;
    let result = exchange_code(
        &pending,
        &Callback {
            code: "code-none".into(),
            client_id: None,
        },
        &registration,
        &oauth.endpoints(),
        &reqwest::Client::new(),
    )
    .await;
    assert!(matches!(result, Err(OAuthError::Identity(_))), "{result:?}");
    oauth.server.verify().await;
}

#[tokio::test]
async fn token_endpoint_errors_surface_status_and_body() {
    let oauth = MockOAuth::start().await;
    oauth
        .mock_token(
            json!({"error": "invalid_grant", "error_description": "code expired"}),
            400,
            "stale",
            1,
        )
        .await;
    let pending = PendingAuth::new(1455);
    let registration = oauth.registration();
    let result = exchange_code(
        &pending,
        &Callback {
            code: "stale".into(),
            client_id: None,
        },
        &registration,
        &oauth.endpoints(),
        &reqwest::Client::new(),
    )
    .await;
    assert!(
        matches!(&result, Err(OAuthError::Protocol(detail)) if detail.contains("HTTP 400") && detail.contains("invalid_grant")),
        "{result:?}"
    );
}

fn stored_credentials(access_token: &str, refresh_token: &str, expires_at: i64) -> Credentials {
    Credentials {
        email: Some("user@example.com".into()),
        issuer: "https://auth.openai.com".into(),
        subject: "auth0|abc".into(),
        client_id: "oaiapp_test".into(),
        ext_agent_host_id: "urn:uuid:00000000-0000-0000-0000-000000000000".into(),
        id_token: "idt".into(),
        access_token: access_token.into(),
        refresh_token: refresh_token.into(),
        token_type: "Bearer".into(),
        expires_at,
        scopes: vec![PLAN_USAGE_SCOPE.into()],
        saved_at: now() - 3600,
    }
}

#[tokio::test]
async fn token_source_refreshes_only_on_expiry_or_rejection_and_persists_once() {
    let _serial = TOKEN_SOURCE_TESTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let oauth = MockOAuth::start().await;
    oauth
        .mock_token(
            json!({
                "access_token": "at-2",
                "refresh_token": "rt-2",
                "expires_in": 3600,
                "scope": GRANTED,
            }),
            200,
            "refresh_token=rt-1",
            1,
        )
        .await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chatgpt-auth.json");
    let credentials = stored_credentials("at-1", "rt-1", now());
    credentials.save(&path).unwrap();
    let source = TokenSource::new(
        credentials,
        path.clone(),
        oauth.endpoints(),
        reqwest::Client::new(),
    );
    use story_provider::responses::AccessTokenSource;
    assert_eq!(
        AccessTokenSource::access_token(&source).await.unwrap(),
        "at-2"
    );
    assert_eq!(
        AccessTokenSource::access_token(&source).await.unwrap(),
        "at-2",
        "a second independent request reuses the cached token"
    );
    assert_eq!(
        AccessTokenSource::refreshed_after_rejection(&source, "at-1")
            .await
            .unwrap(),
        "at-2",
        "a stale rejection is already healed by the refresh; no second refresh"
    );
    let stored = Credentials::load(&path).unwrap();
    assert_eq!(stored.access_token, "at-2");
    assert_eq!(stored.refresh_token, "rt-2");
    assert!(stored.expires_at > now() + 3000);
    oauth
        .mock_token(
            json!({"access_token": "at-3", "expires_in": 3600, "scope": GRANTED}),
            200,
            "refresh_token=rt-2",
            1,
        )
        .await;
    assert_eq!(
        AccessTokenSource::refreshed_after_rejection(&source, "at-2")
            .await
            .unwrap(),
        "at-3",
        "rejecting the cached token forces one refresh"
    );
    assert_eq!(Credentials::load(&path).unwrap().access_token, "at-3");
    let requests = oauth.server.received_requests().await.unwrap();
    assert_eq!(
        requests.len(),
        2,
        "a refresh without id_token must not re-validate identity"
    );
    oauth.server.verify().await;
}

#[tokio::test]
async fn token_source_rejects_credentials_without_a_refresh_token() {
    let _serial = TOKEN_SOURCE_TESTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let oauth = MockOAuth::start().await;
    let source = TokenSource::new(
        Credentials {
            refresh_token: String::new(),
            ..stored_credentials("stale", "", 1)
        },
        std::env::temp_dir().join("story-chatgpt-unused.json"),
        oauth.endpoints(),
        reqwest::Client::new(),
    );
    assert!(matches!(
        source.access_token().await,
        Err(OAuthError::Protocol(_))
    ));
}

fn source_over(path: &std::path::Path, oauth: &MockOAuth) -> (TokenSource, std::path::PathBuf) {
    let path = path.to_path_buf();
    let source = TokenSource::new(
        Credentials::load(&path).unwrap(),
        path.clone(),
        oauth.endpoints(),
        reqwest::Client::new(),
    );
    (source, path)
}

#[tokio::test]
async fn revoked_sources_refuse_even_a_forced_refresh() {
    let _serial = TOKEN_SOURCE_TESTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let oauth = MockOAuth::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chatgpt-auth.json");
    stored_credentials("at-1", "rt-1", i64::MAX)
        .save(&path)
        .unwrap();
    let (source, _) = source_over(&path, &oauth);
    assert_eq!(source.access_token().await.unwrap(), "at-1");
    invalidate_authorizations();
    assert!(matches!(
        source.access_token().await,
        Err(OAuthError::Revoked)
    ));
    assert!(matches!(
        source.refresh_after_rejection("at-1").await,
        Err(OAuthError::Revoked)
    ));
    let (fresh, _) = source_over(&path, &oauth);
    assert_eq!(fresh.access_token().await.unwrap(), "at-1");
}

#[tokio::test]
async fn sign_out_serializes_with_an_in_flight_refresh_and_leaves_no_file() {
    let _serial = TOKEN_SOURCE_TESTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let oauth = MockOAuth::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({
                    "access_token": "late", "refresh_token": "late-rt", "expires_in": 3600, "scope": GRANTED,
                }))
                .set_delay(Duration::from_millis(400)),
        )
        .expect(1)
        .mount(&oauth.server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chatgpt-auth.json");
    stored_credentials("at-1", "rt-1", now())
        .save(&path)
        .unwrap();
    let (source, _) = source_over(&path, &oauth);
    let refreshing = tokio::spawn(async move { source.access_token().await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let removed = with_authorizations(|| {
        invalidate_authorizations();
        std::fs::remove_file(&path).is_ok()
    })
    .await;
    assert!(removed, "sign-out deletes the stored credentials");
    let outcome = refreshing.await.unwrap();
    assert!(
        matches!(&outcome, Ok(token) if token == "late")
            || matches!(&outcome, Err(OAuthError::Revoked)),
        "{outcome:?}"
    );
    assert!(
        Credentials::load(&path).is_none(),
        "no ordering lets an older refresh restore the file after sign-out"
    );
    oauth.server.verify().await;
}

#[tokio::test]
async fn token_source_refuses_a_refresh_that_withdraws_plan_usage() {
    let _serial = TOKEN_SOURCE_TESTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let oauth = MockOAuth::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chatgpt-auth.json");
    stored_credentials("at-1", "rt-1", i64::MAX)
        .save(&path)
        .unwrap();
    let (source, path) = source_over(&path, &oauth);
    oauth
        .mock_token(
            json!({"access_token": "at-9", "refresh_token": "rt-9", "expires_in": 3600, "scope": "openid"}),
            200,
            "refresh_token=rt-1",
            1,
        )
        .await;
    assert!(matches!(
        source.refresh_after_rejection("at-1").await,
        Err(OAuthError::PlanWithdrawn)
    ));
    assert_eq!(
        Credentials::load(&path).unwrap().access_token,
        "at-1",
        "a withdrawn scope is never persisted"
    );
    oauth.server.verify().await;
}

#[tokio::test]
async fn token_source_refuses_a_refreshed_id_token_for_another_account() {
    let _serial = TOKEN_SOURCE_TESTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let oauth = MockOAuth::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chatgpt-auth.json");
    stored_credentials("at-1", "rt-1", i64::MAX)
        .save(&path)
        .unwrap();
    let (source, path) = source_over(&path, &oauth);
    oauth
        .mock_token(
            json!({
                "access_token": "at-10", "refresh_token": "rt-10", "expires_in": 3600, "scope": GRANTED,
                "id_token": signed_claims(json!({"iss": "https://auth.openai.com", "sub": "someone-else", "aud": "oaiapp_test", "exp": now() + 600})),
            }),
            200,
            "refresh_token=rt-1",
            1,
        )
        .await;
    assert!(
        matches!(
            source.refresh_after_rejection("at-1").await,
            Err(OAuthError::Identity(_))
        ),
        "a refreshed id token must name the same account"
    );
    assert_eq!(Credentials::load(&path).unwrap().access_token, "at-1");
    oauth.server.verify().await;
}
