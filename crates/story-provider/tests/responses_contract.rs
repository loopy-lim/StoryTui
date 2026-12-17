//! HTTP contract tests for [`ResponsesApiProvider`] against a wiremock
//! server speaking the OpenAI Responses API wire shape. No real OpenAI
//! account is involved — the token source is a test double.
//!
//! Covers: the request envelope (system messages → `instructions`, no
//! rejected fields), delta streaming → [`WriterEvent::Chunk`] + `Done`,
//! terminal stream events (`response.failed` / `response.incomplete` /
//! `error` / end without `response.completed`), the single 401 token
//! refresh, the HTTP 400 structured-output fallback, model listing, health
//! mapping, the retry budget, and mid-stream cancellation.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use story_model::uuid::Uuid;
use story_model::{
    ChatMessage, DirectorRequest, ProviderCapabilities, ProviderError, ProviderHealth, TokenUsage,
    TranslationRequest, TurnRequest, WriterEvent, WriterRequest,
};
use story_provider::{AccessTokenSource, LlmProvider, ResponsesApiProvider, ResponsesConfig};
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A valid `GeneratedTurn` JSON body (same shape as the openai_contract
/// fixture) — the strict recovery parser's input.
const VALID_TURN: &str = r#"{
  "narration": "비가 그쳤다. 노란 우산이 멈춰 섰다.",
  "choices": [
    {"id":"c1","label":"a","intent":"i","tone":null,"target":null,"risk":"safe","hidden_requirements":[],"preview":null}
  ],
  "state_patch": {
    "affection_delta": {},"trust_delta": {},"tension_delta": {},"relationship_transitions": {},
    "set_flags": {},"number_delta": {},"set_strings": {},"inventory_delta": {},"add_events": [],
    "next_location": null,"next_time_slot": null,"proposed_route": null
  },
  "summary": {
    "facts": [],"unresolved": [],"relationship_changes": [],"knowledge_changes": [],
    "interpretation": null,"address_form_changes": [],"important_player_actions": [],
    "source_history_ids": []
  }
}"#;

const NARRATION: &str = "비가 그쳤다. 노란 우산이 멈춰 섰다.";

/// A valid `DirectorPlan` JSON body (same shape as the
/// director_writer_contract fixture).
const VALID_PLAN: &str = r#"{
  "scene_goal":"비가 그친 카페에서 재회",
  "required_beats":["우산을 건넨다","나무가 웃는다"],
  "emotion_arcs":{"c-namu":{"character":"c-namu","start":"neutral","end":"happy","reason":"player kept a promise"}},
  "reveal_fact_ids":["fact-rain-stopped"],
  "must_not_reveal_fact_ids":["fact-namu-secret"],
  "proposed_patch":{
    "affection_delta":{"c-namu":3},"trust_delta":{},"tension_delta":{},
    "relationship_transitions":{},"set_flags":{},"number_delta":{},
    "set_strings":{},"inventory_delta":{},"add_events":[],
    "next_location":null,"next_time_slot":null,"proposed_route":null
  },
  "choices":[
    {"id":"c1","label":"우산을 건넨다","intent":"kindness","tone":"warm","target":"c-namu","risk":"safe","hidden_requirements":[],"preview":null}
  ],
  "conflict_checks":[],
  "end_condition":"scene continues"
}"#;

fn schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "narration": {"type": "string"},
            "choices": {"type": "array"},
            "state_patch": {"type": "object"},
            "summary": {"type": "object"}
        }
    })
}

// ---------------------------------------------------------------------------
// Test doubles
// ---------------------------------------------------------------------------

struct StaticToken(&'static str);

#[async_trait]
impl AccessTokenSource for StaticToken {
    async fn access_token(&self) -> Result<String, ProviderError> {
        Ok(self.0.to_string())
    }
}

/// Returns `tokens` in call order, repeating the last one afterwards.
struct RotatingToken {
    tokens: Vec<&'static str>,
    calls: AtomicUsize,
}

#[async_trait]
impl AccessTokenSource for RotatingToken {
    async fn access_token(&self) -> Result<String, ProviderError> {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.tokens[index.min(self.tokens.len() - 1)].to_string())
    }
}

fn cfg_for(server: &MockServer) -> ResponsesConfig {
    ResponsesConfig {
        base_url: server.uri(),
        model: "gpt-test".to_string(),
        translation_model: None,
        request_timeout_ms: 5_000,
        connect_timeout_ms: 2_000,
        max_retries: 2,
    }
}

fn test_provider(config: ResponsesConfig) -> ResponsesApiProvider {
    ResponsesApiProvider::new(config, Arc::new(StaticToken("test-token"))).expect("provider")
}

fn chat(role: &str, content: &str) -> ChatMessage {
    ChatMessage {
        role: role.to_string(),
        content: content.to_string(),
    }
}

fn turn_request() -> TurnRequest {
    TurnRequest {
        generation_id: Uuid::nil(),
        messages: vec![chat("system", "contract"), chat("user", "go")],
        model: "mock".to_string(),
        temperature: 0.85,
        top_p: 0.92,
        top_k: 40,
        max_tokens: 1800,
        json_schema: None,
        frequency_penalty: None,
        presence_penalty: None,
    }
}

fn writer_request() -> WriterRequest {
    WriterRequest {
        generation_id: Uuid::nil(),
        messages: vec![chat("system", "write")],
        model: "mock".to_string(),
        temperature: 0.85,
        top_p: 0.92,
        top_k: 40,
        max_tokens: 1800,
        plan_digest: "abcdef".to_string(),
    }
}

fn director_request() -> DirectorRequest {
    DirectorRequest {
        generation_id: Uuid::nil(),
        messages: vec![chat("system", "plan")],
        model: "mock".to_string(),
        temperature: 0.7,
        top_p: 0.9,
        top_k: 40,
        max_tokens: 1024,
        json_schema: None,
    }
}

fn translation_request() -> TranslationRequest {
    TranslationRequest {
        messages: vec![
            chat("system", "translate to Korean"),
            chat("user", "It rained."),
        ],
        max_tokens: 512,
    }
}

// ---------------------------------------------------------------------------
// SSE shaping
// ---------------------------------------------------------------------------

/// One Responses-API event block: an `event:` line plus the `data:` payload,
/// as the real stream frames it.
fn event(kind: &str, payload: serde_json::Value) -> String {
    format!("event: {kind}\ndata: {payload}\n\n")
}

fn delta_event(text: &str) -> String {
    event(
        "response.output_text.delta",
        serde_json::json!({
            "type": "response.output_text.delta",
            "item_id": "msg_1",
            "output_index": 0,
            "content_index": 0,
            "delta": text,
        }),
    )
}

fn completed_event(input_tokens: u32, output_tokens: u32) -> String {
    event(
        "response.completed",
        serde_json::json!({
            "type": "response.completed",
            "response": {
                "id": "resp_1",
                "status": "completed",
                "usage": {
                    "input_tokens": input_tokens,
                    "input_tokens_details": {"cached_tokens": 0},
                    "output_tokens": output_tokens,
                    "output_tokens_details": {"reasoning_tokens": 0},
                    "total_tokens": input_tokens + output_tokens,
                },
            },
        }),
    )
}

fn failed_event(code: &str) -> String {
    event(
        "response.failed",
        serde_json::json!({
            "type": "response.failed",
            "response": {
                "id": "resp_1",
                "status": "failed",
                "error": {"code": code, "message": "plan limit"}
            },
        }),
    )
}

fn incomplete_event(reason: &str) -> String {
    event(
        "response.incomplete",
        serde_json::json!({
            "type": "response.incomplete",
            "response": {
                "id": "resp_1",
                "status": "incomplete",
                "incomplete_details": {"reason": reason}
            },
        }),
    )
}

fn error_event(message: &str) -> String {
    event(
        "error",
        serde_json::json!({"type": "error", "code": "server_error", "message": message}),
    )
}

/// Split `text` into `n` roughly-equal pieces for delta streaming.
fn split_pieces(text: &str, n: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut pieces = Vec::new();
    let mut at = 0;
    for i in 0..n {
        let end = if i + 1 == n {
            chars.len()
        } else {
            chars.len() * (i + 1) / n
        };
        pieces.push(chars[at..end].iter().collect());
        at = end;
    }
    pieces
}

/// A complete stream spelling `text` across `pieces` deltas, then usage.
fn completed_stream(text: &str, pieces: usize) -> String {
    let mut sse = String::new();
    for piece in split_pieces(text, pieces) {
        sse.push_str(&delta_event(&piece));
    }
    sse.push_str(&completed_event(10, 5));
    sse
}

fn sse_response(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
}

async fn mount_responses(server: &MockServer, response: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path("/responses"))
        .respond_with(response)
        .mount(server)
        .await;
}

async fn drain(
    mut rx: tokio::sync::mpsc::Receiver<WriterEvent>,
) -> (Vec<String>, Option<WriterEvent>) {
    let mut chunks = Vec::new();
    while let Some(stream_event) = rx.recv().await {
        match stream_event {
            WriterEvent::Chunk { text } => chunks.push(text),
            done @ WriterEvent::Done { .. } => return (chunks, Some(done)),
            WriterEvent::Error { .. } => {}
        }
    }
    (chunks, None)
}

fn expected_usage() -> TokenUsage {
    TokenUsage {
        prompt_tokens: 10,
        completion_tokens: 5,
        total_tokens: 15,
    }
}

// ---------------------------------------------------------------------------
// Request envelope
// ---------------------------------------------------------------------------

#[tokio::test]
async fn request_body_moves_system_messages_to_instructions_and_omits_rejected_fields() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(sse_response(completed_stream(VALID_TURN, 4)))
        .mount(&server)
        .await;

    let mut request = turn_request();
    request.messages = vec![
        chat("system", "first contract"),
        chat("user", "hello"),
        chat("assistant", "earlier answer"),
        chat("system", "second contract"),
        chat("tool", "dropped"),
        chat("user", "go on"),
    ];
    test_provider(cfg_for(&server))
        .generate_turn(request, CancellationToken::new())
        .await
        .expect("ok");

    let requests = server.received_requests().await.expect("recorded");
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0]
            .headers
            .get("authorization")
            .expect("bearer header")
            .to_str()
            .expect("utf-8 header"),
        "Bearer test-token"
    );
    let body: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("JSON body");
    assert_eq!(body["model"], "gpt-test");
    assert_eq!(body["instructions"], "first contract\n\nsecond contract");
    assert_eq!(
        body["input"],
        serde_json::json!([
            {"role": "user", "content": "hello"},
            {"role": "assistant", "content": "earlier answer"},
            {"role": "user", "content": "go on"},
        ]),
        "system and unknown roles never reach `input`; relative order is kept"
    );
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], true);
    for key in [
        "temperature",
        "top_p",
        "max_output_tokens",
        "max_tokens",
        "background",
        "conversation",
        "metadata",
        "moderation",
        "prompt",
        "prompt_cache_retention",
        "safety_identifier",
        "top_logprobs",
        "truncation",
        "user",
        "previous_response_id",
        "max_tool_calls",
        "multi_agent",
        "stream_options",
        "text",
    ] {
        assert!(body.get(key).is_none(), "`{key}` must be omitted: {body}");
    }
    assert_eq!(
        body.as_object().expect("object").len(),
        5,
        "only model/instructions/input/store/stream travel: {body}"
    );
}

#[tokio::test]
async fn identity_and_capabilities_follow_the_route() {
    let server = MockServer::start().await;
    let provider = test_provider(cfg_for(&server));
    assert_eq!(provider.id(), "openai-responses");
    assert_eq!(provider.model_name(), "gpt-test");
    assert_eq!(
        provider.capabilities(),
        ProviderCapabilities {
            supports_structured_output: true,
            supports_director: true,
            supports_streaming: true,
            supports_translation: true,
        }
    );
}

#[tokio::test]
async fn base_url_trailing_slash_is_trimmed_and_plain_http_requires_loopback() {
    let server = MockServer::start().await;
    mount_responses(&server, sse_response(completed_stream(VALID_TURN, 3))).await;

    let mut config = cfg_for(&server);
    config.base_url = format!("{}/", server.uri());
    test_provider(config.clone())
        .generate_turn(turn_request(), CancellationToken::new())
        .await
        .expect("trimmed base_url reaches the mock");
    let requests = server.received_requests().await.expect("recorded");
    assert_eq!(requests[0].url.path(), "/responses");

    config.base_url = "http://example.com/v1".to_string();
    assert!(
        ResponsesApiProvider::new(config.clone(), Arc::new(StaticToken("t"))).is_err(),
        "plain http beyond loopback must be rejected"
    );
    for accepted in [
        "https://example.com/v1",
        "http://localhost:8080",
        "http://[::1]:8080",
    ] {
        config.base_url = accepted.to_string();
        assert!(
            ResponsesApiProvider::new(config.clone(), Arc::new(StaticToken("t"))).is_ok(),
            "{accepted} must be accepted without touching the network"
        );
    }
}

// ---------------------------------------------------------------------------
// Streaming
// ---------------------------------------------------------------------------

#[tokio::test]
async fn write_stream_forwards_each_delta_and_reports_usage_on_done() {
    let server = MockServer::start().await;
    let sse = format!(
        "{}{}{}{}",
        delta_event("비가"),
        delta_event(" 그쳤다"),
        delta_event("."),
        completed_event(10, 5)
    );
    mount_responses(&server, sse_response(sse)).await;

    let (tx, rx) = tokio::sync::mpsc::channel::<WriterEvent>(16);
    let finish = test_provider(cfg_for(&server))
        .write_stream(writer_request(), tx, CancellationToken::new())
        .await
        .expect("ok");

    assert_eq!(finish.generation_id, Uuid::nil());
    assert_eq!(finish.full_text, "비가 그쳤다.");
    assert_eq!(finish.finish_reason.as_deref(), Some("stop"));
    assert_eq!(finish.usage, Some(expected_usage()));

    let (chunks, done) = drain(rx).await;
    assert_eq!(chunks, ["비가", " 그쳤다", "."]);
    assert_eq!(
        done,
        Some(WriterEvent::Done {
            usage: Some(expected_usage()),
            finish_reason: Some("stop".to_string()),
        })
    );
}

#[tokio::test]
async fn turn_stream_surfaces_only_narration_and_commits_the_strict_parse() {
    // Lifecycle events interleave with the deltas and must be ignored; a
    // proxy that appends `[DONE]` after `response.completed` must not break
    // the stream either.
    let mut sse = event(
        "response.created",
        serde_json::json!({"type": "response.created", "response": {"id": "resp_1"}}),
    );
    for piece in split_pieces(VALID_TURN, 7) {
        sse.push_str(&delta_event(&piece));
    }
    sse.push_str(&event(
        "response.output_item.done",
        serde_json::json!({"type": "response.output_item.done", "item": {"id": "msg_1"}}),
    ));
    sse.push_str(&completed_event(10, 5));
    sse.push_str("data: [DONE]\n\n");

    let server = MockServer::start().await;
    mount_responses(&server, sse_response(sse)).await;

    let (tx, rx) = tokio::sync::mpsc::channel::<WriterEvent>(64);
    let draft = test_provider(cfg_for(&server))
        .generate_turn_stream(turn_request(), tx, CancellationToken::new())
        .await
        .expect("ok");

    assert_eq!(draft.narration, NARRATION);
    assert_eq!(draft.choices.len(), 1);
    assert_eq!(draft.usage, Some(expected_usage()));

    let (chunks, done) = drain(rx).await;
    let surfaced = chunks.concat();
    assert_eq!(surfaced, NARRATION);
    for token in ["{\"", "\"choices\"", "\"narration\"", "state_patch"] {
        assert!(
            !surfaced.contains(token),
            "JSON token {token} leaked into the narration stream: {surfaced:?}"
        );
    }
    assert_eq!(
        done,
        Some(WriterEvent::Done {
            usage: Some(expected_usage()),
            finish_reason: Some("stop".to_string()),
        })
    );
}

// ---------------------------------------------------------------------------
// Terminal stream events
// ---------------------------------------------------------------------------

#[tokio::test]
async fn response_failed_surfaces_as_unavailable_with_the_plan_code() {
    for code in [
        "subscription_sharing_usage_limit_exceeded",
        "subscription_sharing_usage_unavailable",
    ] {
        let server = MockServer::start().await;
        let sse = format!("{}{}", delta_event("partial"), failed_event(code));
        mount_responses(&server, sse_response(sse)).await;

        let (tx, _rx) = tokio::sync::mpsc::channel::<WriterEvent>(16);
        let error = test_provider(cfg_for(&server))
            .write_stream(writer_request(), tx, CancellationToken::new())
            .await
            .expect_err("a failed response must error");
        assert_eq!(
            error,
            ProviderError::Unavailable(format!("response.failed:{code}"))
        );
        assert_eq!(
            server.received_requests().await.expect("recorded").len(),
            1,
            "response.failed is terminal, not transient"
        );
    }
}

#[tokio::test]
async fn response_incomplete_and_error_events_are_protocol_errors() {
    for (body, expected) in [
        (
            incomplete_event("max_output_tokens"),
            "response.incomplete:max_output_tokens",
        ),
        (error_event("upstream exploded"), "upstream exploded"),
    ] {
        let server = MockServer::start().await;
        let sse = format!("{}{body}", delta_event("partial"));
        mount_responses(&server, sse_response(sse)).await;

        let (tx, _rx) = tokio::sync::mpsc::channel::<WriterEvent>(16);
        let error = test_provider(cfg_for(&server))
            .write_stream(writer_request(), tx, CancellationToken::new())
            .await
            .expect_err("terminal error event must error");
        assert_eq!(error, ProviderError::Protocol(expected.to_string()));
    }
}

#[tokio::test]
async fn stream_ending_without_response_completed_is_a_protocol_error() {
    // A plain body end and a bare `[DONE]` sentinel both lack the terminal
    // event the route promises.
    for tail in ["", "data: [DONE]\n\n"] {
        let server = MockServer::start().await;
        let sse = format!("{}{tail}", delta_event("partial"));
        mount_responses(&server, sse_response(sse)).await;

        let (tx, rx) = tokio::sync::mpsc::channel::<WriterEvent>(16);
        let error = test_provider(cfg_for(&server))
            .write_stream(writer_request(), tx, CancellationToken::new())
            .await
            .expect_err("truncated stream must error");
        assert_eq!(
            error,
            ProviderError::Protocol("stream ended without response.completed".to_string())
        );
        assert!(
            drain(rx).await.1.is_none(),
            "no Done may be emitted for an unterminated stream"
        );
    }
}

// ---------------------------------------------------------------------------
// Auth
// ---------------------------------------------------------------------------

#[tokio::test]
async fn unauthorized_refreshes_the_token_once_and_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .and(header("authorization", "Bearer old"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .and(header("authorization", "Bearer new"))
        .respond_with(sse_response(completed_stream(VALID_TURN, 3)))
        .mount(&server)
        .await;

    let tokens = Arc::new(RotatingToken {
        tokens: vec!["old", "new"],
        calls: AtomicUsize::new(0),
    });
    let provider = ResponsesApiProvider::new(cfg_for(&server), tokens.clone()).expect("provider");
    let draft = provider
        .generate_turn(turn_request(), CancellationToken::new())
        .await
        .expect("the refreshed token is accepted");

    assert_eq!(draft.narration, NARRATION);
    assert_eq!(tokens.calls.load(Ordering::SeqCst), 2);
    assert_eq!(server.received_requests().await.expect("recorded").len(), 2);
}

#[tokio::test]
async fn second_unauthorized_is_not_retried() {
    let server = MockServer::start().await;
    mount_responses(&server, ResponseTemplate::new(401)).await;

    let provider = ResponsesApiProvider::new(cfg_for(&server), Arc::new(StaticToken("stale")))
        .expect("provider");
    let (tx, _rx) = tokio::sync::mpsc::channel::<WriterEvent>(16);
    let error = provider
        .write_stream(writer_request(), tx, CancellationToken::new())
        .await
        .expect_err("persistent 401 must error");

    assert_eq!(
        error,
        ProviderError::Unavailable("unauthorized".to_string())
    );
    assert_eq!(
        server.received_requests().await.expect("recorded").len(),
        2,
        "the original request plus exactly one refresh retry"
    );
}

// ---------------------------------------------------------------------------
// Structured output
// ---------------------------------------------------------------------------

#[tokio::test]
async fn schema_rejected_with_400_is_retried_once_without_text() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .and(body_string_contains("\"json_schema\""))
        .respond_with(ResponseTemplate::new(400))
        .with_priority(1)
        .mount(&server)
        .await;
    mount_responses(&server, sse_response(completed_stream(VALID_TURN, 3))).await;

    let provider = test_provider(cfg_for(&server));
    assert!(provider.capabilities().supports_structured_output);
    let mut request = turn_request();
    request.json_schema = Some(schema());
    let draft = provider
        .generate_turn(request, CancellationToken::new())
        .await
        .expect("the schema-free retry succeeds");
    assert_eq!(draft.narration, NARRATION);

    let requests = server.received_requests().await.expect("recorded");
    assert_eq!(requests.len(), 2, "exactly one schema-free retry");
    let first: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("JSON body");
    let second: serde_json::Value = serde_json::from_slice(&requests[1].body).expect("JSON body");
    assert_eq!(
        first["text"],
        serde_json::json!({
            "format": {
                "type": "json_schema",
                "name": "story_turn",
                "schema": schema(),
                "strict": false,
            }
        })
    );
    assert!(second.get("text").is_none(), "{second}");
    for key in ["model", "instructions", "input", "store", "stream"] {
        assert_eq!(
            second[key], first[key],
            "`{key}` must be unchanged by the fallback"
        );
    }
    assert!(
        !provider.capabilities().supports_structured_output,
        "structured output stays off for the session after the fallback"
    );
}

#[tokio::test]
async fn other_client_errors_are_not_retried() {
    let server = MockServer::start().await;
    mount_responses(&server, ResponseTemplate::new(404)).await;

    let (tx, _rx) = tokio::sync::mpsc::channel::<WriterEvent>(16);
    let error = test_provider(cfg_for(&server))
        .write_stream(writer_request(), tx, CancellationToken::new())
        .await
        .expect_err("4xx must error");
    assert_eq!(error, ProviderError::Protocol("HTTP 404".to_string()));
    assert_eq!(
        server.received_requests().await.expect("recorded").len(),
        1,
        "4xx MUST NOT be retried"
    );
}

#[tokio::test]
async fn schema_free_400_is_not_retried() {
    let server = MockServer::start().await;
    mount_responses(&server, ResponseTemplate::new(400)).await;

    let provider = test_provider(cfg_for(&server));
    let error = provider
        .generate_turn(turn_request(), CancellationToken::new())
        .await
        .expect_err("400 without a schema is a plain client error");
    assert_eq!(error, ProviderError::Protocol("HTTP 400".to_string()));
    assert_eq!(server.received_requests().await.expect("recorded").len(), 1);
    assert!(
        provider.capabilities().supports_structured_output,
        "an unrelated 400 must not demote the session"
    );
}

// ---------------------------------------------------------------------------
// Models + health
// ---------------------------------------------------------------------------

#[tokio::test]
async fn model_listing_keeps_list_visible_slugs_in_server_order() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "models": [
                {"slug": "gpt-hidden", "display_name": "Hidden", "visibility": "hidden"},
                {"slug": "gpt-a", "display_name": "A", "visibility": "list"},
                {"slug": "gpt-b", "display_name": "B", "visibility": "list"},
                {"slug": "gpt-c", "display_name": "C", "visibility": "private"},
                {"slug": "  ", "display_name": "Blank", "visibility": "list"}
            ]
        })))
        .mount(&server)
        .await;

    let provider = test_provider(cfg_for(&server));
    assert_eq!(
        provider.list_models().await.expect("model list"),
        ["gpt-a", "gpt-b"]
    );

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    let provider = test_provider(cfg_for(&server));
    assert_eq!(
        provider.list_models().await.expect_err("401 must fail"),
        ProviderError::Unavailable("unauthorized".to_string())
    );
}

#[tokio::test]
async fn health_maps_the_models_status_to_provider_health() {
    for (status, expected) in [
        (200, ProviderHealth::Ready),
        (204, ProviderHealth::Ready),
        (401, ProviderHealth::Misconfigured),
        (403, ProviderHealth::Misconfigured),
        (500, ProviderHealth::Degraded),
        (503, ProviderHealth::Degraded),
        (404, ProviderHealth::Unavailable),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/models"))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
        assert_eq!(
            test_provider(cfg_for(&server))
                .health()
                .await
                .expect("health"),
            expected,
            "HTTP {status}"
        );
    }

    // Claim a free port, then release it so connection attempts are refused.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let config = ResponsesConfig {
        base_url: format!("http://127.0.0.1:{port}"),
        connect_timeout_ms: 500,
        ..ResponsesConfig::default()
    };
    assert_eq!(
        test_provider(config).health().await.expect("health"),
        ProviderHealth::Unavailable
    );
}

// ---------------------------------------------------------------------------
// Retry budget, timeout, cancellation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn server_error_is_retried_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/responses"))
        .respond_with(ResponseTemplate::new(500))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    mount_responses(&server, sse_response(completed_stream(VALID_TURN, 3))).await;

    let draft = test_provider(cfg_for(&server))
        .generate_turn(turn_request(), CancellationToken::new())
        .await
        .expect("retried then succeeded");
    assert_eq!(draft.narration, NARRATION);
    assert_eq!(
        server.received_requests().await.expect("recorded").len(),
        2,
        "5xx is retried once"
    );
}

#[tokio::test]
async fn server_error_exhausts_the_budget_then_surfaces() {
    let server = MockServer::start().await;
    mount_responses(&server, ResponseTemplate::new(503)).await;

    let mut config = cfg_for(&server);
    config.max_retries = 1;
    let error = test_provider(config)
        .generate_turn(turn_request(), CancellationToken::new())
        .await
        .expect_err("persistent 5xx must error");
    assert_eq!(error, ProviderError::Protocol("HTTP 503".to_string()));
    assert_eq!(
        server.received_requests().await.expect("recorded").len(),
        2,
        "the original attempt plus max_retries"
    );
}

#[tokio::test]
async fn request_timeout_surfaces_as_timeout_without_retry_when_budget_is_zero() {
    let server = MockServer::start().await;
    mount_responses(
        &server,
        sse_response(completed_stream(VALID_TURN, 3)).set_delay(Duration::from_secs(5)),
    )
    .await;

    let mut config = cfg_for(&server);
    config.request_timeout_ms = 300;
    config.max_retries = 0;
    let (tx, _rx) = tokio::sync::mpsc::channel::<WriterEvent>(16);
    let error = test_provider(config)
        .write_stream(writer_request(), tx, CancellationToken::new())
        .await
        .expect_err("a stalled response must time out");
    assert_eq!(error, ProviderError::Timeout { ms: 300 });
    assert_eq!(server.received_requests().await.expect("recorded").len(), 1);
}

#[tokio::test]
async fn timeout_is_retried_within_budget() {
    let server = MockServer::start().await;
    mount_responses(
        &server,
        sse_response(completed_stream(VALID_TURN, 3)).set_delay(Duration::from_secs(5)),
    )
    .await;

    let mut config = cfg_for(&server);
    config.request_timeout_ms = 200;
    config.max_retries = 1;
    let error = test_provider(config)
        .generate_turn(turn_request(), CancellationToken::new())
        .await
        .expect_err("every attempt stalls");
    assert_eq!(error, ProviderError::Timeout { ms: 200 });
    assert_eq!(
        server.received_requests().await.expect("recorded").len(),
        2,
        "timeouts consume the retry budget like 5xx"
    );
}

#[tokio::test]
async fn cancel_mid_stream_returns_cancelled_and_keeps_the_surfaced_chunk() {
    // Capacity 1 and an undrained receiver: the first chunk is accepted, the
    // second send blocks on backpressure, and the token must unblock it.
    let server = MockServer::start().await;
    let sse = format!(
        "{}{}{}{}",
        delta_event("one"),
        delta_event("two"),
        delta_event("three"),
        completed_event(3, 3)
    );
    mount_responses(&server, sse_response(sse)).await;

    let (tx, mut rx) = tokio::sync::mpsc::channel::<WriterEvent>(1);
    let cancel = CancellationToken::new();
    let cancel_in_task = cancel.clone();
    let handle = tokio::spawn(async move {
        test_provider(cfg_for(&server))
            .write_stream(writer_request(), tx, cancel_in_task)
            .await
    });

    tokio::time::sleep(Duration::from_millis(150)).await;
    cancel.cancel();

    let result = tokio::time::timeout(Duration::from_secs(2), handle)
        .await
        .expect("cancel must unblock the stream")
        .expect("join");
    assert_eq!(result, Err(ProviderError::Cancelled));
    assert_eq!(
        rx.try_recv(),
        Ok(WriterEvent::Chunk {
            text: "one".to_string()
        }),
        "the chunk accepted before the cancel stays surfaced"
    );
    assert!(
        rx.try_recv().is_err(),
        "no further chunk or Done after cancel"
    );
}

#[tokio::test]
async fn pre_cancelled_token_returns_cancelled_without_sending() {
    let server = MockServer::start().await;
    mount_responses(&server, sse_response(completed_stream(VALID_TURN, 3))).await;

    let cancel = CancellationToken::new();
    cancel.cancel();
    let error = test_provider(cfg_for(&server))
        .generate_turn(turn_request(), cancel)
        .await
        .expect_err("a pre-cancelled turn must not run");
    assert_eq!(error, ProviderError::Cancelled);
    assert!(
        server
            .received_requests()
            .await
            .expect("recorded")
            .is_empty()
    );
}

// ---------------------------------------------------------------------------
// Director + translation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn direct_parses_the_plan_from_the_streamed_text() {
    let server = MockServer::start().await;
    let sse = completed_stream(&format!("```json\n{VALID_PLAN}\n```"), 5);
    mount_responses(&server, sse_response(sse)).await;

    let mut request = director_request();
    request.json_schema = Some(serde_json::json!({"type": "object"}));
    let plan = test_provider(cfg_for(&server))
        .direct(request, CancellationToken::new())
        .await
        .expect("ok");
    assert_eq!(plan.scene_goal, "비가 그친 카페에서 재회");
    assert_eq!(plan.choices.len(), 1);
    assert_eq!(plan.choices[0].id, "c1");

    let body: serde_json::Value =
        serde_json::from_slice(&server.received_requests().await.expect("recorded")[0].body)
            .expect("JSON body");
    assert_eq!(body["text"]["format"]["name"], "director_plan");
    assert_eq!(body["instructions"], "plan");
    assert_eq!(body["input"], serde_json::json!([]));
}

#[tokio::test]
async fn direct_malformed_plan_is_invalid_generation() {
    let server = MockServer::start().await;
    mount_responses(&server, sse_response(completed_stream("not a plan", 2))).await;

    let error = test_provider(cfg_for(&server))
        .direct(director_request(), CancellationToken::new())
        .await
        .expect_err("prose is not a plan");
    assert!(
        matches!(error, ProviderError::InvalidGeneration(_)),
        "expected InvalidGeneration, got {error:?}"
    );
}

#[tokio::test]
async fn translate_streams_plain_text_on_the_translation_model() {
    let server = MockServer::start().await;
    let sse = format!(
        "{}{}{}",
        delta_event("안녕"),
        delta_event("하세요"),
        completed_event(3, 2)
    );
    mount_responses(&server, sse_response(sse)).await;

    let mut config = cfg_for(&server);
    config.translation_model = Some("gpt-mini".to_string());
    let provider = test_provider(config);

    let result = provider
        .translate(translation_request(), CancellationToken::new())
        .await
        .expect("ok");
    assert_eq!(result.text, "안녕하세요");
    let usage = result.usage.expect("usage");
    assert_eq!(
        (
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.total_tokens
        ),
        (3, 2, 5)
    );

    let (tx, rx) = tokio::sync::mpsc::channel::<WriterEvent>(16);
    let streamed = provider
        .translate_stream(translation_request(), tx, CancellationToken::new())
        .await
        .expect("ok");
    assert_eq!(streamed.text, "안녕하세요");
    assert_eq!(streamed.usage, Some(usage.clone()));
    let (chunks, done) = drain(rx).await;
    assert_eq!(chunks, ["안녕", "하세요"]);
    assert_eq!(
        done,
        Some(WriterEvent::Done {
            usage: Some(usage),
            finish_reason: Some("stop".to_string()),
        })
    );

    for request in server.received_requests().await.expect("recorded") {
        let body: serde_json::Value = serde_json::from_slice(&request.body).expect("JSON body");
        assert_eq!(body["model"], "gpt-mini");
        assert!(
            body.get("text").is_none(),
            "translation is never schema-constrained"
        );
        assert_eq!(body["instructions"], "translate to Korean");
    }
}

#[tokio::test]
async fn translation_falls_back_to_the_primary_model_when_unset() {
    let server = MockServer::start().await;
    mount_responses(&server, sse_response(completed_stream("비가 왔다.", 2))).await;

    for translation_model in [None, Some("   ".to_string())] {
        let mut config = cfg_for(&server);
        config.translation_model = translation_model;
        test_provider(config)
            .translate(translation_request(), CancellationToken::new())
            .await
            .expect("ok");
    }
    for request in server.received_requests().await.expect("recorded") {
        let body: serde_json::Value = serde_json::from_slice(&request.body).expect("JSON body");
        assert_eq!(body["model"], "gpt-test");
    }
}

#[tokio::test]
async fn empty_translation_is_a_protocol_error() {
    let server = MockServer::start().await;
    mount_responses(&server, sse_response(completed_event(1, 0))).await;

    let error = test_provider(cfg_for(&server))
        .translate(translation_request(), CancellationToken::new())
        .await
        .expect_err("no text was produced");
    assert_eq!(
        error,
        ProviderError::Protocol("empty translation response".to_string())
    );
}
