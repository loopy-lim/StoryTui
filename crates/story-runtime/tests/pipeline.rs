use std::path::Path;
use story_core::engine::{EngineState, reduce};
use story_core::engine_cmd::{EngineCommand, EngineEffect};
use story_model::{TranslationRequest, TranslationResult, WriterEvent, uuid::Uuid};
use story_persistence::PackLoader;
use story_provider::{BuiltinStoryProvider, MockProvider, MockResponse, builtin_provider_config};
use story_runtime::{Stage, StageModels, pump_writer_events, run_stage};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn director_then_writer_only_commits_the_final_result() {
    let pack = PackLoader::load(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stories/rainy-reunion"),
    )
    .unwrap();
    let provider = BuiltinStoryProvider::new(builtin_provider_config());
    let mut state = EngineState::initial(&pack);
    state.use_director_writer = true;
    let opening = reduce(&state, EngineCommand::StartNewGame, &pack).unwrap();
    let (id, request) = opening
        .effects
        .into_iter()
        .find_map(|effect| match effect {
            EngineEffect::RequestDirector {
                generation_id,
                request,
            } => Some((generation_id, request)),
            _ => None,
        })
        .unwrap();
    let models = StageModels {
        director: " test-director ".into(),
        writer: "test-writer".into(),
        ..Default::default()
    };
    let mut director = Stage::Director(request);
    models.apply(&mut director, false);
    assert!(matches!(&director, Stage::Director(request) if request.model == "test-director"));
    let (sink, _events) = mpsc::channel(1);
    let plan = run_stage(
        &provider,
        id,
        director,
        true,
        sink,
        CancellationToken::new(),
    )
    .await;
    let planned = reduce(&opening.state, plan, &pack).unwrap();
    assert!(planned.state.game.history.is_empty());
    let writer = planned
        .effects
        .into_iter()
        .find_map(|effect| match effect {
            EngineEffect::RequestWriter {
                generation_id,
                request,
            } if generation_id == id => Some(request),
            _ => None,
        })
        .unwrap();
    let mut writer = Stage::Writer(writer);
    models.apply(&mut writer, false);
    assert!(matches!(&writer, Stage::Writer(request) if request.model == "test-writer"));
    let (sink, events) = mpsc::channel(1);
    let mut preview = String::new();
    let finish = pump_writer_events(
        events,
        run_stage(&provider, id, writer, true, sink, CancellationToken::new()),
        |text| preview.push_str(&text),
    )
    .await;
    let EngineCommand::AcceptWriterFinish { finish: ref result } = finish else {
        panic!("missing writer result")
    };
    assert!(!preview.is_empty());
    assert_eq!(preview, result.full_text);
    let cancelled = reduce(
        &planned.state,
        EngineCommand::CancelGeneration { generation_id: id },
        &pack,
    )
    .unwrap();
    let late = reduce(&cancelled.state, finish.clone(), &pack).unwrap();
    assert!(late.state.game.history.is_empty());
    let committed = reduce(&planned.state, finish, &pack).unwrap();
    assert_eq!(committed.state.game.history.len(), 1);
    assert!(committed.state.pending.is_none());
}

#[tokio::test]
async fn translation_success_failure_and_cancellation_are_distinct() {
    let provider = MockProvider::new("offline").with_translation(TranslationResult {
        text: "비가 그쳤다.".into(),
        usage: None,
    });
    let id = Uuid::nil();
    let run = |cancel| {
        let (sink, _) = mpsc::channel(1);
        run_stage(
            &provider,
            id,
            Stage::Translation(TranslationRequest {
                messages: vec![],
                max_tokens: 32,
            }),
            true,
            sink,
            cancel,
        )
    };
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        run(cancelled).await,
        EngineCommand::CancelGeneration { .. }
    ));
    assert!(
        matches!(run(CancellationToken::new()).await, EngineCommand::AcceptTranslation { generation_id, text } if generation_id == id && text == "비가 그쳤다.")
    );
    assert!(
        matches!(run(CancellationToken::new()).await, EngineCommand::TranslationFailed { generation_id, .. } if generation_id == id)
    );
}

fn opening_request() -> (story_model::uuid::Uuid, story_model::TurnRequest) {
    let pack = PackLoader::load(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stories/rainy-reunion"),
    )
    .unwrap();
    let opening = reduce(
        &EngineState::initial(&pack),
        EngineCommand::StartNewGame,
        &pack,
    )
    .unwrap();
    let (id, request) = opening
        .effects
        .into_iter()
        .find_map(|effect| match effect {
            EngineEffect::RequestGeneration {
                generation_id,
                request,
            } => Some((generation_id, request)),
            _ => None,
        })
        .unwrap();
    (id, request)
}

#[test]
fn single_turn_and_choice_refresh_use_distinct_models() {
    let models = StageModels {
        writer: "writer".into(),
        choice: "helper".into(),
        ..Default::default()
    };
    for (refresh, expected) in [(false, "writer"), (true, "helper")] {
        let mut stage = Stage::Turn(opening_request().1);
        models.apply(&mut stage, refresh);
        assert!(matches!(stage, Stage::Turn(request) if request.model == expected));
    }
}

#[tokio::test]
async fn cancelling_a_pending_call_does_not_report_a_provider_failure() {
    let (id, request) = opening_request();
    let provider = MockProvider::new("offline").with(MockResponse::Timeout { ms: 60_000 });
    let token = CancellationToken::new();
    let (sink, _events) = mpsc::channel(1);
    let call = run_stage(
        &provider,
        id,
        Stage::Turn(request),
        true,
        sink,
        token.clone(),
    );
    tokio::pin!(call);
    tokio::select! {
        biased;
        _ = &mut call => panic!("provider should be pending"),
        _ = std::future::ready(()) => token.cancel(),
    }
    assert!(
        matches!(call.await, EngineCommand::CancelGeneration { generation_id } if generation_id == id)
    );
}

#[tokio::test]
async fn buffered_chunks_are_drained_before_finish() {
    let (sender, events) = mpsc::channel(2);
    let mut preview = String::new();
    let work = async move {
        for word in ["하나", "둘"] {
            sender
                .try_send(WriterEvent::Chunk { text: word.into() })
                .unwrap();
        }
    };
    pump_writer_events(events, work, |text| preview.push_str(&text)).await;
    assert_eq!(preview, "하나둘");
}
