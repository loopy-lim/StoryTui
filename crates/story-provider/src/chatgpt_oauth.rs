//! Sign in with ChatGPT for open-source, locally run apps: dynamic client
//! registration, a PKCE loopback callback, ID-token validation and owner-only
//! credential storage. Wire contract: developers.openai.com/siwc/
//! token-sharing-open-source (registration and sign-in; models and inference).
//!
//! The access token is only ever sent to `https://api.openai.com/v1` (the
//! public Responses API), never to ChatGPT's backend-api endpoints.

use std::{
    io::{self, Write},
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

/// `agent_name_hint` for the first dynamic registration. Display metadata; the
/// user may rename the agent before approving.
pub const APP_NAME: &str = "StoryTUI";
/// Granted scope that allows Responses API calls on the user's ChatGPT plan.
pub const PLAN_USAGE_SCOPE: &str = "chatgpt.tokens.use.direct";
/// Identity scopes plus `offline_access` and the plan-usage scopes.
pub const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
/// ChatGPT Settings → Usage, where the user reviews and caps this app's share.
pub const MANAGE_USAGE_URL: &str = "https://chatgpt.com/#settings/Usage";

const RESOURCE: &str = "https://api.openai.com/v1";
const DYNAMIC_CLIENT_ID: &str = "dynamic_agent_client";
const CALLBACK_PATH: &str = "/auth/callback";
const CALLBACK_PORT: u16 = 1455;
const EXPIRY_SKEW_S: i64 = 60;
const MAX_REQUEST_BYTES: usize = 16 * 1024;
const CALLBACK_PAGE: &str = "<!doctype html><meta charset=utf-8><title>StoryTUI</title>\
<body style=\"font-family:system-ui;margin:12vh auto;max-width:34rem;line-height:1.6\">\
<h1>StoryTUI에 연결되었어요</h1><p>이 탭을 닫고 앱으로 돌아가세요.</p>";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OAuthEndpoints {
    pub authorize: String,
    pub token: String,
    pub openid_configuration: String,
    pub issuer: String,
}

impl Default for OAuthEndpoints {
    fn default() -> Self {
        Self {
            authorize: "https://auth.openai.com/api/accounts/authorize".into(),
            token: "https://auth.openai.com/api/accounts/oauth/token".into(),
            openid_configuration: "https://auth.openai.com/.well-known/openid-configuration".into(),
            issuer: "https://auth.openai.com".into(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    #[error("network: {0}")]
    Network(String),
    #[error("timeout")]
    Timeout,
    #[error("sign-in cancelled")]
    Cancelled,
    #[error("denied: {0}")]
    Denied(String),
    #[error("authorization revoked: sign in again")]
    Revoked,
    #[error("ChatGPT plan usage is no longer granted for this account")]
    PlanWithdrawn,
    #[error("invalid id token: {0}")]
    Identity(String),
    #[error("protocol: {0}")]
    Protocol(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// One installation of the app on a device; reused across sign-ins and
/// accounts so plan usage is attributed per host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostIdFile {
    pub ext_agent_host_id: String,
}

pub fn load_or_create_host_id(path: &Path) -> io::Result<String> {
    if let Ok(text) = std::fs::read_to_string(path)
        && let Ok(file) = serde_json::from_str::<HostIdFile>(&text)
        && file.ext_agent_host_id.starts_with("urn:uuid:")
    {
        return Ok(file.ext_agent_host_id);
    }
    let file = HostIdFile {
        ext_agent_host_id: format!("urn:uuid:{}", story_model::uuid::Uuid::new_v4()),
    };
    write_private(path, serde_json::to_string_pretty(&file)?.as_bytes())?;
    Ok(file.ext_agent_host_id)
}

/// The client OpenAI issued to this account on its first sign-in. Retained
/// even when the code exchange fails so a retry does not register again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    pub client_id: String,
    pub ext_agent_host_id: String,
}

impl Registration {
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let registration: Self = serde_json::from_str(&text).ok()?;
        (registration.client_id != DYNAMIC_CLIENT_ID && !registration.client_id.is_empty())
            .then_some(registration)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_private(path, serde_json::to_string_pretty(self)?.as_bytes())
    }
}

/// Fresh per-attempt values for one authorization request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingAuth {
    pub state: String,
    pub nonce: String,
    pub verifier: String,
    pub port: u16,
}

impl PendingAuth {
    pub fn new(port: u16) -> Self {
        Self {
            state: random_b64(32),
            nonce: random_b64(32),
            verifier: random_b64(64),
            port,
        }
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}{CALLBACK_PATH}", self.port)
    }

    pub fn code_challenge(&self) -> String {
        B64.encode(Sha256::digest(self.verifier.as_bytes()))
    }

    pub fn authorize_url(
        &self,
        host_id: &str,
        registration: Option<&Registration>,
        previous: Option<&Credentials>,
        endpoints: &OAuthEndpoints,
    ) -> String {
        let registered = registration.filter(|r| r.ext_agent_host_id == host_id);
        let mut params: Vec<(&str, String)> = vec![(
            "client_id",
            registered
                .map(|r| r.client_id.clone())
                .unwrap_or_else(|| DYNAMIC_CLIENT_ID.into()),
        )];
        if registered.is_none() {
            params.push(("agent_name_hint", APP_NAME.into()));
        }
        params.push(("ext_agent_host_id", host_id.to_owned()));
        if registered.is_some()
            && let Some(previous) = previous.filter(|c| c.ext_agent_host_id == host_id)
        {
            params.push(("id_token_hint", previous.id_token.clone()));
            if let Some(email) = &previous.email {
                params.push(("login_hint", email.clone()));
            }
        }
        params.extend([
            ("response_type", "code".into()),
            ("redirect_uri", self.redirect_uri()),
            ("scope", SCOPES.into()),
            ("resource", RESOURCE.into()),
            ("state", self.state.clone()),
            ("nonce", self.nonce.clone()),
            ("code_challenge_method", "S256".into()),
            ("code_challenge", self.code_challenge()),
        ]);
        let query = params
            .iter()
            .map(|(k, v)| format!("{k}={}", percent_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{}?{query}", endpoints.authorize)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Callback {
    pub code: String,
    pub client_id: Option<String>,
}

/// Binds the documented loopback port, falling back to any free port (only
/// the port may vary between sign-ins; host, scheme and path are fixed).
pub async fn bind_callback() -> io::Result<(TcpListener, u16)> {
    match TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, CALLBACK_PORT))).await {
        Ok(listener) => Ok((listener, CALLBACK_PORT)),
        Err(_) => {
            let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await?;
            let port = listener.local_addr()?.port();
            Ok((listener, port))
        }
    }
}

/// Serves exactly one callback. Unrelated requests (favicons, prefetches)
/// and malformed or forged attempts are answered and ignored while the
/// listener keeps waiting; each connection gets its own read deadline so a
/// slow one cannot hold up the real callback. `state` is checked before
/// anything else is read from the query, and repeated query keys are refused.
pub async fn wait_for_callback(
    listener: TcpListener,
    pending: &PendingAuth,
    timeout: Duration,
) -> Result<Callback, OAuthError> {
    let deadline = tokio::time::Instant::now() + timeout;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<CallbackOutcome>(1);
    let gates = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = match accepted {
                    Ok(pair) => pair,
                    Err(error) => return Err(OAuthError::Io(error)),
                };
                let Ok(permit) = gates.clone().try_acquire_owned() else {
                    let mut stream = stream;
                    // Bounded: a stalled client here must not hold the accept loop.
                    let _ = tokio::time::timeout(
                        CONNECTION_READ_TIMEOUT,
                        respond(&mut stream, 503, "text/plain", "Busy"),
                    )
                    .await;
                    continue;
                };
                let tx = tx.clone();
                let pending = pending.clone();
                tokio::spawn(async move {
                    let outcome = handle_connection(stream, &pending).await;
                    drop(permit);
                    let _ = tx.send(outcome).await;
                });
            }
            outcome = rx.recv() => match outcome {
                Some(CallbackOutcome::Success(callback)) => return Ok(callback),
                Some(CallbackOutcome::Denied(error)) => return Err(OAuthError::Denied(error)),
                Some(CallbackOutcome::Ignored) | None => {}
            },
            () = tokio::time::sleep_until(deadline) => return Err(OAuthError::Timeout),
        }
    }
}

const MAX_CONNECTIONS: usize = 8;
const CONNECTION_READ_TIMEOUT: Duration = Duration::from_secs(5);

enum CallbackOutcome {
    Success(Callback),
    Denied(String),
    Ignored,
}

async fn handle_connection(mut stream: TcpStream, pending: &PendingAuth) -> CallbackOutcome {
    let read = tokio::time::timeout(CONNECTION_READ_TIMEOUT, read_request_line(&mut stream));
    let Ok(Ok(Some((method, target)))) = read.await else {
        return CallbackOutcome::Ignored;
    };
    let (path, query) = split_target(&target);
    if path != CALLBACK_PATH {
        respond(&mut stream, 404, "text/plain", "Not found").await;
        return CallbackOutcome::Ignored;
    }
    if method != "GET" {
        respond(&mut stream, 405, "text/plain", "Method not allowed").await;
        return CallbackOutcome::Ignored;
    }
    let Ok(query) = parse_query(&query) else {
        respond(&mut stream, 400, "text/plain", "Bad request").await;
        return CallbackOutcome::Ignored;
    };
    if query.get("state") != Some(&pending.state) {
        respond(&mut stream, 400, "text/plain", "Bad request").await;
        return CallbackOutcome::Ignored;
    }
    if let Some(error) = query.get("error") {
        respond(&mut stream, 200, "text/html; charset=utf-8", CALLBACK_PAGE).await;
        return CallbackOutcome::Denied(error.clone());
    }
    let Some(code) = query.get("code").filter(|code| !code.is_empty()) else {
        respond(&mut stream, 400, "text/plain", "Bad request").await;
        return CallbackOutcome::Ignored;
    };
    respond(&mut stream, 200, "text/html; charset=utf-8", CALLBACK_PAGE).await;
    CallbackOutcome::Success(Callback {
        code: code.clone(),
        client_id: query.get("client_id").cloned(),
    })
}

/// Reads one request line (`METHOD target`) within the connection deadline.
async fn read_request_line(stream: &mut TcpStream) -> std::io::Result<Option<(String, String)>> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 || buf.len() + n > MAX_REQUEST_BYTES {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        // The request line ends with CRLF; a bare LF is tolerated.
        let Some(pos) = buf.iter().position(|byte| *byte == b'\n') else {
            continue;
        };
        {
            let line = String::from_utf8_lossy(&buf[..pos])
                .trim_end_matches('\r')
                .to_owned();
            let mut parts = line.split_whitespace();
            return Ok(match (parts.next(), parts.next()) {
                (Some(method), Some(target)) => Some((method.to_owned(), target.to_owned())),
                _ => None,
            });
        }
    }
}

async fn respond(stream: &mut TcpStream, status: u16, content_type: &str, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        503 => "Service Unavailable",
        _ => "OK",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn split_target(target: &str) -> (String, String) {
    let without_fragment = target.split('#').next().unwrap_or_default();
    match without_fragment.split_once('?') {
        Some((path, query)) => (path.to_owned(), query.to_owned()),
        None => (without_fragment.to_owned(), String::new()),
    }
}

fn parse_query(query: &str) -> Result<std::collections::BTreeMap<String, String>, ()> {
    let mut pairs = std::collections::BTreeMap::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = match pair.split_once('=') {
            Some((key, value)) => (percent_decode(key), percent_decode(value)),
            None => (percent_decode(pair), String::new()),
        };
        if pairs.insert(key, value).is_some() {
            return Err(());
        }
    }
    Ok(pairs)
}

fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 3);
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn random_b64(len: usize) -> String {
    let mut bytes = vec![0u8; len];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    B64.encode(bytes)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// A saved ChatGPT connection: the issued client, the verified identity, the
/// tokens and the scopes OpenAI actually granted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Credentials {
    pub email: Option<String>,
    pub issuer: String,
    pub subject: String,
    pub client_id: String,
    pub ext_agent_host_id: String,
    pub id_token: String,
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expires_at: i64,
    pub scopes: Vec<String>,
    pub saved_at: i64,
}

impl Credentials {
    /// True only when the granted scopes include plan usage; identity alone
    /// never authorizes inference.
    pub fn sharing_enabled(&self) -> bool {
        self.scopes.iter().any(|s| s == PLAN_USAGE_SCOPE)
    }

    pub fn expires_within(&self, now: i64, skew_s: i64) -> bool {
        self.access_token.is_empty() || self.expires_at <= now + skew_s
    }

    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let credentials: Self = serde_json::from_str(&text).ok()?;
        (!credentials.access_token.is_empty()
            && !credentials.client_id.is_empty()
            && credentials.client_id != DYNAMIC_CLIENT_ID)
            .then_some(credentials)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_private(path, serde_json::to_string_pretty(self)?.as_bytes())
    }

    pub fn registration(&self) -> Registration {
        Registration {
            client_id: self.client_id.clone(),
            ext_agent_host_id: self.ext_agent_host_id.clone(),
        }
    }
}

/// Resolves the registration a new callback belongs to. A reauthorization may
/// omit `client_id`; a different one than the selected account's is rejected
/// rather than replacing that registration.
pub fn registration_from_callback(
    callback: &Callback,
    host_id: &str,
    saved: Option<&Registration>,
) -> Result<Registration, OAuthError> {
    let issued = callback
        .client_id
        .as_deref()
        .filter(|id| *id != DYNAMIC_CLIENT_ID && !id.is_empty());
    match (issued, saved) {
        (Some(id), Some(saved)) if saved.ext_agent_host_id == host_id && saved.client_id != id => {
            Err(OAuthError::Protocol(
                "callback client_id does not match the selected account's registration".into(),
            ))
        }
        (Some(id), _) => Ok(Registration {
            client_id: id.to_owned(),
            ext_agent_host_id: host_id.to_owned(),
        }),
        (None, Some(saved)) if saved.ext_agent_host_id == host_id => Ok(saved.clone()),
        (None, _) => Err(OAuthError::Protocol(
            "registration incomplete: callback carried no issued client_id".into(),
        )),
    }
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    token_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub subject: String,
    pub email: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IdClaims {
    sub: String,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Jwks {
    #[serde(default)]
    keys: Vec<Jwk>,
}

#[derive(Debug, Default, Deserialize)]
struct Jwk {
    #[serde(default)]
    kid: String,
    #[serde(default)]
    kty: String,
    #[serde(default)]
    n: String,
    #[serde(default)]
    e: String,
}

pub async fn exchange_code(
    pending: &PendingAuth,
    callback: &Callback,
    registration: &Registration,
    endpoints: &OAuthEndpoints,
    http: &reqwest::Client,
) -> Result<Credentials, OAuthError> {
    let form = form_body(&[
        ("grant_type", "authorization_code"),
        ("client_id", &registration.client_id),
        ("code", &callback.code),
        ("code_verifier", &pending.verifier),
        ("redirect_uri", &pending.redirect_uri()),
        ("resource", RESOURCE),
    ]);
    let token = post_token(&form, endpoints, http).await?;
    let id_token = token.id_token.as_deref().ok_or_else(|| {
        OAuthError::Identity(
            "ChatGPT did not return a verifiable identity. Please try signing in again.".into(),
        )
    })?;
    let identity = validate_id_token(
        id_token,
        &registration.client_id,
        Some(&pending.nonce),
        endpoints,
        http,
    )
    .await?;
    let refresh_token = token
        .refresh_token
        .ok_or_else(|| OAuthError::Protocol("token response without refresh_token".into()))?;
    let now = unix_now();
    Ok(Credentials {
        email: identity.email,
        issuer: endpoints.issuer.clone(),
        subject: identity.subject,
        client_id: registration.client_id.clone(),
        ext_agent_host_id: registration.ext_agent_host_id.clone(),
        id_token: id_token.to_owned(),
        access_token: token.access_token,
        refresh_token,
        token_type: token.token_type.unwrap_or_else(|| "Bearer".into()),
        expires_at: now + token.expires_in.unwrap_or(3600),
        scopes: token
            .scope
            .map(|s| s.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default(),
        saved_at: now,
    })
}

/// Rotating refresh: every field the server returns replaces the stored one.
pub async fn refresh(
    credentials: &mut Credentials,
    endpoints: &OAuthEndpoints,
    http: &reqwest::Client,
) -> Result<(), OAuthError> {
    if credentials.refresh_token.is_empty() {
        return Err(OAuthError::Protocol(
            "no refresh token; sign in again".into(),
        ));
    }
    let form = form_body(&[
        ("grant_type", "refresh_token"),
        ("client_id", &credentials.client_id),
        ("refresh_token", &credentials.refresh_token),
        ("resource", RESOURCE),
    ]);
    let token = post_token(&form, endpoints, http).await?;
    let now = unix_now();
    credentials.access_token = token.access_token;
    if let Some(refresh_token) = token.refresh_token {
        credentials.refresh_token = refresh_token;
    }
    if let Some(id_token) = token.id_token {
        credentials.id_token = id_token;
    }
    if let Some(token_type) = token.token_type {
        credentials.token_type = token_type;
    }
    if let Some(scope) = token.scope {
        credentials.scopes = scope.split_whitespace().map(str::to_owned).collect();
    }
    credentials.expires_at = now + token.expires_in.unwrap_or(3600);
    credentials.saved_at = now;
    Ok(())
}

/// Verifies the RS256 signature against OpenAI's published JWKS, then issuer,
/// audience (the issued client id), expiry and the attempt's nonce.
pub async fn validate_id_token(
    id_token: &str,
    audience: &str,
    expected_nonce: Option<&str>,
    endpoints: &OAuthEndpoints,
    http: &reqwest::Client,
) -> Result<Identity, OAuthError> {
    let header =
        jsonwebtoken::decode_header(id_token).map_err(|e| OAuthError::Identity(e.to_string()))?;
    if header.alg != jsonwebtoken::Algorithm::RS256 {
        return Err(OAuthError::Identity(format!(
            "unsupported alg {:?}",
            header.alg
        )));
    }
    let jwks_uri = discover_jwks_uri(endpoints, http).await?;
    let jwks: Jwks = fetch_json(http, &jwks_uri, "jwks").await?;
    let mut rsa_keys = jwks
        .keys
        .iter()
        .filter(|k| k.kty == "RSA" && !k.n.is_empty() && !k.e.is_empty());
    // A `kid` must match exactly; without one only a single-key set is trusted.
    let key = match header.kid.as_deref().filter(|kid| !kid.is_empty()) {
        Some(kid) => rsa_keys.find(|k| k.kid == kid),
        None => match (rsa_keys.next(), rsa_keys.next()) {
            (only, None) => only,
            _ => None,
        },
    }
    .ok_or_else(|| OAuthError::Identity("no matching key in JWKS".into()))?;
    let decoding = jsonwebtoken::DecodingKey::from_rsa_components(&key.n, &key.e)
        .map_err(|e| OAuthError::Identity(e.to_string()))?;
    let mut validation = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::RS256);
    validation.set_issuer(&[endpoints.issuer.as_str()]);
    validation.set_audience(&[audience]);
    validation.required_spec_claims = ["exp", "iss", "aud"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    validation.leeway = 60;
    let token = jsonwebtoken::decode::<IdClaims>(id_token, &decoding, &validation)
        .map_err(|e| OAuthError::Identity(e.to_string()))?;
    let nonce_matches = match expected_nonce {
        Some(expected) => token.claims.nonce.as_deref() == Some(expected),
        None => true,
    };
    if !nonce_matches {
        return Err(OAuthError::Identity("nonce mismatch".into()));
    }
    if token.claims.sub.is_empty() {
        return Err(OAuthError::Identity("empty subject".into()));
    }
    Ok(Identity {
        subject: token.claims.sub,
        email: token.claims.email,
    })
}

async fn discover_jwks_uri(
    endpoints: &OAuthEndpoints,
    http: &reqwest::Client,
) -> Result<String, OAuthError> {
    #[derive(Deserialize)]
    struct Discovery {
        issuer: String,
        jwks_uri: String,
    }
    let discovery: Discovery =
        fetch_json(http, &endpoints.openid_configuration, "discovery").await?;
    if discovery.issuer != endpoints.issuer {
        return Err(OAuthError::Protocol(format!(
            "discovery issuer {} does not match {}",
            discovery.issuer, endpoints.issuer
        )));
    }
    Ok(discovery.jwks_uri)
}

fn form_body(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

async fn post_token(
    form: &str,
    endpoints: &OAuthEndpoints,
    http: &reqwest::Client,
) -> Result<TokenResponse, OAuthError> {
    let response = http
        .post(&endpoints.token)
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body(form.to_owned())
        .send()
        .await
        .map_err(|e| OAuthError::Network(e.to_string()))?;
    let body = read_body(response, "token endpoint").await?;
    serde_json::from_str(&body).map_err(|e| OAuthError::Protocol(format!("token response: {e}")))
}

async fn fetch_json<T: serde::de::DeserializeOwned>(
    http: &reqwest::Client,
    url: &str,
    what: &str,
) -> Result<T, OAuthError> {
    let response = http
        .get(url)
        .send()
        .await
        .map_err(|e| OAuthError::Network(e.to_string()))?;
    let body = read_body(response, what).await?;
    serde_json::from_str(&body).map_err(|e| OAuthError::Protocol(format!("{what}: {e}")))
}

async fn read_body(response: reqwest::Response, what: &str) -> Result<String, OAuthError> {
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|e| OAuthError::Network(e.to_string()))?;
    if !status.is_success() {
        let detail: String = body.chars().take(300).collect();
        return Err(OAuthError::Protocol(format!(
            "{what} HTTP {status}: {detail}"
        )));
    }
    Ok(body)
}

static AUTH_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static AUTHORIZATIONS: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

pub fn auth_epoch() -> u64 {
    AUTH_EPOCH.load(std::sync::atomic::Ordering::Relaxed)
}

/// Retires every token source and in-memory credential issued before now
/// (sign-out, or a new sign-in over an old one). Returns the new epoch.
pub fn invalidate_authorizations() -> u64 {
    AUTH_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// Runs `work` while no credential write or sign-out is in flight, so a
/// refresh that began before a sign-out can never restore the file.
pub async fn with_authorizations<T>(work: impl FnOnce() -> T) -> T {
    let _guard = AUTHORIZATIONS
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    work()
}

/// Supplies the bearer token for the Responses API from one shared
/// credential record. Cached tokens are reused until the skew window; a
/// refresh is forced only by expiry or by the server rejecting a token.
#[derive(Clone)]
pub struct TokenSource {
    inner: Arc<TokenSourceInner>,
}

struct TokenSourceInner {
    credentials: tokio::sync::Mutex<Credentials>,
    epoch: u64,
    path: PathBuf,
    endpoints: OAuthEndpoints,
    http: reqwest::Client,
}

impl TokenSource {
    pub fn new(
        credentials: Credentials,
        path: PathBuf,
        endpoints: OAuthEndpoints,
        http: reqwest::Client,
    ) -> Self {
        Self {
            inner: Arc::new(TokenSourceInner {
                credentials: tokio::sync::Mutex::new(credentials),
                epoch: auth_epoch(),
                path,
                endpoints,
                http,
            }),
        }
    }

    /// The cached token, refreshed when it is within the skew window.
    pub async fn access_token(&self) -> Result<String, OAuthError> {
        let _authorizations = self.lock_live().await?;
        let mut credentials = self.inner.credentials.lock().await;
        if credentials.expires_within(unix_now(), EXPIRY_SKEW_S) {
            self.refresh_locked(&mut credentials).await?;
        }
        Ok(credentials.access_token.clone())
    }

    /// Called after the server rejected `rejected`: refreshes only while that
    /// is still the cached token, so concurrent requests share one refresh.
    pub async fn refresh_after_rejection(&self, rejected: &str) -> Result<String, OAuthError> {
        let _authorizations = self.lock_live().await?;
        let mut credentials = self.inner.credentials.lock().await;
        if credentials.access_token == rejected {
            self.refresh_locked(&mut credentials).await?;
        }
        Ok(credentials.access_token.clone())
    }

    async fn lock_live(&self) -> Result<tokio::sync::MutexGuard<'static, ()>, OAuthError> {
        let guard = AUTHORIZATIONS
            .get_or_init(|| tokio::sync::Mutex::new(()))
            .lock()
            .await;
        if self.inner.epoch != auth_epoch() {
            return Err(OAuthError::Revoked);
        }
        Ok(guard)
    }

    async fn refresh_locked(&self, credentials: &mut Credentials) -> Result<(), OAuthError> {
        let source = &self.inner;
        let previous = credentials.clone();
        let mut refreshed = previous.clone();
        refresh(&mut refreshed, &source.endpoints, &source.http).await?;
        if refreshed.id_token != previous.id_token {
            let identity = validate_id_token(
                &refreshed.id_token,
                &refreshed.client_id,
                None,
                &source.endpoints,
                &source.http,
            )
            .await?;
            if identity.subject != previous.subject {
                return Err(OAuthError::Identity(
                    "refreshed id token names another account".into(),
                ));
            }
        }
        if !refreshed.sharing_enabled() {
            return Err(OAuthError::PlanWithdrawn);
        }
        if source.epoch != auth_epoch() {
            return Err(OAuthError::Revoked);
        }
        if let Err(error) = refreshed.save(&source.path) {
            tracing::warn!(%error, "chatgpt credentials not persisted after refresh");
        }
        *credentials = refreshed;
        Ok(())
    }

    pub async fn snapshot(&self) -> Credentials {
        self.inner.credentials.lock().await.clone()
    }
}

#[async_trait::async_trait]
impl crate::responses::AccessTokenSource for TokenSource {
    async fn access_token(&self) -> Result<String, story_model::ProviderError> {
        TokenSource::access_token(self)
            .await
            .map_err(provider_error)
    }

    async fn refreshed_after_rejection(
        &self,
        rejected: &str,
    ) -> Result<String, story_model::ProviderError> {
        TokenSource::refresh_after_rejection(self, rejected)
            .await
            .map_err(provider_error)
    }
}

fn provider_error(error: OAuthError) -> story_model::ProviderError {
    story_model::ProviderError::Unavailable(error.to_string())
}

fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_round_trip_preserves_every_byte() {
        let raw = "a b+c&d=e%f?g/h#i~j";
        assert_eq!(percent_decode(&percent_encode(raw)), raw);
        assert_eq!(percent_decode("a+b%20c%ZZ"), "a b c%ZZ");
    }

    #[test]
    fn authorize_url_registers_dynamically_then_reuses_the_issued_client() {
        let pending = PendingAuth::new(1455);
        let endpoints = OAuthEndpoints::default();
        let first = pending.authorize_url("urn:uuid:h", None, None, &endpoints);
        assert!(first.starts_with("https://auth.openai.com/api/accounts/authorize?"));
        let query = parse_query(first.split_once('?').unwrap().1).unwrap();
        assert_eq!(query["client_id"], "dynamic_agent_client");
        assert_eq!(query["agent_name_hint"], "StoryTUI");
        assert_eq!(query["redirect_uri"], "http://127.0.0.1:1455/auth/callback");
        assert_eq!(query["code_challenge_method"], "S256");
        assert_eq!(query["code_challenge"], pending.code_challenge());
        assert_eq!(query["code_challenge"].len(), 43);
        assert_eq!(query["scope"], SCOPES);
        assert!(!query.contains_key("id_token_hint"));

        let registration = Registration {
            client_id: "oaiapp_abc".into(),
            ext_agent_host_id: "urn:uuid:h".into(),
        };
        let previous = Credentials {
            email: Some("me@example.com".into()),
            id_token: "idt".into(),
            ext_agent_host_id: "urn:uuid:h".into(),
            ..serde_json::from_str(&serde_json::to_string(&test_credentials()).unwrap()).unwrap()
        };
        let again = pending.authorize_url(
            "urn:uuid:h",
            Some(&registration),
            Some(&previous),
            &endpoints,
        );
        let query = parse_query(again.split_once('?').unwrap().1).unwrap();
        assert_eq!(query["client_id"], "oaiapp_abc");
        assert!(!query.contains_key("agent_name_hint"));
        assert_eq!(query["id_token_hint"], "idt");
        assert_eq!(query["login_hint"], "me@example.com");
    }

    #[test]
    fn registration_from_callback_keeps_saved_client_for_reauthorization() {
        let saved = Registration {
            client_id: "oaiapp_abc".into(),
            ext_agent_host_id: "urn:uuid:h".into(),
        };
        let issued = Callback {
            code: "c".into(),
            client_id: Some("oaiapp_new".into()),
        };
        assert!(registration_from_callback(&issued, "urn:uuid:h", Some(&saved)).is_err());
        assert_eq!(
            registration_from_callback(&issued, "urn:uuid:h", None)
                .unwrap()
                .client_id,
            "oaiapp_new"
        );
        let omitted = Callback {
            code: "c".into(),
            client_id: None,
        };
        assert_eq!(
            registration_from_callback(&omitted, "urn:uuid:h", Some(&saved)).unwrap(),
            saved
        );
        assert!(registration_from_callback(&omitted, "urn:uuid:h", None).is_err());
        let dynamic = Callback {
            code: "c".into(),
            client_id: Some(DYNAMIC_CLIENT_ID.into()),
        };
        assert!(registration_from_callback(&dynamic, "urn:uuid:h", None).is_err());
    }

    fn test_credentials() -> Credentials {
        Credentials {
            email: Some("me@example.com".into()),
            issuer: "https://auth.openai.com".into(),
            subject: "sub".into(),
            client_id: "oaiapp_abc".into(),
            ext_agent_host_id: "urn:uuid:h".into(),
            id_token: "idt".into(),
            access_token: "at".into(),
            refresh_token: "rt".into(),
            token_type: "Bearer".into(),
            expires_at: 10,
            scopes: vec![PLAN_USAGE_SCOPE.into(), "openid".into()],
            saved_at: 0,
        }
    }

    #[cfg(unix)]
    #[test]
    fn credentials_and_host_id_persist_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/chatgpt-auth.json");
        let credentials = test_credentials();
        credentials.save(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(mode.permissions().mode() & 0o777, 0o600);
        assert_eq!(Credentials::load(&path), Some(credentials.clone()));
        assert!(credentials.sharing_enabled());
        assert!(credentials.expires_within(0, EXPIRY_SKEW_S));

        let host_path = dir.path().join("chatgpt-host.json");
        let host = load_or_create_host_id(&host_path).unwrap();
        assert!(host.starts_with("urn:uuid:"));
        assert_eq!(load_or_create_host_id(&host_path).unwrap(), host);
        std::fs::write(&host_path, "{\"ext_agent_host_id\":\"nope\"}").unwrap();
        let rotated = load_or_create_host_id(&host_path).unwrap();
        assert!(rotated.starts_with("urn:uuid:") && rotated != host);

        let reg_path = dir.path().join("chatgpt-client.json");
        assert!(Registration::load(&reg_path).is_none());
        credentials.registration().save(&reg_path).unwrap();
        assert_eq!(
            Registration::load(&reg_path),
            Some(credentials.registration())
        );
        std::fs::write(
            &reg_path,
            "{\"client_id\":\"dynamic_agent_client\",\"ext_agent_host_id\":\"urn:uuid:h\"}",
        )
        .unwrap();
        assert!(Registration::load(&reg_path).is_none());
    }
}
