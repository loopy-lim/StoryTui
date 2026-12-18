use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::json;
use story_nsh::chatgpt::{self, Connection, Status};
use story_provider::ChatgptOAuthEndpoints;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_string_contains, method, path},
};

const RSA_PEM: &str = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQDPbnVGLoY7+FHP\nP3DaArJO6u1jVsZ9j3+vmymH+ydnL36QLY4Nq060K1Xwbg926vH/vabEdhXyDOjq\ncKDdrxbvWw9TIRE7vWV2iOwcsj8jcu/x7RYa+zjhIqk35XRA5fE5JhofNTie3+dv\n1ABfBkSQISdX7+rt2lJ7ERgWKeZz0qcwt/jmGxMIt49SIvuV67041VNXz0OR4Mex\n4eHtrNF801rC7u3Nt7aKwpwxyDu2Zx/cusXSA+0D5ZCqMwkKjxNEIlWLRf6LVnxc\nD8LdXaZejTjWZfsdnkqp2KNpXOYW0boaGMrSzlaileOSqrCJHBRUC0Lt+oi8HEB5\nwQMAffB/AgMBAAECggEAKz5FT4y6aj0h3PlGTwS55G7gb1GzTpDAVz0bIuCOfdnu\nYiNFFn9siG3yXA2txqZDLgP9BL7zY0MiuWEigCSUvPB4WOWvYIti4Bu6UV8tf3fi\nIsbA0X4nBPRDX8ZDfpYRPE8/qdrgA2r9JhiFvUmiuINY3uHC0bQudr6BDXnNs75J\nlcH0VWPIfQaz1mcG3jpA3R5hJ4xa4k/cbthCzb5fRwbc7fp1sf+krn58Tr50sW0w\nkXNnJ3GNb2BYLJ8V8lbnXt8aEdD4Xj9WJIHSVZDoN/pl5M/yQ2rAfWGXCa0zfqff\nuRc4jwksJaMBBoepfSiIyJ0KY9YVkRnfrPpwW1/eZQKBgQD+QHHe8GeMgThadStm\nUPbOViwMExR7UAjG7Bam/izv1AwVT1/JfnJuUNIqqS/2GzNIYWxnCfujvZdZOR+j\nozLN5tH34+YDiHWkzV+FtSPHRxeML3kize9uZJiN3uogo8ZPQeC7l2PM1XN+KnMp\nutaF38E7CWI/3nrIiZkcB++5IwKBgQDQ25iqiAA4VQ1cSONJDzv71dmDRF0zERWb\naKC2VKs/tEyd8Rx+YZboiCCaNU1Syk0b9tx5Ddp+hxgjsW8WHiWSjrmbDGpsVMHJ\nbES5/07yGlfRmSpgkoTmVHt7uGggDo7rOYYBHjWmA5no4w5QMutYozrOfkBmCVPX\n85BdzqBW9QKBgQDidnh2wN8asUaGm/LKMbeD1hFpt9z4cTNAK62JlMBl5hPVL1v8\nV1qJlAd+5C/KIDQvdkdeB/BRyl9yo4Tg9k4cREolaKLJ5tQStLMun0d9Cn+Y5/gX\n3iIzy/pt823LINVUZzNLI+9K1Z0HdbwaIUdO+xxb/2G5zerDkHwGEbOezQKBgFYB\n2ECBePW5sKLMMSyo5V6zlbsEsAyTgH5a+7OZ8ltteA+idsVkkqx3QlW+lXT+cfqO\nEgSXu95W643nR4OoLnjH5Y7/8eNik9rKhxLBHFV+m6Nom5bhP3FKYP911Qs+c4RS\nT+it9BHFceABgKduEJSTw2e9fe+G78wCNPUsXcLxAoGABRBScwHpUu9J4TsMJsi8\nog9xxEBlNsAmFSEtlJSydAbj9guULaAU9CJGUWVI8ZEzzrzJcGLYZg49VOXnfXt4\nBukjp07lAjABF34wWROQpmuM3JHvG8s3rda6n3XRtbkFBFk6ekXyiF3k15dUg7rZ\ndFY/u2pa5u+vLX6ro4dRUnw=\n-----END PRIVATE KEY-----";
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

fn signed_id_token(nonce: &str) -> String {
    let claims = json!({
        "iss": "https://auth.openai.com",
        "sub": "auth0|abc",
        "aud": "oaiapp_1",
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

/// Query of the authorize URL, still percent-encoded.
fn query_of(url: &str) -> std::collections::BTreeMap<String, String> {
    url.split_once('?')
        .unwrap()
        .1
        .split('&')
        .map(|pair| pair.split_once('=').unwrap())
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

fn port_of(redirect_uri: &str) -> u16 {
    redirect_uri
        .trim_end_matches("%2Fauth%2Fcallback")
        .rsplit_once("%3A")
        .unwrap()
        .1
        .parse()
        .unwrap()
}

async fn browser_get(port: u16, target: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream
        .write_all(format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

type Reports = Arc<Mutex<Vec<Connection>>>;
type Opened = Arc<Mutex<Vec<String>>>;
type SignInRun = (
    std::thread::JoinHandle<()>,
    mpsc::Receiver<Connection>,
    Reports,
    Opened,
    tokio_util::sync::CancellationToken,
);

/// Runs one sign-in on its own thread (the platform opener's future is not
/// `Send`), recording what the opener was asked to open and how it answered.
fn spawn_sign_in(endpoints: &ChatgptOAuthEndpoints, browser_opens: bool) -> SignInRun {
    let reports: Reports = Arc::default();
    let opened: Opened = Arc::default();
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let progress = {
        let reports = reports.clone();
        move |connection: Connection| {
            reports.lock().unwrap().push(connection.clone());
            tx.lock().unwrap().send(connection).unwrap();
        }
    };
    let opener: chatgpt::UrlOpener = {
        let opened = opened.clone();
        Arc::new(move |url: String| {
            opened.lock().unwrap().push(url.clone());
            Box::pin(async move { browser_opens })
        })
    };
    let endpoints = endpoints.clone();
    let cancel = tokio_util::sync::CancellationToken::new();
    let token = cancel.clone();
    let task = std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(chatgpt::sign_in_with(&endpoints, progress, opener, token));
    });
    (task, rx, reports, opened, cancel)
}

async fn wait_pending(rx: &mpsc::Receiver<Connection>) -> Connection {
    let connection = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(connection.status, Status::Pending, "{connection:?}");
    connection
}
/// One process-wide data root (`OnceLock`), so both halves run in sequence
/// inside a single test rather than racing on it.
#[test]
fn cancelling_a_pending_sign_in_releases_the_listener_and_returns_to_none() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let (task, rx, reports, opened, cancel) =
            spawn_sign_in(&ChatgptOAuthEndpoints::default(), true);
        let pending = wait_pending(&rx).await;
        assert!(pending.url.is_none());
        let query = query_of(opened.lock().unwrap().first().unwrap());
        let port = port_of(&query["redirect_uri"]);
        let before = tokio::net::TcpStream::connect(("127.0.0.1", port)).await;
        assert!(
            before.is_ok(),
            "the listener waits while the attempt is pending"
        );
        drop(before);
        cancel.cancel();
        task.join().unwrap();
        let done = reports.lock().unwrap().last().cloned().unwrap();
        assert_eq!(done.status, Status::None, "{done:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_err(),
            "cancelling must close the loopback listener"
        );
    });
}

#[test]
fn sign_in_handles_denied_consent_then_registers_and_reauthorizes() {
    let root = tempfile::tempdir().unwrap();
    story_nsh::set_root_override(root.path().to_owned());
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        denied_consent_keeps_nothing().await;
        registers_then_reauthorizes().await;
    });
}

async fn denied_consent_keeps_nothing() {
    let (task, rx, reports, opened, _cancel) =
        spawn_sign_in(&ChatgptOAuthEndpoints::default(), false);
    let pending = wait_pending(&rx).await;
    assert!(
        pending.url.is_some(),
        "when the browser did not open, the URL is handed to the screen"
    );
    assert_eq!(opened.lock().unwrap().len(), 1);
    let query = query_of(pending.url.as_deref().unwrap());
    browser_get(
        port_of(&query["redirect_uri"]),
        &format!(
            "/auth/callback?error=access_denied&state={}",
            query["state"]
        ),
    )
    .await;
    task.join().unwrap();
    let done = reports.lock().unwrap().last().cloned().unwrap();
    assert_eq!(done.status, Status::Error, "{done:?}");
    assert!(
        done.url.is_none(),
        "the authorize URL leaves the screen once the attempt ends"
    );
    assert!(done.error.as_deref().unwrap().contains("허용되지 않았어요"));
    assert!(chatgpt::credentials().is_none());
    assert!(story_provider::ChatgptRegistration::load(&chatgpt::client_path_for_tests()).is_none());
}

async fn registers_then_reauthorizes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/.well-known/openid-configuration"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "issuer": "https://auth.openai.com",
            "jwks_uri": format!("{}/jwks", server.uri()),
        })))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/jwks"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "keys": [{"kty": "RSA", "kid": "test-key-1", "n": JWK_N, "e": JWK_E}],
        })))
        .expect(2)
        .mount(&server)
        .await;
    let endpoints = ChatgptOAuthEndpoints {
        authorize: format!("{}/authorize", server.uri()),
        token: format!("{}/oauth/token", server.uri()),
        openid_configuration: format!("{}/.well-known/openid-configuration", server.uri()),
        ..ChatgptOAuthEndpoints::default()
    };

    let (first, rx, reports, opened, _cancel) = spawn_sign_in(&endpoints, true);
    let pending = wait_pending(&rx).await;
    assert!(
        pending.url.is_none(),
        "the browser opened; the URL stays out of the UI"
    );
    let url = opened.lock().unwrap().first().cloned().unwrap();
    let query = query_of(&url);
    assert!(url.starts_with(&endpoints.authorize));
    assert_eq!(query["client_id"], "dynamic_agent_client");
    assert_eq!(query["agent_name_hint"], "StoryTUI");
    assert!(query["ext_agent_host_id"].starts_with("urn%3Auuid%3A"));
    assert_eq!(query["code_challenge_method"], "S256");
    assert!(!query.contains_key("id_token_hint"));
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .and(body_string_contains("code=code-1"))
        .and(body_string_contains("client_id=oaiapp_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "at-1", "refresh_token": "rt-1",
            "id_token": signed_id_token(&query["nonce"]),
            "expires_in": 3600, "scope": GRANTED, "token_type": "Bearer",
        })))
        .expect(1)
        .mount(&server)
        .await;
    let page = browser_get(
        port_of(&query["redirect_uri"]),
        &format!(
            "/auth/callback?code=code-1&state={}&client_id=oaiapp_1",
            query["state"]
        ),
    )
    .await;
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("StoryTUI"));
    first.join().unwrap();
    let done = reports.lock().unwrap().last().cloned().unwrap();
    assert_eq!(done.status, Status::Connected, "{done:?}");
    assert_eq!(done.email.as_deref(), Some("user@example.com"));
    assert!(done.sharing);
    let stored = chatgpt::credentials().unwrap();
    assert_eq!(stored.client_id, "oaiapp_1");
    assert_eq!(stored.access_token, "at-1");

    let (second, rx, reports, opened, _cancel) = spawn_sign_in(&endpoints, true);
    wait_pending(&rx).await;
    let url = opened.lock().unwrap().first().cloned().unwrap();
    let query = query_of(&url);
    assert_eq!(query["client_id"], "oaiapp_1");
    assert!(!query.contains_key("agent_name_hint"));
    assert_eq!(query["id_token_hint"], stored.id_token);
    assert_eq!(query["login_hint"], "user%40example.com");
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .and(body_string_contains("code=code-2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "at-2", "refresh_token": "rt-2",
            "id_token": signed_id_token(&query["nonce"]),
            "expires_in": 3600, "scope": GRANTED,
        })))
        .expect(1)
        .mount(&server)
        .await;
    // A reauthorization callback may omit client_id; the saved one is used.
    browser_get(
        port_of(&query["redirect_uri"]),
        &format!("/auth/callback?code=code-2&state={}", query["state"]),
    )
    .await;
    second.join().unwrap();
    let done = reports.lock().unwrap().last().cloned().unwrap();
    assert_eq!(done.status, Status::Connected, "{done:?}");
    let stored = chatgpt::credentials().unwrap();
    assert_eq!(stored.client_id, "oaiapp_1");
    assert_eq!(stored.access_token, "at-2");
    server.verify().await;
}
