//! [`OpenAiCompatibleProvider`] — the real local-LLM HTTP adapter (ST-017).
//!
//! Talks to an OpenAI-compatible server (MLX-VLM / MLX-LM) at `127.0.0.1`.
//! Builds the chat-completions request envelope from a [`TurnRequest`], POSTs
//! to `/v1/chat/completions`, extracts the assistant message body, and runs it
//! through the existing [`recovery::parse_generated_turn`] (parsing is NOT
//! reimplemented). ADR-002: loopback default; non-loopback warned (NOT
//! blocked); no redirects; no telemetry.
//!
//! Retry policy: HTTP **4xx MUST NOT be retried** (returned immediately as
//! [`ProviderError::Protocol`]); connection errors / 5xx / timeout are retried
//! up to `max_retries` with bounded exponential backoff; the [`CancellationToken`]
//! is honored before every attempt AND raced against the in-flight request.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode};
use story_model::{
    ChatMessage, DirectorPlan, DirectorRequest, GeneratedTurnDraft, ProviderCapabilities,
    ProviderError, ProviderHealth, TokenUsage, TranslationRequest, TranslationResult, TurnRequest,
    WriterEvent, WriterFinish, WriterRequest,
};
use tokio::sync::mpsc::Sender;
use tokio_util::sync::CancellationToken;

use crate::config::{ProviderConfig, StructuredOutputMode};
use crate::envelope::ChatCompletionRequest;
use crate::recovery::parse_generated_turn;
use crate::sse::{SseEvent, SseParser};

/// Maximum backoff cap. The exponential backoff starts at `BASE_BACKOFF_MS`.
const MAX_BACKOFF: Duration = Duration::from_millis(1_000);
const BASE_BACKOFF_MS: u64 = 20;
/// UI probes must never inherit the multi-minute generation deadline.
const PROBE_TIMEOUT_MS: u64 = 3_000;

/// Minimum remaining turn budget for attempting the non-streaming fallback
/// after a failed stream (issue #10). Below this a fresh request has no
/// plausible chance of completing, so the error surfaces immediately instead
/// of guaranteeing another near-deadline wait.
const FALLBACK_MIN_BUDGET_MS: u64 = 250;

/// Returns `true` when the host part of `url` is a loopback address
/// (`127.0.0.0/8`, `localhost`, `::1`). Used to decide the ADR-002 non-loopback
/// warning — no external URL crate is pulled in (ADR-003: keep deps minimal).
pub fn is_loopback_base_url(url: &str) -> bool {
    if url.trim().starts_with("builtin://") {
        return true;
    }
    let after_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    // Pull the host: bracketed IPv6 (`[::1]:port`) vs. the more common
    // `host:port` / `host/path` shapes.
    let host = if after_scheme.starts_with('[') {
        // Bracketed IPv6 (`[::1]:port`); include the closing bracket.
        match after_scheme.find(']') {
            Some(end) => &after_scheme[..=end],
            None => after_scheme,
        }
    } else {
        let host_end = after_scheme.find([':', '/']).unwrap_or(after_scheme.len());
        &after_scheme[..host_end]
    };
    is_loopback_host(host)
}

fn is_loopback_host(host: &str) -> bool {
    let h = host.trim();
    h == "127.0.0.1" || h == "localhost" || h == "::1" || h == "[::1]" || h.starts_with("127.")
}

fn join_url(base: &str, path: &str) -> String {
    let trimmed_base = base.trim_end_matches('/');
    let normalized_path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    format!("{trimmed_base}{normalized_path}")
}

/// OpenAI-compatible HTTP provider for a local MLX server.
///
/// Holds a `reqwest::Client` configured with request/connect timeouts and
/// `redirect(Policy::none())` (no redirects by default — ADR-002). A non-loopback
/// `base_url` triggers a one-shot `tracing::warn!` in [`OpenAiCompatibleProvider::new`]
/// and is recorded in [`OpenAiCompatibleProvider::is_loopback`] for UI surfacing.
pub struct OpenAiCompatibleProvider {
    id: String,
    config: ProviderConfig,
    client: Client,
    loopback: bool,
    /// Resolved structured-output capability. For [`StructuredOutputMode::Auto`]
    /// this starts `true` and is disabled for the session if a parse failure
    /// triggers the no-`response_format` fallback retry.
    structured_supported: AtomicBool,
    /// Bearer token resolved once from `ProviderConfig::api_key_env`.
    api_key: Option<String>,
}

impl OpenAiCompatibleProvider {
    /// Build the provider: reqwest client (timeouts, no redirects), loopback
    /// warning if needed, hosted-`/v1` path normalization. Does NOT touch the
    /// network.
    pub fn new(mut config: ProviderConfig) -> Result<Self, ProviderError> {
        // A `base_url` ending in `/v1` (hosted OpenAI-compatible convention)
        // adapts the still-default request paths. Idempotent: the adapted
        // values no longer equal the defaults.
        config.normalize_paths();
        let loopback = is_loopback_base_url(&config.base_url);
        if !loopback {
            tracing::warn!(
                target: "story_provider::openai_compatible",
                base_url = %config.base_url,
                "non-loopback provider URL — 외부 전송 가능성"
            );
        }
        let client = Client::builder()
            .timeout(Duration::from_millis(config.request_timeout_ms))
            .connect_timeout(Duration::from_millis(config.connect_timeout_ms))
            .redirect(Policy::none())
            .build()
            .map_err(|e| ProviderError::Protocol(format!("client build: {e}")))?;
        let structured_supported = match config.structured_output {
            StructuredOutputMode::On | StructuredOutputMode::Auto => true,
            StructuredOutputMode::Off => false,
        };
        let api_key = config
            .api_key
            .clone()
            .or_else(|| {
                config
                    .api_key_env
                    .as_deref()
                    .and_then(|name| std::env::var(name).ok())
            })
            .filter(|value| !value.trim().is_empty());
        Ok(Self {
            id: config.name.clone(),
            config,
            client,
            loopback,
            structured_supported: AtomicBool::new(structured_supported),
            api_key,
        })
    }

    fn authorize(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.api_key {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    /// Full chat-completions URL.
    pub fn chat_url(&self) -> String {
        join_url(&self.config.base_url, &self.config.chat_path)
    }

    /// Health-check URL.
    pub fn health_url(&self) -> String {
        join_url(&self.config.base_url, &self.config.health_path)
    }

    /// OpenAI-compatible model-list URL.
    pub fn models_url(&self) -> String {
        join_url(&self.config.base_url, &self.config.models_path)
    }

    /// Fetch the models exposed by the configured OpenAI-compatible server.
    ///
    /// The endpoint follows OpenAI's `{ "data": [{ "id": "..." }] }`
    /// envelope. Empty identifiers are ignored and the returned identifiers
    /// are sorted and deduplicated so a TUI can render a stable chooser.
    /// This is intentionally a single GET: unlike generation, model discovery
    /// has no cancellation token or retry contract.
    pub async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        let response = tokio::time::timeout(
            Duration::from_millis(PROBE_TIMEOUT_MS),
            self.authorize(self.client.get(self.models_url())).send(),
        )
        .await
        .map_err(|_| ProviderError::Timeout {
            ms: PROBE_TIMEOUT_MS,
        })?
        .map_err(|error| map_send_error(error, PROBE_TIMEOUT_MS))?;

        if !response.status().is_success() {
            return Err(ProviderError::Protocol(format!(
                "HTTP {}",
                response.status().as_u16()
            )));
        }

        let response: ModelListResponse = response.json().await.map_err(|error| {
            ProviderError::Protocol(format!("model-list response decode failed: {error}"))
        })?;
        let mut ids: Vec<String> = response
            .data
            .into_iter()
            .filter_map(|model| {
                let id = model.id.trim();
                (!id.is_empty()).then(|| id.to_string())
            })
            .collect();
        ids.sort_unstable();
        ids.dedup();
        Ok(ids)
    }

    /// Secondary health probe against the model-list path (404 fallback).
    async fn probe_models_health(&self) -> Result<ProviderHealth, ProviderError> {
        let result = tokio::time::timeout(
            Duration::from_millis(PROBE_TIMEOUT_MS),
            self.authorize(self.client.get(self.models_url())).send(),
        )
        .await;
        match result {
            Err(_) => Ok(ProviderHealth::Degraded),
            Ok(Err(e)) => {
                if e.is_timeout() {
                    Ok(ProviderHealth::Degraded)
                } else {
                    Ok(ProviderHealth::Unavailable)
                }
            }
            Ok(Ok(resp)) => {
                let s = resp.status();
                if s.is_success() {
                    Ok(ProviderHealth::Ready)
                } else if s.is_server_error() {
                    Ok(ProviderHealth::Degraded)
                } else {
                    Ok(ProviderHealth::Unavailable)
                }
            }
        }
    }

    /// One-shot raw completion for non-game workloads (import normalization).
    ///
    /// Returns the assistant message content verbatim — no game-contract
    /// parsing. Sampling uses the operator profile with a fixed moderate
    /// temperature; `json_schema` follows the same capability and HTTP-400
    /// fallback rules as `generate_turn` (a schema-rejecting server loses
    /// `response_format` for the session). Transient send and 5xx failures
    /// retry once.
    pub async fn generate_completion(
        &self,
        system: &str,
        user: &str,
        max_tokens: u32,
        json_schema: Option<story_model::serde_json::Value>,
    ) -> Result<String, ProviderError> {
        let cancel = CancellationToken::new();
        let mut suppress_rf = false;
        for attempt in 0..2 {
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let request = story_model::TurnRequest {
                generation_id: story_model::uuid::Uuid::new_v4(),
                messages: vec![
                    story_model::ChatMessage {
                        role: "system".to_string(),
                        content: system.to_string(),
                    },
                    story_model::ChatMessage {
                        role: "user".to_string(),
                        content: user.to_string(),
                    },
                ],
                model: String::new(),
                temperature: 0.4,
                top_p: self.config.top_p,
                top_k: self.config.top_k,
                max_tokens,
                json_schema: json_schema.clone(),
                frequency_penalty: None,
                presence_penalty: None,
            };
            let send_rf =
                !suppress_rf && self.structured_enabled() && request.json_schema.is_some();
            let mut body = ChatCompletionRequest::from_turn(&request, &self.config.model, send_rf);
            body.max_tokens_field = self.config.max_tokens_field;
            let send = self
                .authorize(self.client.post(self.chat_url()))
                .json(&body)
                .send();
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                r = send => r,
            };
            let resp = match result {
                Ok(resp) => resp,
                Err(_e) if attempt == 0 => continue,
                Err(e) => return Err(map_send_error(e, self.config.request_timeout_ms)),
            };
            let status = resp.status();
            if status == StatusCode::BAD_REQUEST && send_rf {
                // Mirror generate_turn's policy: the schema was rejected, so
                // the session loses structured output.
                self.disable_structured();
                suppress_rf = true;
                continue;
            }
            if status.is_server_error() && attempt == 0 {
                continue;
            }
            let envelope_body = resp
                .text()
                .await
                .map_err(|e| ProviderError::Protocol(format!("response body read failed: {e}")))?;
            let parsed: crate::envelope::ChatCompletionResponse =
                story_model::serde_json::from_str(&envelope_body)
                    .map_err(|e| ProviderError::Protocol(format!("response decode failed: {e}")))?;
            return Ok(parsed.content());
        }
        Err(ProviderError::Protocol(
            "retry budget exhausted".to_string(),
        ))
    }

    /// `true` iff the configured `base_url` host is loopback (ADR-002). Surfaced
    /// for the status bar / coordinator; a non-loopback provider still
    /// functions (the warning is non-blocking).
    pub fn is_loopback(&self) -> bool {
        self.loopback
    }

    /// Model id pinned into requests created by this provider instance.
    pub fn model_name(&self) -> &str {
        &self.config.model
    }

    fn structured_enabled(&self) -> bool {
        self.structured_supported.load(Ordering::Relaxed)
    }

    /// Disable structured output for the rest of this provider's lifetime
    /// (Auto-fallback after a parse failure).
    fn disable_structured(&self) {
        self.structured_supported.store(false, Ordering::Relaxed);
    }

    /// Bounded exponential backoff between retry attempts.
    fn backoff(attempt: u32) -> Duration {
        let exp = attempt.min(5);
        let ms = BASE_BACKOFF_MS.saturating_mul(1u64 << exp);
        Duration::from_millis(ms).min(MAX_BACKOFF)
    }

    /// Sleep for the attempt's backoff, racing against cancellation.
    async fn sleep_or_cancel(
        attempt: u32,
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            _ = tokio::time::sleep(Self::backoff(attempt)) => Ok(()),
        }
    }

    /// Assemble the chat-completions body for a turn request. The engine
    /// owns prompt construction, while the runtime provider owns sampling —
    /// MVP placeholder values embedded in a [`TurnRequest`] never override
    /// the operator's TOML profile. Engine-owned repair requests may carry a
    /// smaller output cap (respected, with the profile as the upper bound)
    /// and a deterministic `temperature_override`. Shared by the
    /// non-streaming retry loop and the streaming path so both sample with
    /// identical parameters.
    fn assemble_turn_body(
        &self,
        request: &TurnRequest,
        suppress_rf: bool,
        temperature_override: Option<f32>,
    ) -> ChatCompletionRequest {
        let mut configured_request = request.clone();
        configured_request.temperature = temperature_override.unwrap_or(self.config.temperature);
        configured_request.top_p = self.config.top_p;
        configured_request.top_k = self.config.top_k;
        configured_request.max_tokens = self.capped_max_tokens(request.max_tokens);
        let bounded_request = bound_context(&configured_request, self.config.context_budget_tokens);
        let send_rf = !suppress_rf && self.structured_enabled() && request.json_schema.is_some();
        let model_name = if request.model.is_empty() || request.model == "mock" {
            &self.config.model
        } else {
            &request.model
        };
        let mut body = ChatCompletionRequest::from_turn(&bounded_request, model_name, send_rf);
        self.apply_sampler_profile(
            &mut body,
            temperature_override,
            request.frequency_penalty,
            request.presence_penalty,
        );
        body
    }

    /// Model id used for translation passes: the dedicated
    /// `translation_model` when configured (an empty/whitespace value is
    /// treated as unset), else the primary `model`.
    fn translation_model_name(&self) -> &str {
        self.config
            .translation_model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .unwrap_or(&self.config.model)
    }

    /// Cap a request's output token budget against the provider profile (`0`
    /// means "use the profile default").
    fn capped_max_tokens(&self, request_max_tokens: u32) -> u32 {
        if request_max_tokens == 0 {
            self.config.max_tokens
        } else {
            request_max_tokens.min(self.config.max_tokens)
        }
    }

    /// Apply the operator's sampler profile (wire `max_tokens` field,
    /// `temperature`, `top_p`, `top_k`, penalties, and optional local-model
    /// anti-repetition samplers) to an assembled body. Shared by the turn and
    /// translation assemblers so both paths put the exact same sampler block on
    /// the wire.
    fn apply_sampler_profile(
        &self,
        body: &mut ChatCompletionRequest,
        temperature_override: Option<f32>,
        frequency_penalty_override: Option<f32>,
        presence_penalty_override: Option<f32>,
    ) {
        body.max_tokens_field = self.config.max_tokens_field;
        body.temperature = temperature_override.unwrap_or(self.config.temperature);
        body.top_p = self.config.top_p;
        body.top_k = self.config.top_k;
        body.frequency_penalty =
            frequency_penalty_override.unwrap_or(self.config.frequency_penalty);
        body.presence_penalty = presence_penalty_override.unwrap_or(self.config.presence_penalty);
        if self.config.local_extra_samplers {
            body.repetition_penalty = self.config.repetition_penalty;
            body.dry_multiplier = self.config.dry_multiplier;
            body.dry_base = self.config.dry_base;
            body.dry_allowed_length = self.config.dry_allowed_length;
            body.dry_penalty_range = self.config.dry_penalty_range;
        }
    }

    /// Assemble the chat-completions body for a translation request
    /// (EN-first narration pipeline). Mirrors [`Self::assemble_turn_body`]'s
    /// policy — the operator's TOML sampler profile wins, engine-authored
    /// messages pass through verbatim (bounded by the context budget), and
    /// the request's output cap is respected with the profile as the upper
    /// bound — but there is no JSON contract: `response_format` is never
    /// attached because the model returns raw translated prose.
    fn assemble_translate_body(&self, request: &TranslationRequest) -> ChatCompletionRequest {
        let max_tokens = self.capped_max_tokens(request.max_tokens);
        let bounded = TranslationRequest {
            messages: bound_messages(
                &request.messages,
                max_tokens,
                self.config.context_budget_tokens,
            ),
            max_tokens,
        };
        let model_name = self.translation_model_name();
        let mut body = ChatCompletionRequest::from_translation(&bounded, model_name);
        self.apply_sampler_profile(&mut body, None, None, None);
        body
    }

    /// One full pass through the transient-retry loop. Returns the parsed draft
    /// plus the server-reported `finish_reason` (when the envelope carried one)
    /// on success, or an error. `suppress_rf` is set on the Auto-fallback pass
    /// so `response_format` is omitted even though the capability flag is
    /// already disabled for the session. The `finish_reason` lets the caller
    /// detect an output-cap cut (`"length"`) behind an otherwise valid turn.
    async fn do_generate(
        &self,
        request: &TurnRequest,
        suppress_rf: bool,
        cancel: &CancellationToken,
        temperature_override: Option<f32>,
    ) -> Result<(GeneratedTurnDraft, Option<String>), ProviderError> {
        let body = self.assemble_turn_body(request, suppress_rf, temperature_override);
        let (content, usage, finish_reason) = self
            .post_chat_with_retries(
                &body,
                "chat-completion",
                request.generation_id,
                &self.config.model,
                cancel,
            )
            .await?;
        log_token_usage(
            "turn",
            request.generation_id,
            &self.config.model,
            usage.clone(),
        );
        let parsed_content = if is_choice_only_request(request) {
            crate::recovery::parse_generated_choices(&content, request.generation_id)
        } else {
            parse_generated_turn(&content, request.generation_id)
        };
        match parsed_content {
            Ok(outcome) => {
                let mut draft = outcome.draft;
                // Prefer the model's reported usage; fall back to the
                // envelope's token counts when the body omitted them.
                if draft.usage.is_none() {
                    draft.usage = usage;
                }
                Ok((draft, finish_reason))
            }
            Err(e) => {
                tracing::warn!(
                    target: "story_provider::openai_compatible",
                    generation_id = %request.generation_id,
                    model = &self.config.model,
                    finish_reason = finish_reason.as_deref().unwrap_or("missing"),
                    assistant_content_chars = content.chars().count(),
                    error = %e,
                    "assistant content rejected by game response contract"
                );
                Err(e)
            }
        }
    }

    /// One full pass through the transient-retry loop for a translation
    /// request (EN-first narration pipeline): the shared transport ladder of
    /// [`Self::do_generate`] minus the turn-envelope parsing — the assistant
    /// content is returned as sanitized translated prose (see
    /// [`sanitized_translation`]); streamed chunks stay raw.
    async fn do_translate(
        &self,
        request: &TranslationRequest,
        cancel: &CancellationToken,
    ) -> Result<TranslationResult, ProviderError> {
        let body = self.assemble_translate_body(request);
        let model_name = self.translation_model_name();
        let call_id = story_model::uuid::Uuid::new_v4();
        let (content, usage, _) = self
            .post_chat_with_retries(&body, "translation", call_id, model_name, cancel)
            .await?;
        log_token_usage("translation", call_id, model_name, usage.clone());
        let text = sanitized_translation(&content);
        if text.trim().is_empty() {
            return Err(ProviderError::Protocol(
                "empty translation response".to_string(),
            ));
        }
        Ok(TranslationResult { text, usage })
    }

    /// The transient-retry transport ladder shared by [`Self::do_generate`]
    /// and [`Self::do_translate`] (ADR-002): 4xx is never retried, timeouts
    /// are never retried (a slow local model will not be faster on a fresh
    /// attempt), and 5xx / connect / body-read / envelope-decode failures
    /// retry up to `max_retries` with bounded exponential backoff. `cancel`
    /// is honored before every attempt AND raced against the in-flight
    /// request. Returns the decoded envelope's assistant content, usage, and
    /// server-reported `finish_reason`; the caller owns domain parsing.
    async fn post_chat_with_retries(
        &self,
        body: &ChatCompletionRequest,
        log_label: &'static str,
        log_id: story_model::uuid::Uuid,
        log_model: &str,
        cancel: &CancellationToken,
    ) -> Result<(String, Option<TokenUsage>, Option<String>), ProviderError> {
        let max_attempts = self.config.max_retries.saturating_add(1);

        for attempt in 0..max_attempts {
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let send = self
                .authorize(self.client.post(self.chat_url()))
                .json(body)
                .send();
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                r = send => r,
            };

            let resp = match result {
                Ok(r) => r,
                Err(e) => {
                    // Retry transient connect/5xx/pool errors, but NOT timeouts:
                    // a slow local model will not be faster on a fresh attempt,
                    // so retrying just doubles the wait for the same outcome.
                    if attempt + 1 < max_attempts && !e.is_timeout() {
                        Self::sleep_or_cancel(attempt, cancel).await?;
                        continue;
                    }
                    return Err(map_send_error(e, self.config.request_timeout_ms));
                }
            };

            let status = resp.status();
            if status.is_client_error() {
                // 4xx MUST NOT be retried (ADR-002).
                return Err(ProviderError::Protocol(format!("HTTP {}", status.as_u16())));
            }
            if !status.is_success() {
                // 5xx / other -> retry.
                if attempt + 1 < max_attempts {
                    Self::sleep_or_cancel(attempt, cancel).await?;
                    continue;
                }
                return Err(ProviderError::Protocol(format!("HTTP {}", status.as_u16())));
            }

            // A 2xx status does not guarantee that a local server completed
            // its body. Read it explicitly so a truncated/malformed envelope
            // is diagnosed without logging raw model output, then treat it as
            // a transient server response and use the configured retry budget.
            let envelope_body = match resp.text().await {
                Ok(body) => body,
                Err(e) => {
                    // A large/slow local model can blow the request deadline
                    // while the body is still streaming. reqwest marks that as
                    // a timeout: surface it as `Timeout` (player sees "시간
                    // 초과" and knows to raise `request_timeout_ms` or lower
                    // `max_tokens`) rather than a generic protocol error.
                    let timed_out = e.is_timeout();
                    tracing::warn!(
                        target: "story_provider::openai_compatible",
                        id = %log_id,
                        model = %log_model,
                        http_status = %status,
                        timed_out,
                        error = %e,
                        "{log_label} response body read failed"
                    );
                    // Do not retry a timeout: the model is simply slow, and a
                    // fresh attempt will time out again after another full wait.
                    if attempt + 1 < max_attempts && !timed_out {
                        Self::sleep_or_cancel(attempt, cancel).await?;
                        continue;
                    }
                    return Err(if timed_out {
                        ProviderError::Timeout {
                            ms: self.config.request_timeout_ms,
                        }
                    } else {
                        ProviderError::Protocol(format!("response body read failed: {e}"))
                    });
                }
            };
            let parsed: crate::envelope::ChatCompletionResponse =
                match story_model::serde_json::from_str(&envelope_body) {
                    Ok(p) => p,
                    Err(e) => {
                        tracing::warn!(
                            target: "story_provider::openai_compatible",
                            id = %log_id,
                            model = %log_model,
                            http_status = %status,
                            response_chars = envelope_body.chars().count(),
                            error = %e,
                            "{log_label} envelope decode failed; retrying if budget remains"
                        );
                        if attempt + 1 < max_attempts {
                            Self::sleep_or_cancel(attempt, cancel).await?;
                            continue;
                        }
                        return Err(ProviderError::Protocol(format!(
                            "response decode failed: {e}"
                        )));
                    }
                };
            let content = parsed.content();
            let usage = parsed.usage();
            let finish_reason = parsed.finish_reason().map(str::to_string);
            return Ok((content, usage, finish_reason));
        }
        // Defensive: all attempts hit the transient-retry path without returning.
        Err(ProviderError::Protocol(
            "retry budget exhausted".to_string(),
        ))
    }
}

/// Final-text sanitizer for translation passes, mirroring what the native
/// narration path applies inside the contract parser: drop a leading hybrid
/// reasoning block, then strip foreign-script contamination that merged local
/// models occasionally bleed into Korean prose. A translation that sanitizes
/// to nothing is indistinguishable from no answer — the callers surface a
/// protocol error so the engine degrades gracefully.
fn sanitized_translation(content: &str) -> String {
    crate::recovery::scrub_foreign_scripts(&crate::recovery::strip_reasoning(content))
}

fn is_choice_only_request(request: &TurnRequest) -> bool {
    request
        .json_schema
        .as_ref()
        .and_then(|schema| schema.get("properties"))
        .and_then(story_model::serde_json::Value::as_object)
        .is_some_and(|properties| properties.len() == 1 && properties.contains_key("choices"))
}

/// Only envelope-level failures indicate that the server ignored constrained
/// decoding. Contract-level failures should retain `response_format` for the
/// bounded repair retry.
fn is_json_envelope_failure(detail: &str) -> bool {
    detail.starts_with("json_extract:") || detail.starts_with("json_syntax:")
}

fn narration_char_count(draft: &GeneratedTurnDraft) -> usize {
    draft.narration.chars().count()
}

/// Whether the turn's narration is expected in English (EN-first pipeline).
/// Inferred from the engine-authored working-language clause carried in the
/// request's system message — the same marker the engine's own repair
/// prompts key on — so the length-repair instruction names the language the
/// model was actually asked to write in.
fn requests_english_narration(request: &TurnRequest) -> bool {
    request.messages.iter().any(|message| {
        message.role == "system" && message.content.contains("natural English prose")
    })
}

fn length_repair_request(
    request: &TurnRequest,
    first: &GeneratedTurnDraft,
    min_chars: usize,
) -> TurnRequest {
    let mut retry = request.clone();
    // Anchor the rewrite on the model's own first answer so the expansion
    // deepens the SAME scene — same events, choices, and state_patch — instead
    // of regenerating a fresh, possibly earlier or divergent, scene. Without
    // this assistant turn, a weaker model sees only two consecutive user
    // messages and tends to drift or repeat a prior beat.
    let anchor = story_model::serde_json::json!({
        "narration": first.narration,
        "choices": first.choices,
        "state_patch": first.proposed_patch,
        "summary": first.summary,
    });
    retry.messages.push(story_model::ChatMessage {
        role: "assistant".to_string(),
        content: story_model::serde_json::to_string(&anchor)
            .unwrap_or_else(|_| first.narration.clone()),
    });
    // The expansion asks for the narration language the original request
    // contracted: Korean by default (byte-identical instruction), English for
    // EN-first sessions (the Korean translation pass runs later, on the
    // expanded prose).
    let narration_language = if requests_english_narration(request) {
        "영어"
    } else {
        "한국어"
    };
    retry.messages.push(story_model::ChatMessage {
        role: "user".to_string(),
        content: format!(
            "위 응답은 JSON 계약을 지켰지만 장면 본문(narration)이 짧습니다. 같은 사건과 같은 choices·state_patch를 유지하면서 narration만 최소 {min_chars}자의 풍부한 {narration_language} 본문으로 다시 씁니다. 감각 묘사·대화·행동·감정 변화를 여러 문단으로 포함하고, 동일한 구조의 JSON 객체 하나만 반환하세요."
        ),
    });
    retry
}

#[derive(serde::Deserialize)]
struct ModelListResponse {
    data: Vec<ModelListItem>,
}

#[derive(serde::Deserialize)]
struct ModelListItem {
    id: String,
}

/// Keep the input side of a request within the configured hard context budget.
/// The output reservation is `request.max_tokens`; the remaining budget is
/// applied conservatively as a character count, which is intentionally safer
/// for Korean text than assuming one token per whitespace-delimited word.
fn bound_context(request: &TurnRequest, context_budget_tokens: u32) -> TurnRequest {
    let mut bounded = request.clone();
    bounded.messages = bound_messages(&request.messages, request.max_tokens, context_budget_tokens);
    bounded
}

/// Apply one strict aggregate character budget across every request message.
/// The first system message and the last instruction receive higher weights;
/// repair anchors in the middle are retained proportionally when space
/// permits. The result always satisfies `sum(chars) <= input_budget`.
fn bound_messages(
    messages: &[ChatMessage],
    max_tokens: u32,
    context_budget_tokens: u32,
) -> Vec<ChatMessage> {
    let output_reserve = max_tokens.min(context_budget_tokens.saturating_sub(1));
    let input_budget = context_budget_tokens.saturating_sub(output_reserve).max(1) as usize;
    let used = messages
        .iter()
        .map(|message| message.content.chars().count())
        .sum::<usize>();
    if used <= input_budget {
        return messages.to_vec();
    }
    if messages.is_empty() {
        return Vec::new();
    }

    let lengths = messages
        .iter()
        .map(|message| message.content.chars().count())
        .collect::<Vec<_>>();
    let last = messages.len() - 1;
    let weights = (0..messages.len())
        .map(|index| if index == 0 || index == last { 3 } else { 1 })
        .collect::<Vec<usize>>();
    let mut caps = vec![0usize; messages.len()];
    let mut active = vec![true; messages.len()];
    let mut remaining = input_budget;

    loop {
        let total_weight = active
            .iter()
            .zip(&weights)
            .filter_map(|(active, weight)| active.then_some(*weight))
            .sum::<usize>();
        if total_weight == 0 || remaining == 0 {
            break;
        }
        let settled = (0..messages.len()).find(|&index| {
            active[index]
                && lengths[index] <= remaining.saturating_mul(weights[index]) / total_weight
        });
        if let Some(index) = settled {
            caps[index] = lengths[index];
            active[index] = false;
            remaining = remaining.saturating_sub(lengths[index]);
            continue;
        }

        for index in 0..messages.len() {
            if active[index] {
                caps[index] = remaining.saturating_mul(weights[index]) / total_weight;
            }
        }
        let assigned = caps
            .iter()
            .enumerate()
            .filter_map(|(index, cap)| active[index].then_some(*cap))
            .sum::<usize>();
        let mut leftover = remaining.saturating_sub(assigned);
        let mut priority = vec![last];
        if last != 0 {
            priority.push(0);
        }
        priority.extend(1..last);
        while leftover > 0 {
            let mut progressed = false;
            for &index in &priority {
                if active[index] && caps[index] < lengths[index] && leftover > 0 {
                    caps[index] += 1;
                    leftover -= 1;
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        break;
    }

    messages
        .iter()
        .zip(caps)
        .map(|(message, cap)| ChatMessage {
            role: message.role.clone(),
            content: truncate_context(&message.content, cap),
        })
        .collect()
}

fn truncate_context(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    const MARKER: &str = "\n...[중략: context budget]...\n";
    if max_chars <= MARKER.chars().count() + 2 {
        return input.chars().take(max_chars).collect();
    }
    let available = max_chars - MARKER.chars().count();
    let head = available / 2;
    let tail = available - head;
    let prefix: String = input.chars().take(head).collect();
    let suffix: String = input
        .chars()
        .rev()
        .take(tail)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    format!("{prefix}{MARKER}{suffix}")
}

fn map_send_error(e: reqwest::Error, request_timeout_ms: u64) -> ProviderError {
    if e.is_timeout() {
        ProviderError::Timeout {
            ms: request_timeout_ms,
        }
    } else if e.is_connect() {
        ProviderError::Unavailable(format!("connect: {e}"))
    } else {
        ProviderError::Protocol(format!("send: {e}"))
    }
}

/// Record a generation's token usage so an operator can analyze where time goes
/// (e.g. `completion_tokens` far exceeding the visible prose implies hidden
/// `<think>` reasoning or JSON metadata overhead). Logged on the success path
/// of each stage; `stage` is "turn" | "director" | "writer".
fn log_token_usage(
    stage: &str,
    generation_id: story_model::uuid::Uuid,
    model: &str,
    usage: Option<TokenUsage>,
) {
    match usage {
        Some(u) => tracing::info!(
            target: "story_provider::openai_compatible",
            %generation_id,
            model,
            stage,
            prompt_tokens = u.prompt_tokens,
            completion_tokens = u.completion_tokens,
            total_tokens = u.total_tokens,
            "token usage"
        ),
        None => tracing::info!(
            target: "story_provider::openai_compatible",
            %generation_id,
            model,
            stage,
            "token usage unavailable (server did not report usage)"
        ),
    }
}

#[async_trait]
impl crate::provider::LlmProvider for OpenAiCompatibleProvider {
    fn id(&self) -> &str {
        &self.id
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

    async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        OpenAiCompatibleProvider::list_models(self).await
    }

    async fn health(&self) -> Result<ProviderHealth, ProviderError> {
        let result = tokio::time::timeout(
            Duration::from_millis(PROBE_TIMEOUT_MS),
            self.authorize(self.client.get(self.health_url())).send(),
        )
        .await;
        match result {
            Err(_) => Ok(ProviderHealth::Degraded),
            Ok(Err(e)) => {
                if e.is_timeout() {
                    Ok(ProviderHealth::Degraded)
                } else {
                    Ok(ProviderHealth::Unavailable)
                }
            }
            Ok(Ok(resp)) => {
                let s = resp.status();
                if s == StatusCode::OK {
                    Ok(ProviderHealth::Ready)
                } else if s.is_server_error() {
                    Ok(ProviderHealth::Degraded)
                } else if s == StatusCode::NOT_FOUND {
                    // Hosted OpenAI-compatible APIs have no `/health`. The
                    // authenticated model listing is an equivalent liveness +
                    // credential check; a 404 health path no longer means an
                    // unusable provider.
                    self.probe_models_health().await
                } else {
                    Ok(ProviderHealth::Unavailable)
                }
            }
        }
    }

    async fn generate_turn(
        &self,
        request: TurnRequest,
        cancel: CancellationToken,
    ) -> Result<GeneratedTurnDraft, ProviderError> {
        match self.do_generate(&request, false, &cancel, None).await {
            // A valid scene still gets ONE best-effort length repair when
            // either trigger fires: the configured short-narration floor, or
            // the server reporting `finish_reason: "length"` — the output
            // token cap cut the prose (or even the JSON) mid-generation while
            // the contract parse still succeeded. One repair per call, ever:
            // the expansion below calls `do_generate` directly, so a repaired
            // answer that is itself truncated never recurses back into this
            // match.
            Ok((draft, finish_reason))
                if (self.config.min_narration_chars > 0
                    && narration_char_count(&draft) < self.config.min_narration_chars)
                    || finish_reason.as_deref() == Some("length") =>
            {
                let first_len = narration_char_count(&draft);
                tracing::info!(
                    target: "story_provider::openai_compatible",
                    generation_id = %request.generation_id,
                    model = %self.config.model,
                    first_narration_chars = first_len,
                    min_narration_chars = self.config.min_narration_chars,
                    finish_reason = finish_reason.as_deref().unwrap_or("missing"),
                    "truncated or short valid scene; requesting one best-effort expansion"
                );
                let retry =
                    length_repair_request(&request, &draft, self.config.min_narration_chars);
                match self
                    .do_generate(&retry, false, &cancel, Some(self.config.temperature))
                    .await
                {
                    Ok((expanded, _)) if narration_char_count(&expanded) >= first_len => {
                        Ok(expanded)
                    }
                    Ok((_, _)) => Ok(draft),
                    Err(error) => {
                        tracing::warn!(
                            target: "story_provider::openai_compatible",
                            generation_id = %request.generation_id,
                            error = %error,
                            "length expansion failed; keeping the first valid scene"
                        );
                        Ok(draft)
                    }
                }
            }
            Ok((draft, _finish_reason)) => Ok(draft),
            // A schema-rejecting server (e.g. OpenAI strict mode refusing the
            // game contract's dynamic-map schemas) answers the constrained
            // request with HTTP 400. Under `auto`, treat the first 400 as a
            // capability loss: retry once without response_format, then stay
            // schema-free for the session. A 400 for an unrelated reason
            // simply fails again without response_format and surfaces.
            Err(ProviderError::Protocol(detail))
                if self.config.structured_output == StructuredOutputMode::Auto
                    && request.json_schema.is_some()
                    && self.structured_enabled()
                    && detail == "HTTP 400" =>
            {
                tracing::warn!(
                    target: "story_provider::openai_compatible",
                    "structured-output schema rejected (HTTP 400); retrying without response_format"
                );
                self.disable_structured();
                self.do_generate(&request, true, &cancel, None)
                    .await
                    .map(|(draft, _finish_reason)| draft)
            }
            // Auto-fallback is only for a server that ignored or could not
            // produce the JSON envelope at all. A `schema:`/`validation:`
            // failure means structured output did run, but the model produced
            // a value that violates the game contract; dropping the schema for
            // that retry makes the next answer less reliable.
            Err(ProviderError::InvalidGeneration(detail))
                if self.config.structured_output == StructuredOutputMode::Auto
                    && request.json_schema.is_some()
                    && self.structured_enabled()
                    && is_json_envelope_failure(&detail) =>
            {
                tracing::warn!(
                    target: "story_provider::openai_compatible",
                    "structured-output parse failure; retrying without response_format"
                );
                self.disable_structured();
                self.do_generate(&request, true, &cancel, Some(0.2))
                    .await
                    .map(|(draft, _finish_reason)| draft)
            }
            // Keep constrained decoding for a contract-level retry. The
            // bounded retry runs at the deterministic lower temperature and
            // cannot recurse through this outer `generate_turn` match.
            Err(ProviderError::InvalidGeneration(detail))
                if self.config.structured_output == StructuredOutputMode::Auto
                    && request.json_schema.is_some()
                    && self.structured_enabled() =>
            {
                tracing::warn!(
                    target: "story_provider::openai_compatible",
                    error = %detail,
                    "structured-output contract failure; retrying with response_format"
                );
                self.do_generate(&request, false, &cancel, Some(0.2))
                    .await
                    .map(|(draft, _finish_reason)| draft)
            }
            Err(ProviderError::InvalidGeneration(_))
                if self.config.structured_output == StructuredOutputMode::On =>
            {
                // Free-form JSON is still stochastic on local Qwen/MLX
                // servers. Retry once at a deterministic temperature before
                // surfacing a player-facing format error.
                self.do_generate(&request, true, &cancel, Some(0.2))
                    .await
                    .map(|(draft, _finish_reason)| draft)
            }
            // NOTE: duplicate choice labels are deduplicated inside
            // [`parse_generated_turn`] (via `sanitize_choices`) rather than
            // rejected, so a collision never rolls the turn back. There is
            // therefore no dedicated duplicate-label retry arm here.
            Err(other) => Err(other),
        }
    }

    /// Director planner (W10, ST-033): non-streaming POST + strict parse into
    /// [`DirectorPlan`]. 4xx is NOT retried; 5xx / connect / timeout retry up
    /// to `max_retries` with bounded exponential backoff; `cancel` is honored
    /// before every attempt AND raced against the in-flight request — same
    /// contract as [`Self::generate_turn`].
    async fn direct(
        &self,
        mut request: DirectorRequest,
        cancel: CancellationToken,
    ) -> Result<DirectorPlan, ProviderError> {
        // Apply the operator's output budget. The Director plan JSON (Korean,
        // many nested fields) needs far more than the request's low default;
        // without this the plan is truncated mid-object and the parse fails
        // with `EOF`, surfacing as "모델 응답 형식을 이해하지 못했습니다".
        request.max_tokens = self.config.max_tokens;
        request.messages = bound_messages(
            &request.messages,
            request.max_tokens,
            self.config.context_budget_tokens,
        );
        let model_name = if request.model.is_empty() || request.model == "mock" {
            &self.config.model
        } else {
            &request.model
        };
        // The Director plan is the hardest contract for a local model, so it
        // needs guided decoding most. Decouple it from the shared
        // `structured_enabled()` flag: a prior `generate_turn` Auto-fallback can
        // disable that flag for the session, which would silently strip
        // `response_format` from every later Director call and make the model
        // free-ramble into the token cap (the 8192-token "no JSON" failures).
        // The server provably honors json_schema, and any 4xx / parse failure is
        // caught by the host's single-pass fallback — so always attaching the
        // schema is both safe and the fix that lets weaker Director models plan.
        let send_rf = request.json_schema.is_some();
        let mut body = ChatCompletionRequest::from_director(&request, model_name, send_rf);
        body.max_tokens_field = self.config.max_tokens_field;
        let max_attempts = self.config.max_retries.saturating_add(1);

        for attempt in 0..max_attempts {
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let send = self
                .authorize(self.client.post(self.chat_url()))
                .json(&body)
                .send();
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                r = send => r,
            };

            let resp = match result {
                Ok(r) => r,
                Err(e) => {
                    // Retry transient errors but not timeouts (slow model → no
                    // point re-waiting). See [`Self::do_generate`] for rationale.
                    if attempt + 1 < max_attempts && !e.is_timeout() {
                        Self::sleep_or_cancel(attempt, &cancel).await?;
                        continue;
                    }
                    return Err(map_send_error(e, self.config.request_timeout_ms));
                }
            };

            let status = resp.status();
            if status.is_client_error() {
                // 4xx MUST NOT be retried (ADR-002).
                return Err(ProviderError::Protocol(format!("HTTP {}", status.as_u16())));
            }
            if !status.is_success() {
                if attempt + 1 < max_attempts {
                    Self::sleep_or_cancel(attempt, &cancel).await?;
                    continue;
                }
                return Err(ProviderError::Protocol(format!("HTTP {}", status.as_u16())));
            }

            let parsed: crate::envelope::ChatCompletionResponse = match resp.json().await {
                Ok(p) => p,
                Err(e) => {
                    return Err(ProviderError::Protocol(format!(
                        "response decode failed: {e}"
                    )));
                }
            };
            let content = parsed.content();
            log_token_usage(
                "director",
                request.generation_id,
                model_name,
                parsed.usage(),
            );
            match crate::recovery::parse_director_plan(&content) {
                Ok(plan) => return Ok(plan),
                Err(err) => {
                    // Diagnostic: capture only structural metadata about WHY
                    // the Director output is not a plan. Model response text
                    // can contain player input or story prose and must never
                    // cross the no-leak log boundary.
                    // - send_rf: was response_format (guided JSON) actually sent?
                    // - finish_reason "length" => hit the token cap mid-generation;
                    //   "stop" => the model finished on its own without JSON.
                    // - has_think / has_brace => is it a <think> block, pure
                    //   prose, or malformed JSON?
                    let lower = content.to_ascii_lowercase();
                    tracing::warn!(
                        target: "story_provider::openai_compatible",
                        generation_id = %request.generation_id,
                        error = %err,
                        attempt,
                        send_rf,
                        finish_reason = ?parsed.finish_reason(),
                        content_chars = content.chars().count(),
                        has_think = lower.contains("<think"),
                        has_brace = content.contains('{'),
                        "director plan parse failed"
                    );
                    if attempt + 1 < max_attempts {
                        // Same diversification policy as the game-contract
                        // retries in `generate_turn`: a retry after a parse
                        // failure drops to the deterministic lower temperature
                        // instead of resending the identical body. The first
                        // attempt keeps the profile's own temperature.
                        body.temperature = 0.2;
                        Self::sleep_or_cancel(attempt, &cancel).await?;
                        continue;
                    }
                    return Err(err);
                }
            }
        }
        Err(ProviderError::Protocol(
            "retry budget exhausted".to_string(),
        ))
    }

    /// Streaming Writer (W10, ST-034): POST with `stream:true`, parse the SSE
    /// byte stream via [`SseParser`], forward each delta as a
    /// [`WriterEvent::Chunk`] to `sink`, coalesce the full text, and return a
    /// [`WriterFinish`] on `[DONE]`. On cancel / disconnect / late chunk the
    /// method stops and discards any pending text (returns `Cancelled` /
    /// `Protocol`). `cancel` is honored via `tokio::select!`.
    async fn write_stream(
        &self,
        mut request: WriterRequest,
        sink: Sender<WriterEvent>,
        cancel: CancellationToken,
    ) -> Result<WriterFinish, ProviderError> {
        // Apply the operator's output budget so rich Korean narration is not
        // truncated by the request's low default.
        request.max_tokens = self.config.max_tokens;
        request.messages = bound_messages(
            &request.messages,
            request.max_tokens,
            self.config.context_budget_tokens,
        );
        let model_name = if request.model.is_empty() || request.model == "mock" {
            &self.config.model
        } else {
            &request.model
        };
        let mut body = ChatCompletionRequest::from_writer(&request, model_name);
        body.max_tokens_field = self.config.max_tokens_field;
        // Ask spec-conformant servers to attach a final usage frame so token
        // accounting does not silently disappear on this streamed path either
        // (issue #9; the turn path already did).
        body.stream_options = Some(crate::envelope::StreamOptions {
            include_usage: true,
        });
        let generation_id = request.generation_id;

        let summary = self
            .run_sse_stream(&body, &cancel, |text| {
                // Forward to the sink; ignore a full channel (the host may
                // have dropped the receiver).
                let _ = sink.try_send(WriterEvent::Chunk {
                    text: text.to_string(),
                });
            })
            .await?;

        if !summary.saw_done {
            // Stream ended without `[DONE]` — treat as a protocol error so the
            // host surfaces a recoverable error rather than partial text.
            return Err(ProviderError::Protocol(
                "stream ended without [DONE]".to_string(),
            ));
        }

        // Best-effort final notification; a dropped receiver is not an error.
        let _ = sink.try_send(WriterEvent::Done {
            usage: summary.usage.clone(),
            finish_reason: summary.finish_reason.clone(),
        });

        log_token_usage("writer", generation_id, model_name, summary.usage.clone());
        Ok(WriterFinish {
            generation_id,
            full_text: summary.full_text,
            usage: summary.usage,
            finish_reason: summary.finish_reason,
        })
    }

    /// Streaming MVP turn path (issue #2): SSE deltas are surfaced as decoded
    /// `narration` chunks while the full JSON object accumulates; the final
    /// draft always comes from the existing strict parser on the complete
    /// text.
    ///
    /// Retry policy: single streaming attempt. Failures fall back to the
    /// non-streaming [`Self::generate_turn`] — which reuses the full retry
    /// ladder (HTTP 400 auto-fallback, envelope repair) — whenever the
    /// fallback cannot duplicate visible text: before the first chunk
    /// (obviously), after a contract violation, and after a transient
    /// transport break (the streamed text is display-only and is replaced by
    /// the committed view). Timeout surfaces instead of falling back (a
    /// non-streaming re-ask would just re-wait the deadline), and
    /// cancellation is player intent. An `HTTP 400` rejecting `stream:true` +
    /// `response_format` together is retried exactly once as a stream WITHOUT
    /// `response_format` (issue #11 — a stream-only rejection must not demote
    /// the session's structured output; other 4xx codes skip this retry);
    /// any remaining 4xx falls back to non-streaming form — a fallback to a
    /// different request shape, not an ADR-002 4xx retry.
    async fn generate_turn_stream(
        &self,
        request: TurnRequest,
        sink: Sender<WriterEvent>,
        cancel: CancellationToken,
    ) -> Result<GeneratedTurnDraft, ProviderError> {
        // Issue #10: the streaming attempt and any non-streaming fallback
        // share ONE `request_timeout_ms` budget (see `fallback_within_budget`),
        // so a slow model's worst-case turn latency stays bounded at roughly
        // a single deadline instead of doubling.
        let started = std::time::Instant::now();
        let mut emitted = false;
        let mut result = self
            .do_generate_turn_stream(&request, &sink, &cancel, false, &mut emitted)
            .await;
        // Issue #11: a 400 on a request carrying BOTH `stream:true` and
        // `response_format` is ambiguous — the schema may be rejected, or the
        // server may reject only the combination. Demoting structured output
        // for the whole session here would over-trigger (a server that
        // accepts the same schema non-streaming would lose guided decoding
        // forever), so retry the STREAM once without response_format first.
        // Only the non-streaming ladder's own 400 arm — where the schema
        // alone is on trial — may demote.
        if matches!(
            result,
            Err(ProviderError::Protocol(ref detail)) if detail == "HTTP 400"
        ) && self.config.structured_output == StructuredOutputMode::Auto
            && request.json_schema.is_some()
            && self.structured_enabled()
        {
            tracing::warn!(
                target: "story_provider::openai_compatible",
                generation_id = %request.generation_id,
                "streaming request with response_format rejected (HTTP 400); retrying the stream without response_format"
            );
            result = self
                .do_generate_turn_stream(&request, &sink, &cancel, true, &mut emitted)
                .await;
        }
        match result {
            Ok(draft) => Ok(draft),
            // Cancellation is player intent, not a failure — never retried.
            Err(ProviderError::Cancelled) => Err(ProviderError::Cancelled),
            // A timeout means the model is slow; re-asking non-streaming
            // would just re-wait the full deadline (do_generate's timeout
            // policy), so surface it for the player to act on.
            Err(error @ ProviderError::Timeout { .. }) => Err(error),
            // A contract failure (typically max_tokens truncating the JSON
            // after the narration streamed) historically self-healed via
            // the non-streaming ladder. The streamed text is display-only
            // and is replaced by the committed view, so the bounded retry
            // does not duplicate anything — restore that self-healing.
            Err(error @ ProviderError::InvalidGeneration(_)) => {
                tracing::warn!(
                    target: "story_provider::openai_compatible",
                    generation_id = %request.generation_id,
                    chunks_surfaced = emitted,
                    error = %error,
                    "streamed turn violated the contract; retrying non-streaming"
                );
                self.fallback_within_budget(request, cancel, started).await
            }
            Err(error) if !emitted => {
                tracing::warn!(
                    target: "story_provider::openai_compatible",
                    generation_id = %request.generation_id,
                    error = %error,
                    "turn streaming failed before any narration chunk; falling back to non-streaming generation"
                );
                self.fallback_within_budget(request, cancel, started).await
            }
            // A transient transport failure mid-stream (connection reset,
            // truncated body → Protocol/Unavailable) also falls back: the
            // streamed text is display-only and is replaced by the committed
            // view, so the non-streaming ladder's retries — which the
            // pre-PR single-pass path always had — never duplicate visible
            // prose. Timeout is excluded above; Cancelled is player intent.
            Err(error @ (ProviderError::Protocol(_) | ProviderError::Unavailable(_))) => {
                tracing::warn!(
                    target: "story_provider::openai_compatible",
                    generation_id = %request.generation_id,
                    chunks_surfaced = emitted,
                    error = %error,
                    "turn stream broke mid-generation; retrying non-streaming"
                );
                self.fallback_within_budget(request, cancel, started).await
            }
            Err(error) => Err(error),
        }
    }

    /// Plain-prose translation (EN-first narration pipeline): a plain
    /// (non-JSON-schema) chat completion whose engine-authored messages pass
    /// through verbatim, with the full transient-retry ladder of
    /// [`Self::generate_turn`] (via [`Self::do_translate`]) and no recursion —
    /// a translation failure surfaces to the engine, which degrades
    /// gracefully (M2).
    async fn translate(
        &self,
        request: TranslationRequest,
        cancel: CancellationToken,
    ) -> Result<TranslationResult, ProviderError> {
        self.do_translate(&request, &cancel).await
    }

    /// Streaming translation: reuses the shared SSE pump of
    /// [`Self::write_stream`] — the decoded text deltas are RAW translated
    /// prose (no [`crate::narration_stream::NarrationStreamExtractor`]: there
    /// is no JSON envelope to strip), forwarded to `sink` in arrival order;
    /// the full text plus usage is returned once `[DONE]` is observed. The
    /// FINAL text is sanitized exactly like the non-streaming path
    /// ([`sanitized_translation`]); the streamed chunks stay raw. A body that
    /// ends without `[DONE]` is a protocol error (no partial commits). One
    /// pre-chunk fallback mirrors [`Self::generate_turn_stream`]'s documented
    /// semantics: a failure before any chunk was surfaced retries once
    /// non-streaming (nothing visible could be duplicated); once chunks have
    /// been surfaced the error is returned for graceful degradation.
    async fn translate_stream(
        &self,
        request: TranslationRequest,
        sink: Sender<WriterEvent>,
        cancel: CancellationToken,
    ) -> Result<TranslationResult, ProviderError> {
        let mut body = self.assemble_translate_body(&request);
        body.stream = true;
        // Ask spec-conformant servers to attach a final usage frame so token
        // accounting does not silently disappear on this streamed path either
        // (same pattern as the turn/writer streaming paths).
        body.stream_options = Some(crate::envelope::StreamOptions {
            include_usage: true,
        });
        let model_name = self.translation_model_name();
        let call_id = story_model::uuid::Uuid::new_v4();

        // Latched only when a chunk is actually accepted by the sink, gating
        // the non-streaming fallback below (same discipline as the turn path).
        let mut emitted = false;
        let stream_result = self
            .run_sse_stream(&body, &cancel, |text| {
                if sink
                    .try_send(WriterEvent::Chunk {
                        text: text.to_string(),
                    })
                    .is_ok()
                {
                    emitted = true;
                }
            })
            .await;
        // A body that ends without `[DONE]` is a protocol error so partial
        // translations never commit — folded into the fallback decision so a
        // pre-chunk occurrence still gets the single non-streaming attempt.
        let summary = match stream_result {
            Ok(summary) if summary.saw_done => Ok(summary),
            Ok(_) => Err(ProviderError::Protocol(
                "stream ended without [DONE]".to_string(),
            )),
            Err(error) => Err(error),
        };
        let summary = match summary {
            Ok(summary) => summary,
            // Cancellation is player intent, not a failure — never retried.
            Err(ProviderError::Cancelled) => return Err(ProviderError::Cancelled),
            // A timeout means the model is slow; re-asking non-streaming would
            // just re-wait the full deadline, so surface it (same policy as
            // the turn streaming path).
            Err(error @ ProviderError::Timeout { .. }) => return Err(error),
            Err(error) if !emitted => {
                tracing::warn!(
                    target: "story_provider::openai_compatible",
                    call_id = %call_id,
                    error = %error,
                    "translation stream failed before any chunk; falling back to non-streaming translation"
                );
                return self.do_translate(&request, &cancel).await;
            }
            // Mid-stream break: chunks were already surfaced and a retry could
            // duplicate visible prose — surface the error; the engine degrades
            // gracefully.
            Err(error) => return Err(error),
        };

        // Best-effort final notification; a dropped receiver is not an error.
        let _ = sink.try_send(WriterEvent::Done {
            usage: summary.usage.clone(),
            finish_reason: summary.finish_reason.clone(),
        });

        log_token_usage("translation", call_id, model_name, summary.usage.clone());
        let text = sanitized_translation(&summary.full_text);
        if text.trim().is_empty() {
            return Err(ProviderError::Protocol(
                "empty translation response".to_string(),
            ));
        }
        Ok(TranslationResult {
            text,
            usage: summary.usage,
        })
    }
}

impl OpenAiCompatibleProvider {
    /// Non-streaming fallback bounded by the turn's remaining time budget
    /// (issue #10). The streaming attempt already consumed part of
    /// `request_timeout_ms`; the fallback ladder (its own transient retries
    /// plus any repair pass) runs only inside what remains, so the
    /// worst-case turn latency is roughly one `request_timeout_ms` instead
    /// of doubling. A budget that already ran out (or is too small to
    /// plausibly complete a fresh request) surfaces `Timeout` immediately —
    /// the player has waited a full deadline either way.
    async fn fallback_within_budget(
        &self,
        request: TurnRequest,
        cancel: CancellationToken,
        started: std::time::Instant,
    ) -> Result<GeneratedTurnDraft, ProviderError> {
        let remaining_ms = self
            .config
            .request_timeout_ms
            .saturating_sub(started.elapsed().as_millis() as u64);
        if remaining_ms < FALLBACK_MIN_BUDGET_MS {
            tracing::warn!(
                target: "story_provider::openai_compatible",
                generation_id = %request.generation_id,
                remaining_ms,
                "turn budget exhausted by the streaming attempt; surfacing Timeout instead of a non-streaming re-ask"
            );
            return Err(ProviderError::Timeout {
                ms: self.config.request_timeout_ms,
            });
        }
        match tokio::time::timeout(
            Duration::from_millis(remaining_ms),
            crate::provider::LlmProvider::generate_turn(self, request, cancel),
        )
        .await
        {
            Ok(result) => result,
            Err(_deadline_elapsed) => Err(ProviderError::Timeout {
                ms: self.config.request_timeout_ms,
            }),
        }
    }

    /// Shared SSE machinery for both streaming paths (issue #9): send with
    /// cancellation raced, status check, byte-stream pump through
    /// [`SseParser`], per-delta decode, usage / finish_reason capture, and
    /// `[DONE]` detection. `on_text` observes every non-empty delta text in
    /// arrival order — forwarding chunks or feeding the narration extractor
    /// is the caller's concern.
    ///
    /// A body that ends without `[DONE]` is NOT an error here: the Writer
    /// path hard-errors on it, while the turn path first attempts a strict
    /// parse of the accumulated text (see `saw_done` in the summary).
    async fn run_sse_stream<F>(
        &self,
        body: &ChatCompletionRequest,
        cancel: &CancellationToken,
        mut on_text: F,
    ) -> Result<SseStreamSummary, ProviderError>
    where
        F: FnMut(&str),
    {
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }

        // Single attempt — once the stream has started we cannot transparently
        // retry (chunks may have already been surfaced to the UI). Pre-stream
        // errors (connect / 4xx / 5xx) are surfaced to the caller.
        let send = self
            .authorize(self.client.post(self.chat_url()))
            .json(&body)
            .send();
        let resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            r = send => r.map_err(|e| map_send_error(e, self.config.request_timeout_ms))?,
        };
        let status = resp.status();
        if !status.is_success() {
            return Err(ProviderError::Protocol(format!("HTTP {}", status.as_u16())));
        }

        let mut stream = resp.bytes_stream();
        let mut parser = SseParser::new();
        let mut full_text = String::new();
        let mut usage: Option<TokenUsage> = None;
        // The server-reported termination reason rides the final chunk before
        // `[DONE]` ("stop" / "length" / ...). The last chunk that carries one
        // wins; a stream with no finish_reason stays `None`.
        let mut finish_reason: Option<String> = None;
        let mut saw_done = false;

        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    // Cancel discards any buffered / in-flight text.
                    return Err(ProviderError::Cancelled);
                }
                chunk = stream.next() => {
                    match chunk {
                        None => break,
                        Some(Err(e)) => {
                            return Err(map_send_error(e, self.config.request_timeout_ms));
                        }
                        Some(Ok(bytes)) => {
                            for ev in parser.feed(bytes.as_ref()) {
                                match ev {
                                    SseEvent::Data(payload) => {
                                        if let Some(parsed) = parse_stream_delta(&payload) {
                                            if let Some(text) = parsed.text
                                                && !text.is_empty()
                                            {
                                                full_text.push_str(&text);
                                                on_text(&text);
                                            }
                                            if let Some(u) = parsed.usage {
                                                usage = Some(u);
                                            }
                                            if parsed.finish_reason.is_some() {
                                                finish_reason = parsed.finish_reason;
                                            }
                                        }
                                        // Unknown payloads (keep-alive comments,
                                        // unparseable deltas) are ignored.
                                    }
                                    SseEvent::Done => {
                                        saw_done = true;
                                        break;
                                    }
                                    SseEvent::Incomplete => {}
                                }
                            }
                            if saw_done {
                                break;
                            }
                        }
                    }
                }
            }
        }

        Ok(SseStreamSummary {
            full_text,
            usage,
            finish_reason,
            saw_done,
        })
    }

    /// Single-attempt streaming body of [`Self::generate_turn_stream`].
    ///
    /// `emitted` is set once a narration chunk has actually been accepted by
    /// the sink, gating the non-streaming fallback in the caller.
    /// `suppress_rf` omits `response_format` from this attempt (the
    /// stream-only 400 retry of issue #11 — it does NOT touch the session's
    /// structured-output flag).
    async fn do_generate_turn_stream(
        &self,
        request: &TurnRequest,
        sink: &Sender<WriterEvent>,
        cancel: &CancellationToken,
        suppress_rf: bool,
        emitted: &mut bool,
    ) -> Result<GeneratedTurnDraft, ProviderError> {
        // Identical envelope to a normal turn (shared assembly), but SSE.
        // `include_usage` is required for spec-conformant servers (e.g.
        // api.openai.com) to attach a final usage frame — without it token
        // accounting silently disappears on the streamed path.
        let mut body = self.assemble_turn_body(request, suppress_rf, None);
        body.stream = true;
        body.stream_options = Some(crate::envelope::StreamOptions {
            include_usage: true,
        });
        let model_name = if request.model.is_empty() || request.model == "mock" {
            &self.config.model
        } else {
            &request.model
        };

        // Only the decoded narration prose is surfaced; JSON tokens stay
        // invisible. `emitted` gates the caller's non-streaming fallback, so
        // it must be latched even when the pump below ends in an error.
        let mut emitted_local = false;
        let mut extractor = crate::narration_stream::NarrationStreamExtractor::new();
        let pump = self
            .run_sse_stream(&body, cancel, |text| {
                let narration = extractor.feed(text);
                if !narration.is_empty()
                    && sink
                        .try_send(WriterEvent::Chunk { text: narration })
                        .is_ok()
                {
                    emitted_local = true;
                }
            })
            .await;
        if emitted_local {
            *emitted = true;
        }
        let summary = pump?;

        if !summary.saw_done {
            // Some OpenAI-compatible servers/proxies close the body after
            // the last delta without the `[DONE]` sentinel. The accumulated
            // text is still run through the strict parser below; only an
            // unparseable body without `[DONE]` becomes a protocol error
            // (never a commit of partial text).
            tracing::warn!(
                target: "story_provider::openai_compatible",
                generation_id = %request.generation_id,
                "stream ended without [DONE]; attempting strict parse of accumulated text"
            );
        }

        // Best-effort final notification; a dropped receiver is not an error.
        let _ = sink.try_send(WriterEvent::Done {
            usage: summary.usage.clone(),
            finish_reason: summary.finish_reason.clone(),
        });
        log_token_usage(
            "turn",
            request.generation_id,
            model_name,
            summary.usage.clone(),
        );

        // The committed turn ALWAYS goes through the existing strict parser
        // on the complete text — the streaming extractor is display-only.
        let full_text = &summary.full_text;
        let parsed_content = if is_choice_only_request(request) {
            crate::recovery::parse_generated_choices(full_text, request.generation_id)
        } else {
            parse_generated_turn(full_text, request.generation_id)
        };
        match parsed_content {
            Ok(outcome) => {
                let mut draft = outcome.draft;
                if draft.usage.is_none() {
                    draft.usage = summary.usage;
                }
                Ok(draft)
            }
            Err(e) => {
                if !summary.saw_done {
                    // Unparseable body AND no `[DONE]`: protocol error so
                    // the host surfaces a recoverable error and the engine
                    // restores the checkpoint rather than committing
                    // partial text.
                    return Err(ProviderError::Protocol(
                        "stream ended without [DONE]".to_string(),
                    ));
                }
                tracing::warn!(
                    target: "story_provider::openai_compatible",
                    generation_id = %request.generation_id,
                    model = %self.config.model,
                    assistant_content_chars = full_text.chars().count(),
                    error = %e,
                    "streamed turn content rejected by game response contract"
                );
                Err(e)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// OpenAI streaming-delta payload parsing
// ---------------------------------------------------------------------------

/// Result of one shared SSE pump run ([`OpenAiCompatibleProvider::run_sse_stream`]):
/// the coalesced text, the last observed usage / finish_reason, and whether
/// the `[DONE]` sentinel was seen before the body ended.
struct SseStreamSummary {
    full_text: String,
    usage: Option<TokenUsage>,
    finish_reason: Option<String>,
    saw_done: bool,
}

/// Decoded payload from one OpenAI streaming chunk: the delta text (if any),
/// the optional per-chunk / final usage, and the optional `finish_reason`.
/// `None` if the payload is unparseable or carries none of those (e.g. a
/// keep-alive chunk).
struct ParsedDelta {
    text: Option<String>,
    usage: Option<TokenUsage>,
    finish_reason: Option<String>,
}

/// Serde-tolerant decoder for one OpenAI streaming `data:` payload. Unknown
/// fields are ignored; missing `choices` / `delta` / `content` default to
/// empty. The final chunk before `[DONE]` typically carries
/// `finish_reason` (`"stop"` / `"length"`) with an empty delta.
fn parse_stream_delta(payload: &str) -> Option<ParsedDelta> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct StreamChunk {
        #[serde(default)]
        choices: Vec<StreamChoice>,
        #[serde(default)]
        usage: Option<StreamUsage>,
    }
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct StreamChoice {
        #[serde(default)]
        delta: Option<StreamDelta>,
        #[serde(default)]
        finish_reason: Option<String>,
    }
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct StreamDelta {
        #[serde(default)]
        content: Option<String>,
    }
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct StreamUsage {
        #[serde(default)]
        prompt_tokens: Option<u32>,
        #[serde(default)]
        completion_tokens: Option<u32>,
        #[serde(default)]
        total_tokens: Option<u32>,
    }
    impl StreamUsage {
        fn to_token_usage(&self) -> Option<TokenUsage> {
            let prompt = self.prompt_tokens?;
            let completion = self.completion_tokens.unwrap_or(0);
            let total = self.total_tokens.unwrap_or(prompt + completion);
            Some(TokenUsage {
                prompt_tokens: prompt,
                completion_tokens: completion,
                total_tokens: total,
            })
        }
    }

    let parsed: StreamChunk = serde_json::from_str(payload).ok()?;
    let choice = parsed.choices.first();
    let text = choice
        .and_then(|c| c.delta.as_ref())
        .and_then(|d| d.content.clone());
    let usage = parsed.usage.and_then(|u| u.to_token_usage());
    let finish_reason = choice.and_then(|c| c.finish_reason.clone());
    Some(ParsedDelta {
        text,
        usage,
        finish_reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_predicate_classifies_common_hosts() {
        assert!(is_loopback_base_url("http://127.0.0.1:8080"));
        assert!(is_loopback_base_url("http://localhost:8080"));
        assert!(is_loopback_base_url("http://127.1.2.3"));
        assert!(is_loopback_base_url("http://[::1]:8080"));
        assert!(is_loopback_base_url("http://localhost"));
        assert!(!is_loopback_base_url("http://192.168.0.5:8080"));
        assert!(!is_loopback_base_url("http://10.0.0.1"));
        assert!(!is_loopback_base_url("http://example.com"));
    }

    #[test]
    fn join_url_handles_trailing_slash_and_missing_leading_slash() {
        assert_eq!(
            join_url("http://127.0.0.1:8080", "/v1/chat/completions"),
            "http://127.0.0.1:8080/v1/chat/completions"
        );
        assert_eq!(
            join_url("http://127.0.0.1:8080/", "v1/chat/completions"),
            "http://127.0.0.1:8080/v1/chat/completions"
        );
    }

    #[test]
    fn backoff_is_bounded_and_monotonic() {
        let b0 = OpenAiCompatibleProvider::backoff(0);
        let b3 = OpenAiCompatibleProvider::backoff(3);
        let b_huge = OpenAiCompatibleProvider::backoff(99);
        assert!(b3 > b0, "backoff should grow: {b0:?} vs {b3:?}");
        assert!(
            b_huge <= MAX_BACKOFF,
            "backoff must be capped: {b_huge:?} > {MAX_BACKOFF:?}"
        );
    }

    #[test]
    fn context_budget_truncates_only_when_input_exceeds_budget() {
        let request = TurnRequest {
            generation_id: story_model::uuid::Uuid::nil(),
            messages: vec![
                story_model::ChatMessage {
                    role: "system".to_string(),
                    content: "system".to_string(),
                },
                story_model::ChatMessage {
                    role: "user".to_string(),
                    content: "가나다라마바사아자차카타파하가나다라마바사아자차카타파하가나다라마바사아자차카타파하가나다라마바사아자차카타파하".to_string(),
                },
            ],
            model: "test".to_string(),
            temperature: 0.2,
            top_p: 0.9,
            top_k: 0,
            max_tokens: 2,
            json_schema: None,
            frequency_penalty: None,
            presence_penalty: None,
        };
        let unchanged = bound_context(&request, 100);
        assert_eq!(unchanged.messages[1].content, request.messages[1].content);
        let bounded = bound_context(&request, 50);
        assert!(bounded.messages[1].content.chars().count() <= 48);
        assert!(bounded.messages[1].content.contains("중략"));
    }

    #[test]
    fn parse_stream_delta_extracts_text_usage_and_finish_reason() {
        // A plain text delta: no finish_reason, no usage.
        let delta = parse_stream_delta(r#"{"choices":[{"delta":{"content":"비가"}}]}"#)
            .expect("text delta");
        assert_eq!(delta.text.as_deref(), Some("비가"));
        assert_eq!(delta.usage, None);
        assert_eq!(delta.finish_reason, None);

        // The final chunk before [DONE]: empty delta + the termination reason
        // (and optionally the usage block).
        let final_chunk = parse_stream_delta(
            r#"{"choices":[{"delta":{},"finish_reason":"length"}],"usage":{"prompt_tokens":9,"completion_tokens":88}}"#,
        )
        .expect("final chunk");
        assert_eq!(final_chunk.text, None);
        assert_eq!(final_chunk.finish_reason.as_deref(), Some("length"));
        let usage = final_chunk.usage.expect("usage");
        assert_eq!(usage.completion_tokens, 88);

        // A keep-alive / unparseable payload still yields None overall.
        assert!(parse_stream_delta("not json").is_none());
    }

    #[test]
    fn context_budget_is_a_hard_bound_across_repair_messages() {
        let messages = vec![
            ChatMessage {
                role: "system".to_string(),
                content: "S".repeat(100),
            },
            ChatMessage {
                role: "user".to_string(),
                content: "U".repeat(100),
            },
            ChatMessage {
                role: "assistant".to_string(),
                content: "A".repeat(100),
            },
            ChatMessage {
                role: "user".to_string(),
                content: "R".repeat(100),
            },
        ];
        let bounded = bound_messages(&messages, 10, 50);
        let total = bounded
            .iter()
            .map(|message| message.content.chars().count())
            .sum::<usize>();
        assert!(total <= 40, "input budget must be hard: {total}");
        assert!(!bounded[0].content.is_empty(), "system context retained");
        assert!(
            !bounded[3].content.is_empty(),
            "repair instruction retained"
        );
        assert!(bounded[0].content.len() >= bounded[1].content.len());
        assert!(bounded[3].content.len() >= bounded[2].content.len());
    }
}
