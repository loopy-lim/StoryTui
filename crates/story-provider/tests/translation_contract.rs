//! HTTP contract tests for the EN-first narration pipeline's translation
//! passes ([`LlmProvider::translate`] / [`LlmProvider::translate_stream`])
//! against a wiremock server — same harness style as `openai_contract.rs`.
//!
//! Covers: the plain (non-JSON-schema) chat-completion body shape posted to
//! the configured chat path, the `translation_model` override, the ADR-002
//! retry contract (4xx never retried, 5xx retried up to `max_retries`), SSE
//! delta forwarding to the sink in arrival order with the full text + usage
//! returned at `[DONE]`, and the operator sampler profile landing on the wire.

use std::time::Duration;

use story_model::{ChatMessage, ProviderError, TranslationRequest, WriterEvent};
use story_provider::{LlmProvider, OpenAiCompatibleProvider, ProviderConfig, StructuredOutputMode};
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn cfg_for(server: &MockServer) -> ProviderConfig {
    let mut c = ProviderConfig::defaults();
    c.base_url = server.uri();
    c.model = "test-model".to_string();
    c.request_timeout_ms = 5_000;
    c.connect_timeout_ms = 2_000;
    c.max_retries = 2;
    // Structured output is irrelevant to translation (no response_format is
    // ever attached); OFF keeps unrelated Auto-fallback machinery out.
    c.structured_output = StructuredOutputMode::Off;
    c
}

fn translation_request() -> TranslationRequest {
    TranslationRequest {
        messages: vec![
            ChatMessage {
                role: "system".to_string(),
                content: "Translate the narration into Korean.".to_string(),
            },
            ChatMessage {
                role: "user".to_string(),
                content: "The rain stopped.".to_string(),
            },
        ],
        max_tokens: 700,
    }
}

/// OpenAI-shaped non-streaming chat-completion envelope carrying translated
/// prose plus usage.
fn translation_envelope(content: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "chatcmpl-x",
        "object": "chat.completion",
        "model": "test",
        "choices": [
            {"index": 0, "message": {"role": "assistant", "content": content}, "finish_reason": "stop"}
        ],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
    })
}

fn sse_response(body: Vec<u8>) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
}

/// One SSE `data:` event carrying a content delta.
fn delta_event(content: &str) -> String {
    let payload = serde_json::json!({
        "choices": [{"delta": {"content": content}}]
    });
    format!("data: {payload}\n\n")
}

const TRANSLATED: &str = "비가 그쳤다. 노란 우산이 멈춰 섰다.";

// ---------------------------------------------------------------------------

#[tokio::test]
async fn translate_posts_expected_body_and_returns_text_with_usage() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(translation_envelope(TRANSLATED)))
        .mount(&server)
        .await;

    let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).expect("provider");
    let result = provider
        .translate(translation_request(), CancellationToken::new())
        .await
        .expect("translation ok");

    // Raw prose comes back verbatim — no game-contract parsing ran on it.
    assert_eq!(result.text, TRANSLATED);
    let usage = result.usage.expect("usage");
    assert_eq!(usage.prompt_tokens, 10);
    assert_eq!(usage.completion_tokens, 5);
    assert_eq!(usage.total_tokens, 15);

    // Body shape: primary model, engine-authored messages verbatim, the
    // request's output cap, plain completion (no response_format, no stream).
    let requests = server.received_requests().await.expect("recorded");
    assert_eq!(requests.len(), 1);
    let body: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("JSON body");
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["max_tokens"], 700);
    assert_eq!(body["stream"], false);
    assert!(
        body.get("response_format").is_none(),
        "translation must never attach response_format: {body}"
    );
    let messages = body["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(
        messages[0]["content"],
        "Translate the narration into Korean."
    );
    assert_eq!(messages[1]["role"], "user");
    assert_eq!(messages[1]["content"], "The rain stopped.");
}

#[tokio::test]
async fn translation_model_override_is_used_when_set() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(translation_envelope(TRANSLATED)))
        .mount(&server)
        .await;

    let mut config = cfg_for(&server);
    config.translation_model = Some("translator-4b".to_string());
    let provider = OpenAiCompatibleProvider::new(config).expect("provider");
    provider
        .translate(translation_request(), CancellationToken::new())
        .await
        .expect("translation ok");

    let requests = server.received_requests().await.expect("recorded");
    let body: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("JSON body");
    assert_eq!(
        body["model"], "translator-4b",
        "translation_model must override the primary model: {body}"
    );
}

#[tokio::test]
async fn translate_client_error_4xx_not_retried() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(400))
        .mount(&server)
        .await;

    let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).expect("provider");
    let err = provider
        .translate(translation_request(), CancellationToken::new())
        .await
        .expect_err("4xx must fail");

    assert!(
        matches!(err, ProviderError::Protocol(ref msg) if msg.contains("400")),
        "expected Protocol(400), got {err:?}"
    );
    let n = server.received_requests().await.expect("recorded").len();
    assert_eq!(
        n, 1,
        "4xx MUST NOT be retried — expected exactly 1 request, got {n}"
    );
}

#[tokio::test]
async fn translate_server_error_5xx_retried_per_max_retries() {
    let server = MockServer::start().await;
    // 500 twice (max_retries = 2), then the third attempt would exceed the
    // budget — the error surfaces after exactly 3 requests.
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;

    let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).expect("provider");
    let err = provider
        .translate(translation_request(), CancellationToken::new())
        .await
        .expect_err("persistent 5xx must fail");

    assert!(
        matches!(err, ProviderError::Protocol(ref msg) if msg.contains("500")),
        "expected Protocol(500), got {err:?}"
    );
    let n = server.received_requests().await.expect("recorded").len();
    assert_eq!(
        n, 3,
        "5xx retried per max_retries=2 — expected exactly 3 requests, got {n}"
    );
}

#[tokio::test]
async fn translate_5xx_then_200_recovers() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(500))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(translation_envelope(TRANSLATED)))
        .mount(&server)
        .await;

    let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).expect("provider");
    let result = provider
        .translate(translation_request(), CancellationToken::new())
        .await
        .expect("retried then succeeded");
    assert_eq!(result.text, TRANSLATED);

    let n = server.received_requests().await.expect("recorded").len();
    assert_eq!(n, 2, "one retry after the transient 500 — got {n}");
}

#[tokio::test]
async fn translation_burst_preserves_every_chunk_on_a_small_channel() {
    let server = MockServer::start().await;
    let mut body = (0..65)
        .map(|i| delta_event(&format!("조각{i} ")))
        .collect::<String>();
    body.push_str("data: [DONE]\n\n");
    Mock::given(method("POST"))
        .respond_with(sse_response(body.into_bytes()))
        .mount(&server)
        .await;
    let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    let stream = provider.translate_stream(translation_request(), tx, CancellationToken::new());
    let drain = async move {
        let mut preview = String::new();
        while let Some(event) = rx.recv().await {
            if let WriterEvent::Chunk { text } = event {
                preview.push_str(&text);
            }
        }
        preview
    };
    let (result, preview) = tokio::join!(stream, drain);
    assert_eq!(preview.trim(), result.unwrap().text.trim());
    assert_eq!(preview.split_whitespace().count(), 65);
}

#[tokio::test]
async fn translate_stream_forwards_deltas_in_order_and_returns_full_text_and_usage() {
    // Three raw-prose deltas (translation output is NOT run through the
    // narration JSON extractor), a usage frame, then [DONE].
    let pieces = ["비가", " 그쳤다.", " 노란 우산이 멈춰 섰다."];
    let mut sse = String::new();
    for piece in pieces {
        sse.push_str(&delta_event(piece));
    }
    sse.push_str(
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"total_tokens\":15}}\n\n",
    );
    sse.push_str("data: [DONE]\n\n");

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("\"stream\":true"))
        .and(body_string_contains(
            "\"stream_options\":{\"include_usage\":true}",
        ))
        .respond_with(sse_response(sse.into_bytes()))
        .mount(&server)
        .await;

    let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).expect("provider");
    let (tx, mut rx) = tokio::sync::mpsc::channel::<WriterEvent>(64);
    let result = provider
        .translate_stream(translation_request(), tx, CancellationToken::new())
        .await
        .expect("streamed translation ok");

    assert_eq!(result.text, TRANSLATED);
    let usage = result.usage.expect("usage from stream");
    assert_eq!(usage.total_tokens, 15);

    // Sink ordering: each delta forwarded verbatim in arrival order, then a
    // terminal Done event. No JSON keys leak (there is no envelope to strip —
    // the deltas ARE the prose).
    let mut chunks = Vec::new();
    let mut done_usage = None;
    while let Some(ev) = rx.recv().await {
        match ev {
            WriterEvent::Chunk { text } => chunks.push(text),
            WriterEvent::Done { usage, .. } => {
                done_usage = usage;
                break;
            }
            WriterEvent::Error { .. } => {}
        }
    }
    assert_eq!(chunks, pieces.to_vec(), "deltas forwarded in order");
    assert_eq!(done_usage.expect("Done usage").total_tokens, 15);

    // Exactly one streaming request carrying the sampler/stream_options shape.
    let requests = server.received_requests().await.expect("recorded");
    assert_eq!(
        requests.len(),
        1,
        "single streaming attempt — got {}",
        requests.len()
    );
    let body: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("JSON body");
    assert_eq!(body["stream"], true);
    assert_eq!(body["stream_options"]["include_usage"], true);
    assert_eq!(body["model"], "test-model");
}

#[tokio::test]
async fn translate_stream_without_done_is_a_protocol_error() {
    // A body that ends without the [DONE] sentinel must not commit partial
    // translated text.
    let mut sse = delta_event("비가");
    sse.push_str(" 그쳤다.");
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(sse_response(sse.into_bytes()))
        .mount(&server)
        .await;

    let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).expect("provider");
    let (tx, _rx) = tokio::sync::mpsc::channel::<WriterEvent>(16);
    let err = provider
        .translate_stream(translation_request(), tx, CancellationToken::new())
        .await
        .expect_err("missing [DONE] must fail");
    assert!(
        matches!(err, ProviderError::Protocol(ref msg) if msg.contains("[DONE]")),
        "expected a [DONE] protocol error, got {err:?}"
    );
}

#[tokio::test]
async fn translate_uses_samplers_from_provider_config() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(translation_envelope(TRANSLATED)))
        .mount(&server)
        .await;

    let mut config = cfg_for(&server);
    config.temperature = 0.25;
    config.top_p = 0.81;
    config.top_k = 7;
    config.max_tokens = 4_096; // request's 700 cap still wins (min rule)
    config.frequency_penalty = 0.4;
    config.presence_penalty = 0.2;
    config.repetition_penalty = 1.12;
    config.dry_multiplier = 0.9;
    config.dry_base = 1.8;
    config.dry_allowed_length = 3;
    config.dry_penalty_range = 512;
    let provider = OpenAiCompatibleProvider::new(config).expect("provider");
    provider
        .translate(translation_request(), CancellationToken::new())
        .await
        .expect("translation ok");

    let requests = server.received_requests().await.expect("recorded");
    assert_eq!(requests.len(), 1);
    let body: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("JSON body");
    assert_eq!(body["temperature"], 0.25);
    assert_eq!(body["top_p"], 0.81);
    assert_eq!(body["top_k"], 7);
    assert_eq!(body["frequency_penalty"], 0.4);
    assert_eq!(body["presence_penalty"], 0.2);
    assert_eq!(body["repetition_penalty"], 1.12);
    assert_eq!(body["dry_multiplier"], 0.9);
    assert_eq!(body["dry_base"], 1.8);
    assert_eq!(body["dry_allowed_length"], 3);
    assert_eq!(body["dry_penalty_range"], 512);
    // The request's smaller output cap is respected under the profile bound.
    assert_eq!(body["max_tokens"], 700);
}

#[tokio::test]
async fn translate_cancel_honored_no_retry_storm() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(translation_envelope(TRANSLATED))
                .set_delay(Duration::from_secs(30)),
        )
        .mount(&server)
        .await;

    let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).expect("provider");
    let cancel = CancellationToken::new();
    let cancel_clone = cancel.clone();
    let handle = tokio::spawn(async move {
        provider
            .translate(translation_request(), cancel_clone)
            .await
    });

    tokio::time::sleep(Duration::from_millis(100)).await;
    cancel.cancel();

    let result = tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("test hung")
        .expect("join");
    assert!(
        matches!(result, Err(ProviderError::Cancelled)),
        "expected Cancelled, got {result:?}"
    );
    let n = server.received_requests().await.expect("recorded").len();
    assert!(n <= 1, "cancel MUST stop the retry loop — got {n}");
}

#[tokio::test]
async fn openai_provider_advertises_translation_support() {
    let provider = OpenAiCompatibleProvider::new(ProviderConfig::defaults()).expect("provider");
    assert!(
        provider.capabilities().supports_translation,
        "the OpenAI-compatible provider implements both translation paths"
    );
}

#[tokio::test]
async fn translate_stream_pre_chunk_5xx_falls_back_to_non_streaming() {
    let server = MockServer::start().await;
    // First call is streaming (`stream: true`) -> server returns 500 before any
    // chunk is surfaced. Fallback call is non-streaming (`stream: false`) ->
    // returns 200 with the full translated envelope.
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("\"stream\":true"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("\"stream\":false"))
        .respond_with(ResponseTemplate::new(200).set_body_json(translation_envelope(TRANSLATED)))
        .mount(&server)
        .await;

    let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).expect("provider");
    let (tx, mut rx) = tokio::sync::mpsc::channel::<WriterEvent>(16);
    let result = provider
        .translate_stream(translation_request(), tx, CancellationToken::new())
        .await
        .expect("pre-chunk 5xx must fall back to non-streaming translate");

    assert_eq!(result.text, TRANSLATED);
    assert!(
        rx.try_recv().is_err(),
        "non-streaming fallback emits no partial streaming chunks"
    );

    let requests = server.received_requests().await.expect("recorded");
    assert_eq!(
        requests.len(),
        2,
        "expected 1 streaming attempt + 1 non-streaming fallback, got {}",
        requests.len()
    );
    let first: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("JSON");
    let second: serde_json::Value = serde_json::from_slice(&requests[1].body).expect("JSON");
    assert_eq!(first["stream"], true);
    assert_eq!(second["stream"], false);
}

#[tokio::test]
async fn translate_stream_pre_chunk_protocol_error_falls_back_to_non_streaming() {
    let server = MockServer::start().await;
    // Streaming 200 with no text deltas and no [DONE] fails before any chunk is
    // forwarded to the sink, so it falls back to a single non-streaming call.
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("\"stream\":true"))
        .respond_with(sse_response(b": keep-alive\n\n".to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("\"stream\":false"))
        .respond_with(ResponseTemplate::new(200).set_body_json(translation_envelope(TRANSLATED)))
        .mount(&server)
        .await;

    let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).expect("provider");
    let (tx, _rx) = tokio::sync::mpsc::channel::<WriterEvent>(16);
    let result = provider
        .translate_stream(translation_request(), tx, CancellationToken::new())
        .await
        .expect("pre-chunk protocol error must fall back to non-streaming");
    assert_eq!(result.text, TRANSLATED);

    let requests = server.received_requests().await.expect("recorded");
    assert_eq!(requests.len(), 2);
}

#[tokio::test]
async fn translate_stream_post_chunk_failure_does_not_fall_back() {
    let server = MockServer::start().await;
    // Once a chunk was forwarded to the sink, falling back would risk
    // duplicating prose — a missing [DONE] must surface as an error without a
    // second non-streaming request.
    let sse = delta_event("비가");
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("\"stream\":true"))
        .respond_with(sse_response(sse.into_bytes()))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("\"stream\":false"))
        .respond_with(ResponseTemplate::new(200).set_body_json(translation_envelope(TRANSLATED)))
        .mount(&server)
        .await;

    let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).expect("provider");
    let (tx, mut rx) = tokio::sync::mpsc::channel::<WriterEvent>(16);
    let err = provider
        .translate_stream(translation_request(), tx, CancellationToken::new())
        .await
        .expect_err("post-chunk failure must not fall back");
    assert!(matches!(err, ProviderError::Protocol(ref msg) if msg.contains("[DONE]")));
    assert!(matches!(rx.recv().await, Some(WriterEvent::Chunk { text }) if text == "비가"));

    let requests = server.received_requests().await.expect("recorded");
    assert_eq!(
        requests.len(),
        1,
        "post-chunk failure must not trigger a non-streaming retry"
    );
}

// ---------------------------------------------------------------------------
// Review follow-ups: sanitization parity, empty output, model fallback.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn translate_strips_leading_reasoning_and_foreign_scripts() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(translation_envelope(
                "<think>plan the translation</think>비가 그쳤다. 又 고개를 끄덕였다.",
            )),
        )
        .mount(&server)
        .await;

    let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).expect("provider");
    let result = provider
        .translate(translation_request(), CancellationToken::new())
        .await
        .expect("translation ok");

    assert_eq!(
        result.text, "비가 그쳤다. 고개를 끄덕였다.",
        "translated prose gets the same strip_reasoning + scrub_foreign_scripts \
         treatment as native narration"
    );
}

#[tokio::test]
async fn translate_empty_or_whitespace_content_is_protocol_error() {
    for content in ["", "   "] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(translation_envelope(content)))
            .mount(&server)
            .await;

        let provider = OpenAiCompatibleProvider::new(cfg_for(&server)).expect("provider");
        let err = provider
            .translate(translation_request(), CancellationToken::new())
            .await
            .expect_err("empty translation must fail, not commit");
        assert!(
            matches!(err, ProviderError::Protocol(ref detail) if detail.contains("empty translation")),
            "expected empty-translation protocol error, got: {err:?}"
        );
    }
}

#[tokio::test]
async fn whitespace_translation_model_falls_back_to_primary() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(translation_envelope(TRANSLATED)))
        .mount(&server)
        .await;

    let mut config = cfg_for(&server);
    config.translation_model = Some("   ".to_string());
    let provider = OpenAiCompatibleProvider::new(config).expect("provider");
    provider
        .translate(translation_request(), CancellationToken::new())
        .await
        .expect("translation ok");

    let requests = server.received_requests().await.expect("recorded");
    let body: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("JSON body");
    assert_eq!(
        body["model"], "test-model",
        "a whitespace-only translation_model must fall back to the primary model: {body}"
    );
}
