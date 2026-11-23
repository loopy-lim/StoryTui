//! Rainy-reunion 3-turn Mock end-to-end slice (ST-020/021 integration gate).
//!
//! Loads the committed `stories/rainy-reunion` Pack, drives the engine with a
//! [`MockProvider`] through the opening + 3 player turns, and pins the W5
//! invariants against real Pack rules:
//!
//! - turn advances by exactly 1 per accepted generation;
//! - only validated patches commit (affection accumulates; checkpoint restored
//!   on failure);
//! - new choices are presented each turn;
//! - the committed stable state is never corrupted.
//!
//! Plus two control cases: cancel mid-generation restores the checkpoint, and
//! a malformed (rule-violating) draft has its unknown keys dropped+audited by
//! the stage-2 policy while the turn itself commits.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use story_core::engine::{EngineState, reduce};
use story_core::engine_cmd::{EngineCommand, EngineEffect};
use story_model::StoryPack;
use story_model::{
    ChangeDecision, CharacterId, Choice, GeneratedTurnDraft, ProviderCapabilities, ProviderError,
    ProviderHealth, RiskLevel, StatePatch, TranslationRequest, TranslationResult, TurnRequest,
    TurnSummary,
};
use story_persistence::{PackLoader, SaveStore};
use story_provider::{LlmProvider, MockProvider, MockResponse};
use story_tts::{TtsConfig, TtsService};
use story_tui::App;
use tokio::sync::mpsc::{Sender, UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;

const YUNA: &str = "yuna";

fn yuna() -> CharacterId {
    CharacterId(YUNA.to_string())
}

fn rainy_reunion_root() -> PathBuf {
    // CARGO_MANIFEST_DIR is `apps/storytui`; the workspace root is two levels
    // up.
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent() // apps/
        .unwrap()
        .parent() // workspace root
        .unwrap()
        .join("stories")
        .join("rainy-reunion")
}

/// Build a draft whose `affection_delta` for yuna is a small legal delta that
/// passes the W3 validator against rainy-reunion's rules (`-3..=3` per turn,
/// projected stat within `-30..=30`).
fn legal_draft(narration: &str, affection_delta: i16) -> GeneratedTurnDraft {
    let mut patch = StatePatch::default();
    patch.affection_delta.insert(yuna(), affection_delta);
    draft_with_patch(narration, patch)
}

/// Build a draft whose patch references an unknown flag → rejected by the W3
/// validator (`patch_unknown_flag`).
fn malformed_draft(narration: &str) -> GeneratedTurnDraft {
    let mut patch = StatePatch::default();
    patch
        .set_flags
        .insert("__nonexistent_flag__".to_string(), true);
    draft_with_patch(narration, patch)
}

fn draft_with_patch(narration: &str, patch: StatePatch) -> GeneratedTurnDraft {
    GeneratedTurnDraft {
        // The host stamps the echoed generation_id after the provider call;
        // the value here is a placeholder.
        generation_id: story_model::uuid::Uuid::nil(),
        narration: narration.to_string(),
        choices: vec![
            choice("choice-0", "조용히 말을 건넨다", RiskLevel::Low),
            choice("choice-1", "잠시 기다린다", RiskLevel::Safe),
            choice("choice-2", "단도직입적으로 묻는다", RiskLevel::Medium),
        ],
        proposed_patch: patch,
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

fn choice(id: &str, label: &str, risk: RiskLevel) -> Choice {
    Choice {
        id: id.to_string(),
        label: label.to_string(),
        intent: String::new(),
        tone: None,
        target: None,
        risk,
        hidden_requirements: vec![],
        preview: None,
    }
}

/// Pull the RequestGeneration effect from a transition (there is exactly one
/// per StartNewGame / SubmitChoice).
fn request_effect(t: &story_core::engine::Transition) -> &EngineEffect {
    t.effects
        .iter()
        .find(|e| matches!(e, EngineEffect::RequestGeneration { .. }))
        .expect("a RequestGeneration effect was emitted")
}

fn request_generation_id(e: &EngineEffect) -> story_model::uuid::Uuid {
    match e {
        EngineEffect::RequestGeneration { generation_id, .. } => *generation_id,
        _ => panic!("not a RequestGeneration: {e:?}"),
    }
}

fn request_turn_request(e: &EngineEffect) -> story_model::TurnRequest {
    match e {
        EngineEffect::RequestGeneration { request, .. } => request.clone(),
        _ => panic!("not a RequestGeneration: {e:?}"),
    }
}

/// Drive one generation to completion: call the provider, stamp the echoed
/// generation_id (the real provider echoes it from the request on the wire),
/// and feed AcceptGeneration.
async fn drive_generation(
    state: &EngineState,
    req_effect: &EngineEffect,
    provider: &MockProvider,
    pack: &StoryPack,
) -> story_core::engine::Transition {
    let gid = request_generation_id(req_effect);
    let request = request_turn_request(req_effect);
    let cancel = CancellationToken::new();
    let mut draft = provider
        .generate_turn(request, cancel)
        .await
        .expect("mock provider generate_turn");
    draft.generation_id = gid; // echo — real provider does this on the wire
    reduce(
        state,
        EngineCommand::AcceptGeneration {
            draft: Box::new(draft),
        },
        pack,
    )
    .expect("AcceptGeneration")
}

fn load_pack() -> StoryPack {
    let root = rainy_reunion_root();
    assert!(root.is_dir(), "stories/rainy-reunion not found at {root:?}");
    PackLoader::load(&root).unwrap_or_else(|e| panic!("rainy-reunion failed to load: {e}"))
}

fn build_provider_with_drafts(drafts: Vec<GeneratedTurnDraft>) -> MockProvider {
    let mut provider = MockProvider::new("mock-e2e");
    for d in drafts {
        provider = provider.with(MockResponse::Draft(d));
    }
    provider
}

// ---------------------------------------------------------------------------
// happy path: opening + 3 player turns
// ---------------------------------------------------------------------------

#[test]
fn rainy_reunion_initial_state_uses_pack_defaults_and_known_facts() {
    let pack = load_pack();
    let state = EngineState::initial(&pack);
    let yuna_state = state.game.characters.get(&yuna()).expect("yuna state");

    assert_eq!(yuna_state.affection, 0);
    assert_eq!(yuna_state.trust, 0);
    assert_eq!(yuna_state.tension, 8);
    assert_eq!(pack.rules.tension_stat_limits().min, 0);
    assert_eq!(pack.rules.tension_stat_limits().max, 30);
    assert_eq!(state.game.numbers.get("yuna.tension"), Some(&8));
    assert!(
        yuna_state
            .known_facts
            .contains("카페 나무는 두 사람이 대학 시절 자주 오던 곳이다")
    );
}

#[tokio::test]
async fn rainy_reunion_three_turn_happy_path() {
    let pack = load_pack();
    // Opening + 3 follow-up turns = 4 drafts.
    let provider = build_provider_with_drafts(vec![
        legal_draft("오프닝: 유나가 빈 의자를 가리킨다.", 1),
        legal_draft("턴1: 유나가 시선을 내린다.", 1),
        legal_draft("턴2: 유나가 고개를 끄덕인다.", 1),
        legal_draft("턴3: 유나가 말을 잇는다.", 1),
    ]);

    // StartNewGame → opening RequestGeneration.
    let init = EngineState::initial(&pack);
    let start = reduce(&init, EngineCommand::StartNewGame, &pack).expect("start");
    let req = request_effect(&start).clone();
    let mut state = start.state;
    assert!(state.pending.is_some());
    assert_eq!(state.game.turn, 0);

    // Opening accept → turn 1, affection 1.
    let t = drive_generation(&state, &req, &provider, &pack).await;
    state = t.state;
    assert_eq!(state.game.turn, 1, "opening → turn 1");
    assert_eq!(
        state.game.characters.get(&yuna()).unwrap().affection,
        1,
        "opening patch committed"
    );
    assert_eq!(
        state.game.history.len(),
        1,
        "one history entry after opening"
    );
    assert_eq!(
        state.game.history.last().unwrap().choices.len(),
        3,
        "opening offers 3 choices"
    );

    // Three follow-up turns.
    let mut expected_affection = 1i16;
    for turn in 1..=3u32 {
        let before_revision = state.game.revision;
        let before_history = state.game.history.len();

        let submit = reduce(
            &state,
            EngineCommand::SubmitChoice {
                choice_id: "choice-0".to_string(),
            },
            &pack,
        )
        .expect("submit");
        let req = request_effect(&submit).clone();
        state = submit.state;
        assert!(
            state.pending.is_some(),
            "pending set during turn {}",
            turn + 1
        );

        let t = drive_generation(&state, &req, &provider, &pack).await;
        state = t.state;

        expected_affection += 1;
        assert_eq!(state.game.turn, turn + 1, "turn advanced to {}", turn + 1);
        assert_eq!(
            state.game.characters.get(&yuna()).unwrap().affection,
            expected_affection,
            "affection accumulated on turn {}",
            turn + 1
        );
        assert_eq!(
            state.game.history.len(),
            before_history + 1,
            "history grew by exactly one"
        );
        assert_eq!(
            state.game.revision,
            before_revision + 1,
            "revision bumped exactly once"
        );
        assert!(state.pending.is_none(), "pending cleared after accept");
        assert_eq!(
            state.game.history.last().unwrap().choices.len(),
            3,
            "new choices presented"
        );
    }

    // Final: 4 history entries (opening + 3 turns), turn 4, affection 4.
    assert_eq!(state.game.turn, 4);
    assert_eq!(state.game.characters.get(&yuna()).unwrap().affection, 4);
    assert_eq!(state.game.history.len(), 4);
    assert_eq!(
        state.game.last_choice.as_ref().unwrap().choice_id,
        "choice-0"
    );
}

// ---------------------------------------------------------------------------
// cancel mid-generation restores checkpoint
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cancel_mid_generation_restores_checkpoint() {
    let pack = load_pack();
    let provider = build_provider_with_drafts(vec![legal_draft("오프닝.", 1)]);

    let init = EngineState::initial(&pack);
    let start = reduce(&init, EngineCommand::StartNewGame, &pack).expect("start");
    let req = request_effect(&start).clone();
    let mut state = start.state;

    // Get to turn 1 so the checkpoint has real content.
    let t = drive_generation(&state, &req, &provider, &pack).await;
    state = t.state;
    assert_eq!(state.game.turn, 1);

    let checkpoint_snapshot = story_model::serde_json::to_vec(&state.game).unwrap();

    // SubmitChoice → pending with checkpoint = turn-1 state.
    let submit = reduce(
        &state,
        EngineCommand::SubmitChoice {
            choice_id: "choice-0".to_string(),
        },
        &pack,
    )
    .expect("submit");
    let pending_gid = submit.state.pending.as_ref().unwrap().generation_id;
    state = submit.state;
    assert!(state.pending.is_some());

    // Cancel → checkpoint restored.
    let cancel = reduce(
        &state,
        EngineCommand::CancelGeneration {
            generation_id: pending_gid,
        },
        &pack,
    )
    .expect("cancel");
    let restored = story_model::serde_json::to_vec(&cancel.state.game).unwrap();
    assert_eq!(
        restored, checkpoint_snapshot,
        "cancel restored the checkpoint byte-identically"
    );
    assert!(cancel.state.pending.is_none(), "pending cleared");
}

// ---------------------------------------------------------------------------
// malformed draft → unknown keys are dropped+audited, the turn commits
// ---------------------------------------------------------------------------

#[tokio::test]
async fn malformed_draft_drops_unknown_keys_and_commits_the_turn() {
    let pack = load_pack();
    let provider = build_provider_with_drafts(vec![
        legal_draft("오프닝.", 1),
        malformed_draft("이 장면은 버려져야 한다."),
    ]);

    let init = EngineState::initial(&pack);
    let start = reduce(&init, EngineCommand::StartNewGame, &pack).expect("start");
    let req = request_effect(&start).clone();
    let mut state = start.state;

    // Opening accept → turn 1.
    let t = drive_generation(&state, &req, &provider, &pack).await;
    state = t.state;
    assert_eq!(state.game.turn, 1);

    // SubmitChoice → pending.
    let submit = reduce(
        &state,
        EngineCommand::SubmitChoice {
            choice_id: "choice-0".to_string(),
        },
        &pack,
    )
    .expect("submit");
    let req = request_effect(&submit).clone();
    state = submit.state;

    // Drive the (malformed) generation.
    let gid = request_generation_id(&req);
    let request = request_turn_request(&req);
    let cancel = CancellationToken::new();
    let mut draft = provider
        .generate_turn(request, cancel)
        .await
        .expect("mock generate");
    draft.generation_id = gid;

    let t = reduce(
        &state,
        EngineCommand::AcceptGeneration {
            draft: Box::new(draft),
        },
        &pack,
    )
    .expect("failed accept returns a Transition (with error effect)");

    // Stage 2 drops the unknown flag (audited) instead of rejecting the whole
    // generation — one stray key must not discard a full turn.
    assert_eq!(t.state.game.turn, 2);
    assert_eq!(t.state.game.history.len(), 2);
    assert!(t.state.pending.is_none(), "pending cleared on accept");

    // The dropped key never reaches the live flag set.
    assert!(
        !t.state.game.flags.contains_key("__nonexistent_flag__"),
        "unknown flag must not leak into the state"
    );

    // The drop is audited as a Rejected change-log entry…
    assert!(
        t.state.audit_tail.iter().any(|entry| {
            entry.decision == ChangeDecision::Rejected
                && entry.field_path == "state_patch.set_flags.__nonexistent_flag__"
        }),
        "the dropped key is audited: {:?}",
        t.state.audit_tail
    );

    // …and is not a player-facing failure.
    assert!(
        !t.effects
            .iter()
            .any(|e| matches!(e, EngineEffect::ShowRecoverableError(_))),
        "a dropped key must not surface an error"
    );
}

// ---------------------------------------------------------------------------
// EN-first narration pipeline through the REAL host loop (M3): the mock
// scripts English drafts + Korean translations, the session runs
// `host::dispatch` / `host::handle_host_message` exactly like the
// interactive loop, and the committed history is asserted.
// ---------------------------------------------------------------------------

/// `MockProvider` reports an empty model name (the trait default), which the
/// host's model-not-selected guard treats as "first run" and blocks. This
/// thin wrapper keeps every scripted Mock behavior and only reports a model
/// name — the same trick a real provider's config does.
struct NamedMockProvider {
    mock: MockProvider,
    model: &'static str,
    /// One-shot scripted translation failure, drained by the first
    /// `translate` call. `MockProvider`'s translation FIFO only holds
    /// successes, so "fail once, then translate normally" needs this gate
    /// ahead of the queue.
    fail_first_translation: std::sync::Mutex<Option<ProviderError>>,
    /// Call counters pinned by the streaming integration tests.
    turn_stream_calls: std::sync::atomic::AtomicUsize,
    translate_stream_calls: std::sync::atomic::AtomicUsize,
}

impl NamedMockProvider {
    fn new(mock: MockProvider, model: &'static str) -> Self {
        Self {
            mock,
            model,
            fail_first_translation: std::sync::Mutex::new(None),
            turn_stream_calls: std::sync::atomic::AtomicUsize::new(0),
            translate_stream_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn with_fail_first_translation(self, error: ProviderError) -> Self {
        *self
            .fail_first_translation
            .lock()
            .expect("translation gate poisoned") = Some(error);
        self
    }
}

#[async_trait::async_trait]
impl LlmProvider for NamedMockProvider {
    fn id(&self) -> &str {
        self.mock.id()
    }

    fn model_name(&self) -> &str {
        self.model
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.mock.capabilities()
    }

    async fn health(&self) -> Result<ProviderHealth, ProviderError> {
        self.mock.health().await
    }

    async fn generate_turn(
        &self,
        request: TurnRequest,
        cancel: CancellationToken,
    ) -> Result<GeneratedTurnDraft, ProviderError> {
        let generation_id = request.generation_id;
        let mut draft = self.mock.generate_turn(request, cancel).await?;
        // Echo — real providers do this on the wire and reduce_accept matches
        // the ids; scripted drafts carry the nil default (see drive_generation).
        draft.generation_id = generation_id;
        Ok(draft)
    }

    // Deliberately NOT delegated: an EnTranslate session must never stream the
    // English turn (Korean-only display). If the host wrongly took the
    // streaming turn path, this surfaces the marker error instead of silently
    // consuming a scripted draft — the no-error assertions below then fail
    // with the reason in the message.
    async fn generate_turn_stream(
        &self,
        _req: TurnRequest,
        _sink: Sender<story_model::WriterEvent>,
        _cancel: CancellationToken,
    ) -> Result<GeneratedTurnDraft, ProviderError> {
        self.turn_stream_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(ProviderError::Protocol(
            "en-translate turn generation must not stream English prose".to_string(),
        ))
    }

    async fn translate(
        &self,
        request: TranslationRequest,
        cancel: CancellationToken,
    ) -> Result<TranslationResult, ProviderError> {
        if let Some(error) = self
            .fail_first_translation
            .lock()
            .expect("translation gate poisoned")
            .take()
        {
            return Err(error);
        }
        self.mock.translate(request, cancel).await
    }

    async fn translate_stream(
        &self,
        request: TranslationRequest,
        sink: Sender<story_model::WriterEvent>,
        cancel: CancellationToken,
    ) -> Result<TranslationResult, ProviderError> {
        self.translate_stream_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.mock.translate_stream(request, sink, cancel).await
    }
}

struct HostLoop {
    engine: EngineState,
    app: App,
    pack: StoryPack,
    provider: Arc<dyn LlmProvider>,
    config: storytui::config::RuntimeConfig,
    save_store: SaveStore,
    tts: TtsService,
    images: storytui::host::SceneImageStores,
    tx: UnboundedSender<storytui::host::HostMessage>,
    rx: UnboundedReceiver<storytui::host::HostMessage>,
    cancellation: Option<(story_model::uuid::Uuid, CancellationToken)>,
    automation: storytui::host::TurnAutomation,
    _dir: PathBuf,
}

/// An EnTranslate host session over the rainy-reunion pack: streaming turn
/// render enabled, translation advertised, session language set the same way
/// `host::run` does after config load.
async fn en_translate_host_loop(provider: Arc<NamedMockProvider>) -> HostLoop {
    let dir = std::env::temp_dir().join(format!(
        "storytui-mock-e2e-en-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("save dir");

    let pack = load_pack();
    let mut engine = EngineState::initial(&pack);
    engine.narration_language = story_core::NarrationLanguage::EnTranslate;
    let app = App::new(story_core::engine::build_view(&engine, &pack, None, None));

    let mut provider_config = story_provider::ProviderConfig::defaults();
    provider_config.model = "mock-en-model".to_string();
    provider_config.stream_turns = true;
    let config = storytui::config::RuntimeConfig {
        provider: provider_config.clone(),
        providers: vec![provider_config],
        stage_defaults: Default::default(),
        fallback_model: String::new(),
        base_sampling: (0.85, 0.92, 40),
        director_model: None,
        choice_model: None,
        writer_model: None,
        tts: TtsConfig::default(),
        save_dir: dir.clone(),
        player: storytui::config::PlayerProfile::default(),
        use_director_writer: false,
        narration_language: story_core::NarrationLanguage::EnTranslate,
        pack_dir: rainy_reunion_root(),
        source_path: None,
    };

    let (tx, rx) = unbounded_channel();
    HostLoop {
        engine,
        app,
        pack,
        provider,
        config,
        save_store: SaveStore::open(&dir).expect("save store"),
        tts: TtsService::new(TtsConfig::default()),
        images: storytui::host::SceneImageStores::default(),
        tx,
        rx,
        cancellation: None,
        automation: storytui::host::TurnAutomation::default(),
        _dir: dir,
    }
}

impl HostLoop {
    /// Receive and handle provider/engine messages until the engine is idle.
    /// Panics on any surfaced error overlay — the scripted happy paths must
    /// never break the loop.
    async fn settle_until_idle(&mut self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while self.engine.pending.is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for the pending generation to settle"
            );
            let message = match tokio::time::timeout(Duration::from_secs(5), self.rx.recv()).await {
                Ok(Some(message)) => message,
                other => panic!("no provider message arrived: {other:?}"),
            };
            storytui::host::handle_host_message(
                message,
                &mut self.engine,
                &mut self.app,
                &self.pack,
                &self.provider,
                &self.config,
                &self.save_store,
                &self.tts,
                &mut self.images,
                &self.tx,
                &mut self.cancellation,
                &mut self.automation,
            )
            .await
            .expect("handle_host_message");
            assert!(
                self.app.view.error.is_none(),
                "unexpected error overlay: {:?}",
                self.app.view.error
            );
        }
    }

    async fn dispatch(&mut self, command: EngineCommand) {
        storytui::host::dispatch(
            command,
            &mut self.engine,
            &mut self.app,
            &self.pack,
            &self.provider,
            &self.config,
            &self.save_store,
            &self.tts,
            &mut self.images,
            &self.tx,
            &mut self.cancellation,
        )
        .await
        .expect("dispatch");
    }
}

fn translation_caps() -> ProviderCapabilities {
    ProviderCapabilities {
        supports_structured_output: false,
        supports_director: false,
        // Advertised on purpose: with `stream_turns` on, a host bug that
        // streamed the English turn would hit the wrapper's marker error
        // above instead of a scripted draft.
        supports_streaming: true,
        supports_translation: true,
    }
}

#[tokio::test]
async fn en_translate_host_loop_commits_korean_with_english_source() {
    let narration_en = "Yuna watches the rain trace the cafe window, then quietly offers a chair.";
    let narration_ko = "유나가 카페 창문을 따라 흐르는 빗줄기를 바라보다가, 조용히 의자를 내민다.";
    let provider = Arc::new(NamedMockProvider::new(
        MockProvider::new("mock-en-translate")
            .with_capabilities(translation_caps())
            .with(MockResponse::Draft(legal_draft(narration_en, 1)))
            .with_translation(TranslationResult {
                text: narration_ko.to_string(),
                usage: None,
            }),
        "mock-en-model",
    ));
    let mut session = en_translate_host_loop(Arc::clone(&provider)).await;

    session.dispatch(EngineCommand::StartNewGame).await;
    session.settle_until_idle().await;

    // The committed narration is the KOREAN translation; the English draft is
    // preserved as its source — never the other way around.
    let entry = session.engine.game.history.last().expect("committed turn");
    assert_eq!(entry.turn, 1);
    assert_eq!(entry.narration, narration_ko);
    assert_eq!(entry.narration_source_en.as_deref(), Some(narration_en));
    assert!(session.engine.pending.is_none(), "stash cleared");
    assert_eq!(
        session.app.view.status.turn, 1,
        "the published view advanced with the commit"
    );
    // The loading overlay walked through the translation phase (원고 생성 중… →
    // 번역 중…) and is gone once idle.
    assert!(session.app.view.loading.is_none());
}

#[tokio::test]
async fn en_translate_streaming_forwards_korean_chunks_without_streaming_english_turn() {
    let narration_en = "Yuna watches the rain trace the cafe window, then quietly offers a chair.";
    let narration_ko = "유나가 카페 창문을 따라 흐르는 빗줄기를 바라보다가, 조용히 의자를 내민다.";
    let provider = Arc::new(NamedMockProvider::new(
        MockProvider::new("mock-en-translate-stream")
            .with_capabilities(translation_caps())
            .with(MockResponse::Draft(legal_draft(narration_en, 1)))
            .with_translation(TranslationResult {
                text: narration_ko.to_string(),
                usage: None,
            }),
        "mock-en-model",
    ));
    let mut session = en_translate_host_loop(Arc::clone(&provider)).await;

    session.dispatch(EngineCommand::StartNewGame).await;

    let mut observed_chunks = Vec::new();
    let mut rendered_during_translation_stream = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while session.engine.pending.is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for streaming translation loop"
        );
        let message = tokio::time::timeout(Duration::from_secs(5), session.rx.recv())
            .await
            .expect("message timeout")
            .expect("channel open");
        let is_chunk = matches!(message, storytui::host::HostMessage::WriterChunk { .. });
        if let storytui::host::HostMessage::WriterChunk { ref text, .. } = message {
            observed_chunks.push(text.clone());
        }
        storytui::host::handle_host_message(
            message,
            &mut session.engine,
            &mut session.app,
            &session.pack,
            &session.provider,
            &session.config,
            &session.save_store,
            &session.tts,
            &mut session.images,
            &session.tx,
            &mut session.cancellation,
            &mut session.automation,
        )
        .await
        .expect("handle_host_message");
        assert!(
            session.app.view.error.is_none(),
            "unexpected error overlay: {:?}",
            session.app.view.error
        );
        if is_chunk {
            let backend = ratatui::backend::TestBackend::new(80, 24);
            let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
            terminal
                .draw(|frame| session.app.render(frame, frame.area()))
                .expect("render");
            let buf = terminal.backend().buffer();
            let mut text = String::new();
            for y in 0..buf.area.height {
                for x in 0..buf.area.width {
                    text.push_str(buf[(x, y)].symbol());
                }
                text.push('\n');
            }
            rendered_during_translation_stream = text;
        }
    }

    assert_eq!(
        provider
            .turn_stream_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        0,
        "generate_turn_stream must never be called in EnTranslate mode"
    );
    assert_eq!(
        provider
            .translate_stream_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        1,
        "translate_stream must run when stream_turns + supports_streaming are enabled"
    );
    assert_eq!(
        observed_chunks,
        vec![narration_ko.to_string()],
        "Korean WriterChunks must arrive for the translation pass"
    );
    let compact: String = rendered_during_translation_stream
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        compact.contains("유나가카페창문을따라흐르는빗줄기를바라보다가,조용히의자를내민다."),
        "the app's streaming display must render the Korean WriterChunks:\n{rendered_during_translation_stream}"
    );
    assert!(
        !rendered_during_translation_stream.contains("Yuna watches")
            && !compact.contains("Yunawatches"),
        "English draft prose must never reach the streaming display"
    );
}

#[tokio::test]
async fn translation_failure_degrades_to_english_and_the_loop_continues() {
    // Turn 1's translate() fails (one-shot gate + unadvertised capability):
    // the failure must degrade — commit the English narration — rather than
    // break the turn. Turn 2's translation then succeeds from the queue.
    let opening_en = "The cafe hums quietly around two empty cups.";
    let provider = Arc::new(
        NamedMockProvider::new(
            MockProvider::new("mock-en-degraded")
                .with_capabilities(ProviderCapabilities {
                    supports_structured_output: false,
                    supports_director: false,
                    supports_streaming: false,
                    supports_translation: false,
                })
                .with(MockResponse::Draft(legal_draft(opening_en, 1)))
                .with(MockResponse::Draft(legal_draft(
                    "She finally looks up and meets your eyes.",
                    1,
                )))
                .with_translation(TranslationResult {
                    text: "유나가 마침내 고개를 들어 눈을 마주한다.".to_string(),
                    usage: None,
                }),
            "mock-en-model",
        )
        // Turn 1's translation fails once (the capability is not advertised
        // either, mirroring a translator-less provider); the queued Korean
        // result then serves turn 2 to prove the loop recovered.
        .with_fail_first_translation(ProviderError::UnsupportedCapability(
            "translation".to_string(),
        )),
    );
    let mut session = en_translate_host_loop(provider).await;

    session.dispatch(EngineCommand::StartNewGame).await;
    session.settle_until_idle().await;

    // Degraded commit: the English narration landed as-is, nothing hangs, and
    // the degradation is audited instead of surfaced as an error.
    let entry = session.engine.game.history.last().expect("degraded commit");
    assert_eq!(entry.turn, 1);
    assert_eq!(entry.narration, opening_en);
    assert!(entry.narration_source_en.is_none());
    assert!(session.engine.pending.is_none(), "no hang after failure");
    assert_eq!(
        session.app.story_notice(),
        Some(storytui::host::TRANSLATION_DEGRADED_NOTICE),
        "non-blocking Korean notice surfaced on degraded commit"
    );
    assert!(
        session
            .engine
            .audit_tail
            .iter()
            .any(|entry| entry.reason_code.as_deref() == Some("translation_degraded")),
        "the degraded turn is audited: {:?}",
        session.engine.audit_tail
    );

    // The loop keeps playing: the next turn translates normally (the script
    // now queues a Korean result), proving the failure left no stuck state.
    session
        .dispatch(EngineCommand::SubmitChoice {
            choice_id: "choice-0".to_string(),
        })
        .await;
    session.settle_until_idle().await;
    let entry = session
        .engine
        .game
        .history
        .last()
        .expect("turn 2 committed");
    assert_eq!(entry.turn, 2);
    assert_eq!(entry.narration, "유나가 마침내 고개를 들어 눈을 마주한다.");
    assert_eq!(
        entry.narration_source_en.as_deref(),
        Some("She finally looks up and meets your eyes.")
    );
    assert_eq!(
        session.app.story_notice(),
        None,
        "degraded notice clears after the next successful turn"
    );
    assert!(session.app.view.error.is_none(), "the loop never broke");
}
