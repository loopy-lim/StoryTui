//! [`ResponsesApiProvider`] — adapter for OpenAI's public Responses API as
//! reached through the "Sign in with ChatGPT" plan-usage flow.
//!
//! The route departs from chat-completions in ways the server enforces:
//! system messages travel as the top-level `instructions` string (explicit
//! system items in `input` are rejected), sampling and bookkeeping fields
//! (`temperature`, `max_output_tokens`, `previous_response_id`, ...) are
//! omitted, `store` is pinned to `false`, and the stream terminates with
//! `response.completed` instead
//! of a `[DONE]` sentinel. Every request is streamed; the non-streaming trait
//! methods drain the stream internally.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::redirect::Policy;
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::{Deserialize, Serialize};
use story_model::uuid::Uuid;
use story_model::{
    ChatMessage, DirectorPlan, DirectorRequest, GeneratedTurnDraft, ProviderCapabilities,
    ProviderError, ProviderHealth, TokenUsage, TranslationRequest, TranslationResult, TurnRequest,
    WriterEvent, WriterFinish, WriterRequest,
};
use tokio::sync::mpsc::Sender;
use tokio_util::sync::CancellationToken;

use crate::narration_stream::NarrationStreamExtractor;
use crate::openai_compatible::is_loopback_base_url;
use crate::provider::LlmProvider;
use crate::recovery::{
    ParseOutcome, parse_director_plan, parse_generated_choices, parse_generated_turn,
};
use crate::sse::{SseEvent, SseParser};

const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
const PROBE_TIMEOUT_MS: u64 = 5_000;
const BASE_BACKOFF_MS: u64 = 400;
const MAX_BACKOFF_MS: u64 = 5_000;
const JITTER_MS: u64 = 250;
const FINISH_STOP: &str = "stop";
const TURN_SCHEMA_NAME: &str = "story_turn";
const DIRECTOR_SCHEMA_NAME: &str = "director_plan";

const EVENT_OUTPUT_TEXT_DELTA: &str = "response.output_text.delta";
const EVENT_COMPLETED: &str = "response.completed";
const EVENT_FAILED: &str = "response.failed";
const EVENT_INCOMPLETE: &str = "response.incomplete";
const EVENT_ERROR: &str = "error";

/// Connection settings for the Responses API route.
///
/// `http` is accepted only for loopback hosts (test doubles); anything
/// reachable beyond this machine must use `https`. Sampling and output-cap
/// knobs are deliberately absent: the route rejects them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResponsesConfig {
    /// API root; a trailing slash is trimmed.
    pub base_url: String,
    pub model: String,
    /// Model slug for translation passes; unset, empty, or blank falls back
    /// to `model`.
    pub translation_model: Option<String>,
    /// Deadline in milliseconds for one request including its streamed body.
    pub request_timeout_ms: u64,
    pub connect_timeout_ms: u64,
    /// Extra attempts after a 5xx, connect error, or timeout.
    pub max_retries: u32,
}

impl Default for ResponsesConfig {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.to_string(),
            model: String::new(),
            translation_model: None,
            request_timeout_ms: 180_000,
            connect_timeout_ms: 3_000,
            max_retries: 2,
        }
    }
}

/// Supplies the bearer token for each request.
///
/// Polled per request; a 401 triggers exactly one refresh-and-retry, so an
/// implementation must return a freshly refreshed token rather than the
/// cached one that was just rejected.
#[async_trait]
pub trait AccessTokenSource: Send + Sync {
    async fn access_token(&self) -> Result<String, ProviderError>;

    /// The server answered 401 to `rejected`. Returns a token that differs
    /// from it when the source can issue one; implementations that cannot
    /// tell simply hand out their current token again.
    async fn refreshed_after_rejection(&self, rejected: &str) -> Result<String, ProviderError> {
        let _ = rejected;
        self.access_token().await
    }
}

/// OpenAI Responses API provider backed by a ChatGPT-plan access token.
///
/// Holds a `reqwest::Client` with no redirects and no client-wide request
/// timeout: each attempt is bounded by `request_timeout_ms` through
/// [`tokio::time::timeout`] so the streamed body shares the deadline.
pub struct ResponsesApiProvider {
    config: ResponsesConfig,
    client: Client,
    tokens: Arc<dyn AccessTokenSource>,
    /// Set to `false` for the rest of the session once the server rejects
    /// the `text.format` schema with HTTP 400.
    structured_supported: AtomicBool,
}

impl ResponsesApiProvider {
    /// Build the provider without touching the network. Trims trailing
    /// slashes from `base_url` and rejects a non-`https` scheme unless the
    /// host is loopback.
    pub fn new(
        mut config: ResponsesConfig,
        tokens: Arc<dyn AccessTokenSource>,
    ) -> Result<Self, ProviderError> {
        config.base_url = normalize_base_url(&config.base_url)?;
        let client = Client::builder()
            .connect_timeout(Duration::from_millis(config.connect_timeout_ms))
            .redirect(Policy::none())
            .build()
            .map_err(|e| ProviderError::Protocol(format!("client build: {e}")))?;
        Ok(Self {
            config,
            client,
            tokens,
            structured_supported: AtomicBool::new(true),
        })
    }

    fn responses_url(&self) -> String {
        format!("{}/responses", self.config.base_url)
    }

    fn models_url(&self) -> String {
        format!("{}/models", self.config.base_url)
    }

    fn structured_enabled(&self) -> bool {
        self.structured_supported.load(Ordering::Relaxed)
    }

    fn disable_structured(&self) {
        self.structured_supported.store(false, Ordering::Relaxed);
    }

    /// An empty or whitespace-only `translation_model` counts as unset.
    fn translation_model(&self) -> &str {
        self.config
            .translation_model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .unwrap_or(&self.config.model)
    }

    async fn current_token(&self) -> Result<String, AttemptFailure> {
        self.tokens
            .access_token()
            .await
            .map_err(AttemptFailure::Fatal)
    }

    /// Send `build` with a bearer token; on the first 401 fetch a fresh
    /// token and send once more. Any 401 response returned here has already
    /// had that refresh.
    async fn send_authenticated<F>(&self, build: F) -> Result<reqwest::Response, AttemptFailure>
    where
        F: Fn(&Client, &str) -> RequestBuilder,
    {
        let mut token = self.current_token().await?;
        let mut refreshed = false;
        loop {
            let response = build(&self.client, &token)
                .send()
                .await
                .map_err(|e| AttemptFailure::Transport(map_send_error(e)))?;
            if response.status() != StatusCode::UNAUTHORIZED || refreshed {
                return Ok(response);
            }
            token = self
                .tokens
                .refreshed_after_rejection(&token)
                .await
                .map_err(AttemptFailure::Fatal)?;
            refreshed = true;
        }
    }

    async fn attempt<F>(
        &self,
        body: &RequestBody,
        cancel: &CancellationToken,
        sink: Option<&Sender<WriterEvent>>,
        emitted: &mut bool,
        on_text: &mut F,
        extractor: &mut NarrationStreamExtractor,
    ) -> Result<StreamOutcome, AttemptFailure>
    where
        F: FnMut(&str, &mut NarrationStreamExtractor) -> String,
    {
        let url = self.responses_url();
        let response = self
            .send_authenticated(|client, token| client.post(&url).bearer_auth(token).json(body))
            .await?;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            return Err(AttemptFailure::Unauthorized);
        }
        if status == StatusCode::BAD_REQUEST && body.text.is_some() {
            return Err(AttemptFailure::SchemaRejected);
        }
        if status.is_client_error() {
            return Err(AttemptFailure::ClientError(status.as_u16()));
        }
        if !status.is_success() {
            return Err(AttemptFailure::ServerError(status.as_u16()));
        }
        self.pump_stream(response, cancel, sink, emitted, on_text, extractor)
            .await
    }

    /// Read the SSE body until `response.completed`, appending every
    /// `response.output_text.delta` to the full text and forwarding whatever
    /// `on_text` derives from it (empty output is not forwarded). `emitted`
    /// latches once the sink accepts a chunk; a retry after that point would
    /// duplicate visible text.
    async fn pump_stream<F>(
        &self,
        response: reqwest::Response,
        cancel: &CancellationToken,
        sink: Option<&Sender<WriterEvent>>,
        emitted: &mut bool,
        on_text: &mut F,
        extractor: &mut NarrationStreamExtractor,
    ) -> Result<StreamOutcome, AttemptFailure>
    where
        F: FnMut(&str, &mut NarrationStreamExtractor) -> String,
    {
        let mut stream = response.bytes_stream();
        let mut parser = SseParser::new();
        let mut full_text = String::new();
        let mut usage = None;
        let mut completed = false;

        loop {
            let chunk = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(AttemptFailure::Cancelled),
                chunk = stream.next() => chunk,
            };
            let Some(chunk) = chunk else {
                break;
            };
            let bytes = chunk.map_err(|e| AttemptFailure::Transport(map_send_error(e)))?;
            for event in parser.feed(&bytes) {
                match event {
                    SseEvent::Data(payload) => {
                        let Some(event) = decode_event(&payload) else {
                            continue;
                        };
                        match event.kind.as_str() {
                            EVENT_OUTPUT_TEXT_DELTA => {
                                let Some(delta) = event.delta.filter(|d| !d.is_empty()) else {
                                    continue;
                                };
                                full_text.push_str(&delta);
                                let visible = on_text(&delta, extractor);
                                if !visible.is_empty()
                                    && let Some(sink) = sink
                                {
                                    tokio::select! {
                                        biased;
                                        _ = cancel.cancelled() => return Err(AttemptFailure::Cancelled),
                                        sent = sink.send(WriterEvent::Chunk { text: visible }) => *emitted |= sent.is_ok(),
                                    }
                                }
                            }
                            EVENT_COMPLETED => {
                                usage = event
                                    .response
                                    .and_then(|response| response.usage)
                                    .and_then(UsageRaw::into_usage);
                                completed = true;
                            }
                            EVENT_FAILED => {
                                let code = event
                                    .response
                                    .and_then(|response| response.error)
                                    .and_then(|error| error.code)
                                    .unwrap_or_else(|| "unknown".to_string());
                                // Plan-usage refusals are not connection
                                // trouble: retrying spends nothing but time.
                                let error = if code.starts_with("subscription_sharing_") {
                                    ProviderError::Quota { scope: code }
                                } else {
                                    ProviderError::Unavailable(format!("response.failed:{code}"))
                                };
                                return Err(AttemptFailure::Fatal(error));
                            }
                            EVENT_INCOMPLETE => {
                                let reason = event
                                    .response
                                    .and_then(|response| response.incomplete_details)
                                    .and_then(|details| details.reason)
                                    .unwrap_or_else(|| "unknown".to_string());
                                return Err(AttemptFailure::Fatal(ProviderError::Protocol(
                                    format!("response.incomplete:{reason}"),
                                )));
                            }
                            EVENT_ERROR => {
                                return Err(AttemptFailure::Fatal(ProviderError::Protocol(
                                    error_message(&event),
                                )));
                            }
                            _ => {}
                        }
                    }
                    SseEvent::Done => break,
                    SseEvent::Incomplete => {}
                }
                if completed {
                    break;
                }
            }
            if completed || parser.is_done() {
                break;
            }
        }

        if !completed {
            return Err(AttemptFailure::Fatal(ProviderError::Protocol(
                "stream ended without response.completed".to_string(),
            )));
        }
        Ok(StreamOutcome { full_text, usage })
    }

    /// The retry ladder around [`Self::attempt`]. The HTTP 400 structured-
    /// output fallback and the 401 refresh do not consume `max_retries`;
    /// nothing is retried once a chunk has been surfaced.
    async fn stream_with_retries<F>(
        &self,
        spec: &RequestSpec<'_>,
        cancel: &CancellationToken,
        sink: Option<&Sender<WriterEvent>>,
        mut on_text: F,
    ) -> Result<StreamOutcome, ProviderError>
    where
        F: FnMut(&str, &mut NarrationStreamExtractor) -> String,
    {
        let timeout = Duration::from_millis(self.config.request_timeout_ms);
        let mut schema_suppressed = false;
        let mut retries_used = 0u32;

        loop {
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let with_schema =
                !schema_suppressed && spec.schema.is_some() && self.structured_enabled();
            let body = spec.build(with_schema);
            let mut emitted = false;
            // A fresh extractor per attempt: one that stopped mid-JSON on a
            // failed try must not color the next.
            let mut extractor = NarrationStreamExtractor::new();
            let attempt = tokio::time::timeout(
                timeout,
                self.attempt(
                    &body,
                    cancel,
                    sink,
                    &mut emitted,
                    &mut on_text,
                    &mut extractor,
                ),
            );
            let failure = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                outcome = attempt => match outcome {
                    Err(_elapsed) => AttemptFailure::Timeout,
                    Ok(Ok(summary)) => return Ok(summary),
                    Ok(Err(failure)) => failure,
                },
            };

            let budget_left = retries_used < self.config.max_retries;
            match failure {
                AttemptFailure::SchemaRejected if with_schema => {
                    tracing::warn!(
                        target: "story_provider::responses",
                        model = %spec.model,
                        "json_schema rejected with HTTP 400; retrying without text.format and disabling structured output for the session"
                    );
                    self.disable_structured();
                    schema_suppressed = true;
                    continue;
                }
                AttemptFailure::ServerError(_) if budget_left => {}
                AttemptFailure::Timeout | AttemptFailure::Transport(_)
                    if budget_left && !emitted => {}
                failure => return Err(failure.into_provider_error(self.config.request_timeout_ms)),
            }
            retries_used += 1;
            Self::sleep_or_cancel(retries_used - 1, cancel).await?;
        }
    }

    async fn sleep_or_cancel(
        attempt: u32,
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            _ = tokio::time::sleep(backoff(attempt)) => Ok(()),
        }
    }
}

/// Why one attempt failed, before the retry policy decides what to do with it.
#[derive(Debug)]
enum AttemptFailure {
    Cancelled,
    Timeout,
    /// 401 persisted after the single token refresh.
    Unauthorized,
    /// 400 on a request that carried `text.format`.
    SchemaRejected,
    ClientError(u16),
    ServerError(u16),
    /// Connect, send, or body-read failure.
    Transport(ProviderError),
    /// Never retried: token-source failure or a terminal stream event.
    Fatal(ProviderError),
}

impl AttemptFailure {
    fn into_provider_error(self, request_timeout_ms: u64) -> ProviderError {
        match self {
            Self::Cancelled => ProviderError::Cancelled,
            Self::Timeout => ProviderError::Timeout {
                ms: request_timeout_ms,
            },
            Self::Unauthorized => ProviderError::Unavailable("unauthorized".to_string()),
            Self::SchemaRejected => ProviderError::Protocol("HTTP 400".to_string()),
            Self::ClientError(code) | Self::ServerError(code) => {
                ProviderError::Protocol(format!("HTTP {code}"))
            }
            Self::Transport(error) | Self::Fatal(error) => error,
        }
    }
}

struct StreamOutcome {
    full_text: String,
    usage: Option<TokenUsage>,
}

/// Everything one request needs on the wire, minus the schema decision.
struct RequestSpec<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    schema: Option<&'a serde_json::Value>,
    schema_name: &'static str,
}

impl<'a> RequestSpec<'a> {
    fn new(
        model: &'a str,
        messages: &'a [ChatMessage],
        schema: Option<&'a serde_json::Value>,
        schema_name: &'static str,
    ) -> Self {
        Self {
            model,
            messages,
            schema,
            schema_name,
        }
    }

    /// `with_schema` must only be `true` when `schema` is `Some`.
    fn build(&self, with_schema: bool) -> RequestBody {
        let mut instructions = Vec::new();
        let mut input = Vec::new();
        for message in self.messages {
            match message.role.as_str() {
                "system" => instructions.push(message.content.as_str()),
                "user" | "assistant" => input.push(InputItem {
                    role: message.role.clone(),
                    content: message.content.clone(),
                }),
                _ => {}
            }
        }
        RequestBody {
            model: self.model.to_string(),
            instructions: instructions.join("\n\n"),
            input,
            store: false,
            stream: true,
            text: self
                .schema
                .filter(|_| with_schema)
                .map(|schema| TextConfig {
                    format: JsonSchemaFormat {
                        kind: "json_schema",
                        name: self.schema_name,
                        schema: schema.clone(),
                        strict: false,
                    },
                }),
        }
    }
}

/// The engine stamps `"mock"` into request DTOs when it has no preference;
/// any other non-empty id is honored over the configured model.
fn resolve_model<'a>(configured: &'a str, requested: &'a str) -> &'a str {
    if requested.is_empty() || requested == "mock" {
        configured
    } else {
        requested
    }
}

/// A schema whose only property is `choices` marks a choice-refresh turn,
/// parsed by [`parse_generated_choices`] rather than the full-turn parser.
fn is_choice_only_request(request: &TurnRequest) -> bool {
    request
        .json_schema
        .as_ref()
        .and_then(|schema| schema.get("properties"))
        .and_then(serde_json::Value::as_object)
        .is_some_and(|properties| properties.len() == 1 && properties.contains_key("choices"))
}

fn parse_turn(request: &TurnRequest, full_text: &str) -> Result<ParseOutcome, ProviderError> {
    if is_choice_only_request(request) {
        parse_generated_choices(full_text, request.generation_id)
    } else {
        parse_generated_turn(full_text, request.generation_id)
    }
}

fn finish_translation(summary: StreamOutcome) -> Result<TranslationResult, ProviderError> {
    if summary.full_text.trim().is_empty() {
        return Err(ProviderError::Protocol(
            "empty translation response".to_string(),
        ));
    }
    Ok(TranslationResult {
        text: summary.full_text,
        usage: summary.usage,
    })
}

fn normalize_base_url(raw: &str) -> Result<String, ProviderError> {
    let trimmed = raw.trim().trim_end_matches('/');
    let rejected = || ProviderError::Protocol(format!("invalid base_url: {raw}"));
    let (scheme, rest) = trimmed.split_once("://").ok_or_else(rejected)?;
    let accepted = if scheme.eq_ignore_ascii_case("https") {
        true
    } else if scheme.eq_ignore_ascii_case("http") {
        is_loopback_base_url(trimmed)
    } else {
        false
    };
    if !accepted || rest.is_empty() || rest.starts_with('/') {
        return Err(rejected());
    }
    Ok(trimmed.to_string())
}

fn backoff(attempt: u32) -> Duration {
    let base = BASE_BACKOFF_MS.saturating_mul(1u64 << attempt.min(4));
    Duration::from_millis((base + jitter_ms()).min(MAX_BACKOFF_MS))
}

fn jitter_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| u64::from(elapsed.subsec_micros()) % JITTER_MS)
}

fn map_send_error(error: reqwest::Error) -> ProviderError {
    if error.is_connect() {
        ProviderError::Unavailable(format!("connect: {error}"))
    } else {
        ProviderError::Protocol(format!("transport: {error}"))
    }
}

fn log_usage(stage: &str, id: Uuid, model: &str, usage: Option<&TokenUsage>) {
    match usage {
        Some(usage) => tracing::info!(
            target: "story_provider::responses",
            %id,
            model,
            stage,
            prompt_tokens = usage.prompt_tokens,
            completion_tokens = usage.completion_tokens,
            total_tokens = usage.total_tokens,
            "token usage"
        ),
        None => tracing::info!(
            target: "story_provider::responses",
            %id,
            model,
            stage,
            "token usage unavailable (stream carried no usage)"
        ),
    }
}

fn decode_event(payload: &str) -> Option<StreamEvent> {
    serde_json::from_str(payload).ok()
}

fn error_message(event: &StreamEvent) -> String {
    if let Some(message) = &event.message {
        return message.clone();
    }
    event
        .error
        .as_ref()
        .and_then(|error| error.message.clone().or_else(|| error.code.clone()))
        .unwrap_or_else(|| "unknown error".to_string())
}

// ---------------------------------------------------------------------------
// Wire shapes
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct RequestBody {
    model: String,
    instructions: String,
    input: Vec<InputItem>,
    store: bool,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<TextConfig>,
}

#[derive(Serialize)]
struct InputItem {
    role: String,
    content: String,
}

#[derive(Serialize)]
struct TextConfig {
    format: JsonSchemaFormat,
}

#[derive(Serialize)]
struct JsonSchemaFormat {
    #[serde(rename = "type")]
    kind: &'static str,
    name: &'static str,
    schema: serde_json::Value,
    strict: bool,
}

#[derive(Deserialize)]
struct ModelsResponse {
    #[serde(default)]
    models: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    slug: String,
    #[serde(default)]
    visibility: String,
}

#[derive(Deserialize)]
struct StreamEvent {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    delta: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    error: Option<EventError>,
    #[serde(default)]
    response: Option<EventResponse>,
}

#[derive(Deserialize)]
struct EventResponse {
    #[serde(default)]
    usage: Option<UsageRaw>,
    #[serde(default)]
    error: Option<EventError>,
    #[serde(default)]
    incomplete_details: Option<IncompleteDetails>,
}

#[derive(Deserialize)]
struct EventError {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
struct IncompleteDetails {
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize)]
struct UsageRaw {
    #[serde(default)]
    input_tokens: Option<u32>,
    #[serde(default)]
    output_tokens: Option<u32>,
    #[serde(default)]
    total_tokens: Option<u32>,
}

impl UsageRaw {
    fn into_usage(self) -> Option<TokenUsage> {
        let prompt_tokens = self.input_tokens?;
        let completion_tokens = self.output_tokens.unwrap_or(0);
        Some(TokenUsage {
            prompt_tokens,
            completion_tokens,
            total_tokens: self
                .total_tokens
                .unwrap_or_else(|| prompt_tokens.saturating_add(completion_tokens)),
        })
    }
}

#[async_trait]
impl LlmProvider for ResponsesApiProvider {
    fn id(&self) -> &str {
        "openai-responses"
    }

    fn model_name(&self) -> &str {
        &self.config.model
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            supports_structured_output: self.structured_enabled(),
            supports_director: true,
            supports_streaming: true,
            supports_translation: true,
        }
    }

    async fn health(&self) -> Result<ProviderHealth, ProviderError> {
        let url = self.models_url();
        let probe = tokio::time::timeout(
            Duration::from_millis(PROBE_TIMEOUT_MS),
            self.send_authenticated(|client, token| client.get(&url).bearer_auth(token)),
        )
        .await;
        let response = match probe {
            Ok(Ok(response)) => response,
            Ok(Err(AttemptFailure::Fatal(error))) => {
                tracing::warn!(
                    target: "story_provider::responses",
                    error = %error,
                    "access token unavailable during health probe"
                );
                return Ok(ProviderHealth::Misconfigured);
            }
            Ok(Err(_)) | Err(_) => return Ok(ProviderHealth::Unavailable),
        };
        Ok(match response.status().as_u16() {
            200..=299 => ProviderHealth::Ready,
            401 | 403 => ProviderHealth::Misconfigured,
            500..=599 => ProviderHealth::Degraded,
            _ => ProviderHealth::Unavailable,
        })
    }

    async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        let url = self.models_url();
        let fetch = async {
            let response = self
                .send_authenticated(|client, token| client.get(&url).bearer_auth(token))
                .await?;
            let status = response.status();
            if status == StatusCode::UNAUTHORIZED {
                return Err(AttemptFailure::Unauthorized);
            }
            if !status.is_success() {
                return Err(AttemptFailure::Fatal(ProviderError::Protocol(format!(
                    "HTTP {}",
                    status.as_u16()
                ))));
            }
            let listing: ModelsResponse = response.json().await.map_err(|error| {
                AttemptFailure::Transport(ProviderError::Protocol(format!(
                    "models response decode failed: {error}"
                )))
            })?;
            Ok::<_, AttemptFailure>(listing)
        };
        let listing =
            match tokio::time::timeout(Duration::from_millis(PROBE_TIMEOUT_MS), fetch).await {
                Ok(Ok(listing)) => listing,
                Ok(Err(failure)) => return Err(failure.into_provider_error(PROBE_TIMEOUT_MS)),
                Err(_elapsed) => {
                    return Err(ProviderError::Timeout {
                        ms: PROBE_TIMEOUT_MS,
                    });
                }
            };
        Ok(listing
            .models
            .into_iter()
            .filter(|model| model.visibility == "list")
            .map(|model| model.slug)
            .filter(|slug| !slug.trim().is_empty())
            .collect())
    }

    async fn generate_turn(
        &self,
        request: TurnRequest,
        cancel: CancellationToken,
    ) -> Result<GeneratedTurnDraft, ProviderError> {
        let spec = RequestSpec::new(
            resolve_model(&self.config.model, &request.model),
            &request.messages,
            request.json_schema.as_ref(),
            TURN_SCHEMA_NAME,
        );
        let summary = self
            .stream_with_retries(&spec, &cancel, None, |_, _| String::new())
            .await?;
        let mut draft = parse_turn(&request, &summary.full_text)?.draft;
        if draft.usage.is_none() {
            draft.usage = summary.usage;
        }
        log_usage(
            "turn",
            request.generation_id,
            spec.model,
            draft.usage.as_ref(),
        );
        Ok(draft)
    }

    async fn direct(
        &self,
        request: DirectorRequest,
        cancel: CancellationToken,
    ) -> Result<DirectorPlan, ProviderError> {
        let spec = RequestSpec::new(
            resolve_model(&self.config.model, &request.model),
            &request.messages,
            request.json_schema.as_ref(),
            DIRECTOR_SCHEMA_NAME,
        );
        let summary = self
            .stream_with_retries(&spec, &cancel, None, |_, _| String::new())
            .await?;
        parse_director_plan(&summary.full_text)
    }

    async fn write_stream(
        &self,
        request: WriterRequest,
        sink: Sender<WriterEvent>,
        cancel: CancellationToken,
    ) -> Result<WriterFinish, ProviderError> {
        let spec = RequestSpec::new(
            resolve_model(&self.config.model, &request.model),
            &request.messages,
            None,
            TURN_SCHEMA_NAME,
        );
        let summary = self
            .stream_with_retries(&spec, &cancel, Some(&sink), |delta, _| delta.to_owned())
            .await?;
        let finish_reason = Some(FINISH_STOP.to_string());
        let _ = sink.try_send(WriterEvent::Done {
            usage: summary.usage.clone(),
            finish_reason: finish_reason.clone(),
        });
        log_usage(
            "writer",
            request.generation_id,
            spec.model,
            summary.usage.as_ref(),
        );
        Ok(WriterFinish {
            generation_id: request.generation_id,
            full_text: summary.full_text,
            usage: summary.usage,
            finish_reason,
        })
    }

    async fn generate_turn_stream(
        &self,
        request: TurnRequest,
        sink: Sender<WriterEvent>,
        cancel: CancellationToken,
    ) -> Result<GeneratedTurnDraft, ProviderError> {
        let spec = RequestSpec::new(
            resolve_model(&self.config.model, &request.model),
            &request.messages,
            request.json_schema.as_ref(),
            TURN_SCHEMA_NAME,
        );
        let summary = self
            .stream_with_retries(&spec, &cancel, Some(&sink), |delta, extractor| {
                extractor.feed(delta)
            })
            .await?;
        let _ = sink.try_send(WriterEvent::Done {
            usage: summary.usage.clone(),
            finish_reason: Some(FINISH_STOP.to_string()),
        });
        let mut draft = parse_turn(&request, &summary.full_text)?.draft;
        if draft.usage.is_none() {
            draft.usage = summary.usage;
        }
        log_usage(
            "turn",
            request.generation_id,
            spec.model,
            draft.usage.as_ref(),
        );
        Ok(draft)
    }

    async fn translate(
        &self,
        request: TranslationRequest,
        cancel: CancellationToken,
    ) -> Result<TranslationResult, ProviderError> {
        let spec = RequestSpec::new(
            self.translation_model(),
            &request.messages,
            None,
            TURN_SCHEMA_NAME,
        );
        let summary = self
            .stream_with_retries(&spec, &cancel, None, |_, _| String::new())
            .await?;
        finish_translation(summary)
    }

    async fn translate_stream(
        &self,
        request: TranslationRequest,
        sink: Sender<WriterEvent>,
        cancel: CancellationToken,
    ) -> Result<TranslationResult, ProviderError> {
        let spec = RequestSpec::new(
            self.translation_model(),
            &request.messages,
            None,
            TURN_SCHEMA_NAME,
        );
        let summary = self
            .stream_with_retries(&spec, &cancel, Some(&sink), |delta, _| delta.to_owned())
            .await?;
        let _ = sink.try_send(WriterEvent::Done {
            usage: summary.usage.clone(),
            finish_reason: Some(FINISH_STOP.to_string()),
        });
        finish_translation(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_requires_https_unless_loopback() {
        assert_eq!(
            normalize_base_url("https://api.openai.com/v1/").unwrap(),
            "https://api.openai.com/v1"
        );
        assert_eq!(
            normalize_base_url("http://127.0.0.1:8080///").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            normalize_base_url(" http://localhost:1234 ").unwrap(),
            "http://localhost:1234"
        );
        assert!(normalize_base_url("http://192.168.0.5:8080").is_err());
        assert!(normalize_base_url("http://example.com/v1").is_err());
        assert!(normalize_base_url("api.openai.com/v1").is_err());
        assert!(normalize_base_url("ftp://127.0.0.1").is_err());
        assert!(normalize_base_url("https:///v1").is_err());
        assert!(normalize_base_url("https://").is_err());
    }

    #[test]
    fn default_config_matches_the_public_route() {
        let config = ResponsesConfig::default();
        assert_eq!(config.base_url, "https://api.openai.com/v1");
        assert_eq!(config.model, "");
        assert_eq!(config.translation_model, None);
        assert_eq!(config.request_timeout_ms, 180_000);
        assert_eq!(config.connect_timeout_ms, 3_000);
        assert_eq!(config.max_retries, 2);
    }

    #[test]
    fn backoff_grows_and_stays_capped() {
        let first = backoff(0);
        let third = backoff(3);
        assert!(first >= Duration::from_millis(BASE_BACKOFF_MS));
        assert!(third > first, "{third:?} must exceed {first:?}");
        assert!(backoff(50) <= Duration::from_millis(MAX_BACKOFF_MS));
    }

    #[test]
    fn request_body_splits_system_messages_into_instructions() {
        let messages = vec![
            ChatMessage {
                role: "system".to_string(),
                content: "first".to_string(),
            },
            ChatMessage {
                role: "user".to_string(),
                content: "hello".to_string(),
            },
            ChatMessage {
                role: "tool".to_string(),
                content: "dropped".to_string(),
            },
            ChatMessage {
                role: "system".to_string(),
                content: "second".to_string(),
            },
            ChatMessage {
                role: "assistant".to_string(),
                content: "hi".to_string(),
            },
        ];
        let schema = serde_json::json!({"type": "object"});
        let spec = RequestSpec::new("gpt-test", &messages, Some(&schema), TURN_SCHEMA_NAME);

        let plain: serde_json::Value =
            serde_json::to_value(spec.build(false)).expect("serializable body");
        assert_eq!(plain["instructions"], "first\n\nsecond");
        assert_eq!(
            plain["input"],
            serde_json::json!([
                {"role": "user", "content": "hello"},
                {"role": "assistant", "content": "hi"},
            ])
        );
        assert_eq!(plain["store"], false);
        assert_eq!(plain["stream"], true);
        assert_eq!(plain["model"], "gpt-test");
        assert!(plain.get("text").is_none());

        let constrained: serde_json::Value =
            serde_json::to_value(spec.build(true)).expect("serializable body");
        assert_eq!(
            constrained["text"],
            serde_json::json!({
                "format": {
                    "type": "json_schema",
                    "name": "story_turn",
                    "schema": {"type": "object"},
                    "strict": false,
                }
            })
        );
    }

    #[test]
    fn usage_maps_input_and_output_tokens() {
        let usage = UsageRaw {
            input_tokens: Some(10),
            output_tokens: Some(5),
            total_tokens: Some(15),
        }
        .into_usage()
        .expect("usage");
        assert_eq!(
            (
                usage.prompt_tokens,
                usage.completion_tokens,
                usage.total_tokens
            ),
            (10, 5, 15)
        );
        let summed = UsageRaw {
            input_tokens: Some(7),
            output_tokens: Some(2),
            total_tokens: None,
        }
        .into_usage()
        .expect("usage");
        assert_eq!(summed.total_tokens, 9);
        assert!(
            UsageRaw {
                input_tokens: None,
                output_tokens: Some(2),
                total_tokens: None,
            }
            .into_usage()
            .is_none()
        );
    }
}
