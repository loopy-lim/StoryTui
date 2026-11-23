//! MockProvider contract tests (ST-016).
//!
//! These exercise the transport-level behavior of `MockProvider`:
//! success, latency (`Delayed`), `Timeout`, `Error`, and the critical
//! cancellation contract: cancelling during a `Delayed`/`Late` response MUST
//! return `ProviderError::Cancelled` and the late draft MUST NEVER surface.
//!
//! No network / no reqwest — `MockProvider` is purely in-process (it sleeps
//! against `tokio::time` and selects against a `CancellationToken`).

use std::time::Duration;

use story_model::uuid::Uuid;
use story_model::{
    ChatMessage, GeneratedTurnDraft, ProviderCapabilities, ProviderError, ProviderHealth,
    StatePatch, TokenUsage, TranslationRequest, TranslationResult, TurnRequest, TurnSummary,
    WriterEvent,
};
use story_provider::{LlmProvider, MockProvider, MockResponse};
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn sample_request() -> TurnRequest {
    TurnRequest {
        generation_id: Uuid::nil(),
        messages: vec![ChatMessage {
            role: "user".to_string(),
            content: "hi".to_string(),
        }],
        model: "mock-model".to_string(),
        temperature: 0.5,
        top_p: 1.0,
        top_k: 0,
        max_tokens: 256,
        json_schema: None,
        frequency_penalty: None,
        presence_penalty: None,
    }
}

fn draft_with_marker(marker: &str) -> GeneratedTurnDraft {
    GeneratedTurnDraft {
        generation_id: Uuid::nil(),
        narration: marker.to_string(),
        choices: vec![],
        proposed_patch: StatePatch::default(),
        summary: TurnSummary {
            facts: vec![],
            unresolved: vec![],
            relationship_changes: vec![],
            knowledge_changes: vec![],
            interpretation: None,
            address_form_changes: vec![],
            important_player_actions: vec![],
            source_history_ids: vec![],
        },
        usage: None,
        narration_source_en: None,
    }
}

fn mvp_caps() -> ProviderCapabilities {
    ProviderCapabilities {
        supports_structured_output: false,
        supports_director: false,
        supports_streaming: false,
        supports_translation: false,
    }
}

// ---------------------------------------------------------------------------
// identity / capabilities / health
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mock_id_and_capabilities_reflect_configuration() {
    let p = MockProvider::new("mock-1");
    assert_eq!(p.id(), "mock-1");
    // MVP defaults: all capabilities false.
    assert_eq!(p.capabilities(), mvp_caps());
    assert_eq!(p.health().await, Ok(ProviderHealth::Ready));
}

#[tokio::test]
async fn mock_health_reflects_configured_state() {
    let p = MockProvider::new("mock").with_health(ProviderHealth::Degraded);
    assert_eq!(p.health().await, Ok(ProviderHealth::Degraded));
}

// ---------------------------------------------------------------------------
// success / delay
// ---------------------------------------------------------------------------

#[tokio::test]
async fn draft_response_is_returned_immediately() {
    let expected = draft_with_marker("OK");
    let p = MockProvider::new("mock").with(MockResponse::Draft(expected.clone()));
    let got = p
        .generate_turn(sample_request(), CancellationToken::new())
        .await;
    assert_eq!(got, Ok(expected));
}

#[tokio::test]
async fn delayed_response_succeeds_after_latency() {
    let expected = draft_with_marker("DELAYED-OK");
    let p = MockProvider::new("mock").with(MockResponse::Delayed {
        draft: expected.clone(),
        ms: 20,
    });
    let got = p
        .generate_turn(sample_request(), CancellationToken::new())
        .await;
    assert_eq!(got, Ok(expected));
}

#[tokio::test]
async fn queue_is_drained_in_fifo_order() {
    let p = MockProvider::new("mock")
        .with(MockResponse::Draft(draft_with_marker("a")))
        .with(MockResponse::Draft(draft_with_marker("b")));
    let r1 = p
        .generate_turn(sample_request(), CancellationToken::new())
        .await
        .unwrap();
    let r2 = p
        .generate_turn(sample_request(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(r1.narration, "a");
    assert_eq!(r2.narration, "b");
}

#[tokio::test]
async fn empty_queue_returns_unavailable_error() {
    let p = MockProvider::new("mock");
    let res = p
        .generate_turn(sample_request(), CancellationToken::new())
        .await;
    assert!(matches!(res, Err(ProviderError::Unavailable(_))), "{res:?}");
}

// ---------------------------------------------------------------------------
// timeout / error
// ---------------------------------------------------------------------------

#[tokio::test]
async fn timeout_response_returns_timeout_error() {
    let p = MockProvider::new("mock").with(MockResponse::Timeout { ms: 10 });
    let res = p
        .generate_turn(sample_request(), CancellationToken::new())
        .await;
    assert_eq!(res, Err(ProviderError::Timeout { ms: 10 }));
}

#[tokio::test]
async fn error_response_propagates_verbatim() {
    let err = ProviderError::Protocol("bad envelope".to_string());
    let p = MockProvider::new("mock").with(MockResponse::Error(err.clone()));
    let res = p
        .generate_turn(sample_request(), CancellationToken::new())
        .await;
    assert_eq!(res, Err(err));
}

// ---------------------------------------------------------------------------
// cancellation — the critical contract
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cancel_during_delayed_response_returns_cancelled() {
    let expected = draft_with_marker("SHOULD-STILL-SURFACE-WITHOUT-CANCEL");
    let p = MockProvider::new("mock").with(MockResponse::Delayed {
        draft: expected,
        ms: 200,
    });
    let cancel = CancellationToken::new();

    // Fire cancel shortly after the request starts; generate_turn's internal
    // select! should observe it and return Cancelled.
    let cancel2 = cancel.clone();
    let (res, _) = tokio::join!(p.generate_turn(sample_request(), cancel), async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel2.cancel();
    });

    assert_eq!(res, Err(ProviderError::Cancelled));
}

#[tokio::test]
async fn cancel_during_late_response_returns_cancelled_and_never_surfaces_draft() {
    // The "late" draft completes only after a long delay. When the caller
    // cancels during the wait, the draft MUST be discarded and never returned.
    let late_draft = draft_with_marker("LATE-DRAFT-MUST-NEVER-SURFACE");
    let p = MockProvider::new("mock").with(MockResponse::Late {
        draft: late_draft.clone(),
        ms: 5_000,
    });
    let cancel = CancellationToken::new();

    let cancel2 = cancel.clone();
    let (res, _) = tokio::join!(p.generate_turn(sample_request(), cancel), async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        cancel2.cancel();
    });

    // Hard contract: cancelled, not the draft.
    assert_eq!(res, Err(ProviderError::Cancelled));
    // And defensively: if the result had been Ok, its narration would equal the
    // late marker — this assertion documents what we must never observe.
    if let Ok(d) = res {
        panic!("late draft surfaced after cancel: {:?}", d.narration);
    }
    // Reference `late_draft` so the marker stays meaningful for readers; it is
    // exactly the value that must never be returned.
    assert_eq!(late_draft.narration, "LATE-DRAFT-MUST-NEVER-SURFACE");
}

// ---------------------------------------------------------------------------
// unsupported capability paths (MVP)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn direct_and_write_stream_are_unsupported_in_mvp() {
    let p = MockProvider::new("mock");
    let cancel = CancellationToken::new();
    let director_req = story_model::DirectorRequest {
        generation_id: Uuid::nil(),
        messages: vec![ChatMessage {
            role: "system".to_string(),
            content: "plan".to_string(),
        }],
        model: "mock".to_string(),
        temperature: 0.7,
        top_p: 0.9,
        top_k: 40,
        max_tokens: 1024,
        json_schema: None,
    };
    let direct = p.direct(director_req, cancel.clone()).await;
    assert!(
        matches!(direct, Err(ProviderError::UnsupportedCapability(ref s)) if s == "director"),
        "{direct:?}"
    );

    let writer_req = story_model::WriterRequest {
        generation_id: Uuid::nil(),
        messages: vec![ChatMessage {
            role: "system".to_string(),
            content: "write".to_string(),
        }],
        model: "mock".to_string(),
        temperature: 0.85,
        top_p: 0.92,
        top_k: 40,
        max_tokens: 1800,
        plan_digest: "abcdef".to_string(),
    };
    let (_tx, rx) = tokio::sync::mpsc::channel::<story_model::WriterEvent>(8);
    // We pass a Sender bound to a receiver we never read; the mock ignores it
    // and returns UnsupportedCapability immediately.
    let dummy_tx = {
        let (tx, _rx2) = tokio::sync::mpsc::channel::<story_model::WriterEvent>(8);
        tx
    };
    let _ = rx; // unused receiver; prevents Send-on-closed noise from tx
    let stream = p.write_stream(writer_req, dummy_tx, cancel).await;
    assert!(
        matches!(stream, Err(ProviderError::UnsupportedCapability(ref s)) if s == "streaming"),
        "{stream:?}"
    );
}

// ---------------------------------------------------------------------------
// capability advertised via the trait matches MVP defaults
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mock_advertises_no_structured_output_by_default() {
    let p = MockProvider::new("mock");
    assert!(!p.capabilities().supports_structured_output);
    assert!(!p.capabilities().supports_director);
    assert!(!p.capabilities().supports_streaming);
    assert!(!p.capabilities().supports_translation);
}

// ---------------------------------------------------------------------------
// translation queue (EN-first narration pipeline)
// ---------------------------------------------------------------------------

fn translation_request() -> TranslationRequest {
    TranslationRequest {
        messages: vec![ChatMessage {
            role: "user".to_string(),
            content: "The rain stopped.".to_string(),
        }],
        max_tokens: 512,
    }
}

fn translation_with_marker(marker: &str) -> TranslationResult {
    TranslationResult {
        text: marker.to_string(),
        usage: Some(TokenUsage {
            prompt_tokens: 4,
            completion_tokens: 2,
            total_tokens: 6,
        }),
    }
}

#[tokio::test]
async fn translation_queue_drained_in_fifo_order() {
    let p = MockProvider::new("mock")
        .with_translation(translation_with_marker("비가 그쳤다."))
        .with_translation(translation_with_marker("노란 우산이 멈춰 섰다."));
    let r1 = p
        .translate(translation_request(), CancellationToken::new())
        .await
        .unwrap();
    let r2 = p
        .translate(translation_request(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(r1.text, "비가 그쳤다.");
    assert_eq!(r2.text, "노란 우산이 멈춰 섰다.");
    assert_eq!(r1.usage.expect("usage").total_tokens, 6);
}

#[tokio::test]
async fn empty_translation_queue_is_unsupported_capability() {
    // Default mock: no scripted translations -> the trait-level contract
    // ("this provider does not translate") fires, not a queue-exhausted error.
    let p = MockProvider::new("mock");
    let res = p
        .translate(translation_request(), CancellationToken::new())
        .await;
    assert!(
        matches!(res, Err(ProviderError::UnsupportedCapability(ref s)) if s == "translation"),
        "{res:?}"
    );

    let (tx, _rx) = tokio::sync::mpsc::channel::<WriterEvent>(8);
    let res = p
        .translate_stream(translation_request(), tx, CancellationToken::new())
        .await;
    assert!(
        matches!(res, Err(ProviderError::UnsupportedCapability(ref s)) if s == "translation_streaming"),
        "{res:?}"
    );
}

#[tokio::test]
async fn translation_stream_surfaces_one_chunk_then_done() {
    let p = MockProvider::new("mock").with_translation(translation_with_marker("비가 그쳤다."));
    let (tx, mut rx) = tokio::sync::mpsc::channel::<WriterEvent>(8);
    let result = p
        .translate_stream(translation_request(), tx, CancellationToken::new())
        .await
        .expect("scripted translation");

    assert_eq!(result.text, "비가 그쳤다.");
    let mut chunks = Vec::new();
    let mut done = false;
    while let Some(ev) = rx.recv().await {
        match ev {
            WriterEvent::Chunk { text } => chunks.push(text),
            WriterEvent::Done { .. } => {
                done = true;
                break;
            }
            WriterEvent::Error { .. } => {}
        }
    }
    assert_eq!(chunks, vec!["비가 그쳤다.".to_string()]);
    assert!(done, "a terminal Done event must follow the chunk");
}
