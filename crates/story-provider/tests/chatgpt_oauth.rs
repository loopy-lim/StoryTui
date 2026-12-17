use std::time::Duration;

use tokio::io::AsyncWriteExt as _;

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::json;
use story_provider::chatgpt_oauth::*;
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

fn signed_id_token(aud: &str, nonce: &str) -> String {
    let claims = json!({
        "iss": "https://auth.openai.com",
        "sub": "auth0|abc",
        "aud": aud,
        "iat": now(),
        "exp": now() + 3600,
        "nonce": nonce,
        "email": "user@example.com",
    });
    jsonwebtoken::encode(
        &Header::new(Algorithm::RS256),
        &claims,
        &EncodingKey::from_rsa_pem(RSA_PEM.as_bytes()).unwrap(),
    )
    .unwrap()
}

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
        Mock::given(method("GET"))
            .and(path("/jwks"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "keys": [{"kty": "RSA", "use": "sig", "alg": "RS256", "kid": "test-key-1",
                          "n": JWK_N, "e": JWK_E}],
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

    async fn mock_token(
        &self,
        body: serde_json::Value,
        status: u16,
        contains: &[&str],
        times: impl Into<wiremock::Times>,
    ) {
        let mut builder = Mock::given(method("POST")).and(path("/oauth/token"));
        for fragment in contains {
            builder = builder.and(body_string_contains(*fragment));
        }
        builder
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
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
    use tokio::io::AsyncReadExt;
    stream.read_to_string(&mut response).await.unwrap();
    response
}

#[tokio::test]
async fn callback_success_returns_code_and_client_id_and_serves_a_page() {
    let (listener, port) = bind_callback().await.unwrap();
    let pending = PendingAuth::new(port);
    let waiter = tokio::spawn({
        let pending = pending.clone();
        async move { wait_for_callback(listener, &pending, Duration::from_secs(5)).await }
    });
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
async fn callback_rejects_a_state_from_another_attempt() {
    let (listener, port) = bind_callback().await.unwrap();
    let pending = PendingAuth::new(port);
    let waiter = tokio::spawn({
        let pending = pending.clone();
        async move { wait_for_callback(listener, &pending, Duration::from_secs(5)).await }
    });
    let response = send_raw(
        port,
        "GET /auth/callback?code=abc&state=forged HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 400"), "{response}");
    assert!(matches!(
        waiter.await.unwrap(),
        Err(OAuthError::StateMismatch)
    ));
}

#[tokio::test]
async fn callback_reports_access_denied_without_exchanging() {
    let (listener, port) = bind_callback().await.unwrap();
    let pending = PendingAuth::new(port);
    let waiter = tokio::spawn({
        let pending = pending.clone();
        async move { wait_for_callback(listener, &pending, Duration::from_secs(5)).await }
    });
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
async fn callback_ignores_other_paths_until_the_deadline() {
    let (listener, port) = bind_callback().await.unwrap();
    let pending = PendingAuth::new(port);
    let waiter = tokio::spawn({
        let pending = pending.clone();
        async move { wait_for_callback(listener, &pending, Duration::from_millis(900)).await }
    });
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
            &[
                "grant_type=authorization_code",
                "client_id=oaiapp_test",
                "code=the-code",
                &format!("code_verifier={}", pending.verifier),
                "redirect_uri=http%3A%2F%2F127.0.0.1%3A1455%2Fauth%2Fcallback",
                "resource=https%3A%2F%2Fapi.openai.com%2Fv1",
            ],
            1..,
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
async fn exchange_code_rejects_a_nonce_or_audience_from_elsewhere() {
    let oauth = MockOAuth::start().await;
    let pending = PendingAuth::new(1455);
    let registration = oauth.registration();
    let callback = Callback {
        code: "c".into(),
        client_id: Some(registration.client_id.clone()),
    };
    for token in [
        signed_id_token("oaiapp_test", "another-attempt"),
        signed_id_token("oaiapp_someone_else", &pending.nonce),
    ] {
        oauth
            .mock_token(
                json!({"access_token": "at", "refresh_token": "rt", "id_token": token}),
                200,
                &[],
                0..,
            )
            .await;
        let result = exchange_code(
            &pending,
            &callback,
            &registration,
            &oauth.endpoints(),
            &reqwest::Client::new(),
        )
        .await;
        assert!(matches!(result, Err(OAuthError::Identity(_))), "{result:?}");
    }
    oauth
        .mock_token(
            json!({"access_token": "at", "refresh_token": "rt"}),
            200,
            &[],
            0..,
        )
        .await;
    let result = exchange_code(
        &pending,
        &callback,
        &registration,
        &oauth.endpoints(),
        &reqwest::Client::new(),
    )
    .await;
    assert!(matches!(result, Err(OAuthError::Identity(_))), "{result:?}");
}

#[tokio::test]
async fn token_endpoint_errors_surface_status_and_body() {
    let oauth = MockOAuth::start().await;
    oauth
        .mock_token(
            json!({"error": "invalid_grant", "error_description": "code expired"}),
            400,
            &[],
            1..,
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

#[tokio::test]
async fn token_source_refreshes_once_persists_and_reuses_the_cached_token() {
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
            &[
                "grant_type=refresh_token",
                "client_id=oaiapp_test",
                "refresh_token=rt-1",
            ],
            1,
        )
        .await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chatgpt-auth.json");
    let credentials = Credentials {
        email: Some("user@example.com".into()),
        issuer: "https://auth.openai.com".into(),
        subject: "auth0|abc".into(),
        client_id: "oaiapp_test".into(),
        ext_agent_host_id: "urn:uuid:00000000-0000-0000-0000-000000000000".into(),
        id_token: "idt".into(),
        access_token: "at-1".into(),
        refresh_token: "rt-1".into(),
        token_type: "Bearer".into(),
        expires_at: now(),
        scopes: vec![PLAN_USAGE_SCOPE.into()],
        saved_at: now() - 3600,
    };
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
        source.snapshot().await.access_token,
        "at-2",
        "a fresh cached token is reused across requests"
    );
    let stored = Credentials::load(&path).unwrap();
    assert_eq!(stored.access_token, "at-2");
    assert_eq!(stored.refresh_token, "rt-2");
    assert!(stored.expires_at > now() + 3000);
    let requests = oauth.server.received_requests().await.unwrap();
    assert_eq!(
        requests.len(),
        1,
        "a refresh without id_token must not re-validate identity"
    );
    oauth.server.verify().await;
    oauth
        .mock_token(
            json!({"access_token": "at-3", "expires_in": 3600, "scope": GRANTED}),
            200,
            &["grant_type=refresh_token", "refresh_token=rt-2"],
            1,
        )
        .await;
    assert_eq!(
        AccessTokenSource::access_token(&source).await.unwrap(),
        "at-3",
        "the provider asking again within one request means the token was rejected"
    );
    oauth.server.verify().await;
}

#[tokio::test]
async fn token_source_rejects_credentials_without_a_refresh_token() {
    let oauth = MockOAuth::start().await;
    let source = TokenSource::new(
        Credentials {
            refresh_token: String::new(),
            ..serde_json::from_value(json!({
                "email": null, "issuer": "https://auth.openai.com", "subject": "s",
                "client_id": "oaiapp_test", "ext_agent_host_id": "urn:uuid:x",
                "id_token": "i", "access_token": "stale", "refresh_token": "",
                "token_type": "Bearer", "expires_at": 1, "scopes": [], "saved_at": 0
            }))
            .unwrap()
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
