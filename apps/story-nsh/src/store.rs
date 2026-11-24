//! The app's state and the session driver.
//!
//! The engine and provider live in a non-reactive [`Stored`] slot (they are
//! neither `PartialEq` nor display state); every commit publishes an
//! [`AppViewModel`] and a history list through signals, which is all the UI
//! reads. NSH runs on tokio, so the existing `reqwest`-based provider works
//! unchanged: provider futures run through `background` and results dispatch
//! back on the engine thread.

use std::sync::Arc;

use nsh_core::prelude::*;
use story_core::action_parse::{ParseContext, parse_action};
use story_core::engine::{AUTOSAVE_SLOT, EngineState, build_view, reduce};
use story_core::engine_cmd::{EngineCommand, EngineEffect};
use story_model::{
    DomainErrorView, ProviderError, SAVE_SCHEMA_VERSION, SaveEnvelope, StoryPack, TurnRequest,
    uuid::Uuid,
};
use story_persistence::{CHECKSUM_ALGORITHM, PackLoader, SaveStore, SlotMeta};
use story_provider::LlmProvider;
use tokio_util::sync::CancellationToken;

use crate::dirs::PackMeta;
use crate::nav::{self, Route};
use crate::settings::{self, Settings};

/// One narration block in the reading scroll.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryBlock {
    /// Stable key (history entry id, or `"opening"`).
    pub id: String,
    /// Turn number the narration belongs to.
    pub turn: u32,
    /// What the player did, when this turn came from a free action.
    pub player_text: Option<String>,
    /// Narration prose.
    pub narration: String,
}

/// A running story: everything the deterministic core needs, kept outside
/// the reactive graph.
pub struct Session {
    /// The loaded pack.
    pub pack: Arc<StoryPack>,
    /// The deterministic engine.
    pub engine: EngineState,
    /// The LLM provider (built-in offline or OpenAI-compatible server).
    pub provider: Arc<dyn LlmProvider>,
    /// Save slots.
    pub saves: SaveStore,
    /// Cancellation token of the in-flight generation, if any.
    cancel: Option<CancellationToken>,
}

/// The app store: a `Copy` handle provided as context by the root.
#[derive(Clone, Copy)]
pub struct Store {
    /// Packs found in the stories directory.
    packs: Signal<Vec<PackMeta>>,
    /// True while the library scan runs.
    loading_packs: Signal<bool>,
    /// True while a pack is being opened.
    opening: Signal<bool>,
    /// The engine's published view while a session runs.
    view: Signal<Option<story_model::AppViewModel>>,
    /// The reading scroll's narration blocks.
    history: Signal<Vec<HistoryBlock>>,
    /// Recoverable error banner.
    notice: Signal<Option<DomainErrorView>>,
    /// The provider/sampling settings.
    settings: Signal<Settings>,
    /// The running session (non-reactive).
    session: Stored<Option<Session>>,
}

impl Store {
    /// The fresh store, provided as context by the root component.
    pub fn new() -> Self {
        Store {
            packs: signal(Vec::new()),
            loading_packs: signal(true),
            opening: signal(false),
            view: signal(None),
            history: signal(Vec::new()),
            notice: signal(None),
            settings: signal(settings::load_or_default()),
            session: stored(None),
        }
    }

    /// The store from context (the root provides it).
    pub fn from_context() -> Self {
        use_context::<Store>().expect("the root provides the store")
    }

    // -- library ----------------------------------------------------------

    /// The scanned packs (tracked where it is read).
    pub fn packs(&self) -> Vec<PackMeta> {
        self.packs.get()
    }

    /// Whether the library is still loading (tracked where it is read).
    pub fn loading_packs(&self) -> bool {
        self.loading_packs.get()
    }

    /// Whether a pack is being opened right now (tracked where it is read).
    pub fn opening(&self) -> bool {
        self.opening.get()
    }

    /// Scan the stories directory and extract the starter pack on first run.
    pub fn refresh_packs(&self) {
        let store = *self;
        self.loading_packs.set(true);
        let scan = blocking(|| {
            crate::dirs::ensure_starter_pack();
            crate::dirs::scan_packs()
        });
        spawn(async move {
            match scan.await {
                Ok(packs) => store.packs.set(packs),
                Err(error) => tracing::warn!(%error, "pack scan join failed"),
            }
            store.loading_packs.set(false);
        });
    }

    /// Open a pack and start (or resume) a session.
    pub fn open_pack(&self, meta: PackMeta) {
        if self.opening.get_untracked() {
            return;
        }
        self.opening.set(true);
        self.notice.set(None);
        let store = *self;
        let load = blocking(move || {
            PackLoader::load(&meta.path)
                .map(Arc::new)
                .map_err(|e| e.to_string())
                .and_then(|pack| {
                    SaveStore::open(&crate::dirs::saves_dir())
                        .map(|saves| (pack, saves))
                        .map_err(|e| e.to_string())
                })
        });
        spawn(async move {
            let opened = match load.await {
                Ok(result) => result,
                Err(join) => Err(join.to_string()),
            };
            let result = match opened {
                Ok((pack, saves)) => store.start_session(pack, saves),
                Err(message) => Err(message),
            };
            if let Err(message) = result {
                tracing::warn!(%message, "pack open failed");
                store.notice.set(Some(DomainErrorView {
                    code: "pack_open_failed".to_string(),
                    title_ko: "이야기를 열지 못했어요".to_string(),
                    message_ko: message,
                    recoverable: true,
                }));
            }
            store.opening.set(false);
        });
    }

    fn start_session(&self, pack: Arc<StoryPack>, saves: SaveStore) -> Result<(), String> {
        let settings = self.settings.get_untracked();
        let provider = settings::build_provider(&settings::provider_config(&settings))?;
        self.session.with(|slot| {
            if let Some(session) = slot.as_mut()
                && let Some(token) = session.cancel.take()
            {
                token.cancel();
            }
            *slot = Some(Session {
                engine: EngineState::initial(&pack),
                pack,
                provider,
                saves,
                cancel: None,
            });
        });
        nav::push(Route::Story);
        if self.resume_autosave() {
            tracing::info!("session resumed from autosave");
        } else {
            self.dispatch(EngineCommand::StartNewGame);
        }
        Ok(())
    }

    /// Try to resume the pack's verified autosave. `false` when there is none.
    fn resume_autosave(&self) -> bool {
        let restored = self.session.with(|slot| {
            let session = slot.as_mut()?;
            let envelope = match session.saves.load(AUTOSAVE_SLOT) {
                Ok(envelope) => envelope,
                Err(_) => return None,
            };
            match engine_from_envelope(&session.pack, envelope) {
                Ok(engine) => {
                    session.engine = engine;
                    Some(())
                }
                Err(error) => {
                    tracing::warn!(%error, "autosave was not resumed");
                    None
                }
            }
        });
        let resumed = restored.is_some();
        if resumed {
            self.refresh_view_from_engine();
        }
        resumed
    }

    // -- view projection --------------------------------------------------

    /// The engine's published view (tracked where it is read).
    pub fn view(&self) -> Option<story_model::AppViewModel> {
        self.view.get()
    }

    /// The reading scroll's blocks (tracked where it is read).
    pub fn history(&self) -> Vec<HistoryBlock> {
        self.history.get()
    }

    /// The error banner (tracked where it is read).
    pub fn notice(&self) -> Option<DomainErrorView> {
        self.notice.get()
    }

    /// The error banner's signal (for `when` regions).
    pub fn notice_signal(&self) -> Signal<Option<DomainErrorView>> {
        self.notice
    }

    /// Dismiss the error banner.
    pub fn dismiss_notice(&self) {
        self.notice.set(None);
        self.dispatch(EngineCommand::DismissError);
    }

    /// The settings (tracked where it is read).
    pub fn settings(&self) -> Settings {
        self.settings.get()
    }

    /// Change settings, persist them, and apply them to an idle session.
    pub fn apply_settings(&self, next: Settings) {
        let config = settings::provider_config(&next);
        self.settings.set(next.clone());
        let persist = blocking(move || settings::save(&next));
        spawn(async move {
            match persist.await {
                Ok(Ok(())) => {}
                Ok(Err(message)) => tracing::warn!(%message, "settings save failed"),
                Err(join) => tracing::warn!(%join, "settings save join failed"),
            }
        });
        let rebuild = self.session.with(|slot| {
            let session = slot.as_mut()?;
            if session.engine.pending.is_some() {
                return None; // busy: new settings apply to the next session
            }
            Some(settings::build_provider(&config).map(|provider| session.provider = provider))
        });
        match rebuild {
            Some(Ok(())) => tracing::info!("provider rebuilt from new settings"),
            Some(Err(message)) => {
                tracing::warn!(%message, "provider rebuild failed; keeping the old provider");
            }
            None => {}
        }
    }

    /// True while a generation is in flight (tracked where it is read).
    pub fn busy(&self) -> bool {
        self.view
            .with(|view| view.as_ref().is_some_and(|v| v.loading.is_some()))
    }

    // -- session actions ----------------------------------------------------

    /// The player picked a choice.
    pub fn submit_choice(&self, choice_id: String) {
        self.notice.set(None);
        self.dispatch(EngineCommand::SubmitChoice { choice_id });
    }

    /// The player typed free text.
    pub fn submit_free_text(&self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let parsed = self.session.with(|slot| {
            let session = slot.as_ref()?;
            Some(parse_action(
                trimmed,
                &ParseContext {
                    known_characters: &session.pack.characters,
                    known_locations: &session.pack.rules.locations,
                },
            ))
        });
        if let Some(action) = parsed {
            self.notice.set(None);
            self.dispatch(EngineCommand::SubmitFreeAction {
                action: Box::new(action),
            });
        }
    }

    /// Cancel the in-flight generation.
    pub fn cancel_generation(&self) {
        let pending = self.session.with(|slot| {
            slot.as_mut().and_then(|s| {
                let id = s.engine.pending.as_ref().map(|p| p.generation_id);
                id.inspect(|_| {
                    if let Some(token) = s.cancel.take() {
                        token.cancel();
                    }
                })
            })
        });
        if let Some(generation_id) = pending {
            self.dispatch(EngineCommand::CancelGeneration { generation_id });
        }
    }

    /// Rewind to the offered checkpoint.
    pub fn undo(&self) {
        if let Some(checkpoint_id) = self
            .view
            .with(|v| v.as_ref().and_then(|v| v.undo_checkpoint_id))
        {
            self.dispatch(EngineCommand::RestoreCheckpoint { checkpoint_id });
        }
    }

    /// Re-roll the offered choices.
    pub fn regenerate_choices(&self) {
        self.dispatch(EngineCommand::RegenerateChoices);
    }

    /// Leave the session and return to the library.
    pub fn leave_session(&self) {
        self.session.with(|slot| {
            if let Some(session) = slot.as_mut()
                && let Some(token) = session.cancel.take()
            {
                token.cancel();
            }
            *slot = None;
        });
        self.view.set(None);
        self.history.set(Vec::new());
        self.notice.set(None);
        nav::reset_home();
    }

    // -- saves --------------------------------------------------------------

    /// The pack's save slots, newest first (empty while no session runs).
    pub fn save_slots(&self) -> Vec<SlotMeta> {
        self.session.with(|slot| {
            let Some(session) = slot.as_ref() else {
                return Vec::new();
            };
            let mut slots: Vec<SlotMeta> = session
                .saves
                .list_slots()
                .into_iter()
                .filter(|slot| slot.story_id == session.pack.metadata.story_id)
                .collect();
            slots.sort_by_key(|slot| std::cmp::Reverse(slot.saved_at));
            slots
        })
    }

    /// One slot's metadata, if it exists for the running pack.
    pub fn slot_meta(&self, slot_id: &str) -> Option<SlotMeta> {
        self.save_slots()
            .into_iter()
            .find(|slot| slot.slot_id == slot_id)
    }

    /// Save the current state to a slot.
    pub fn save_to_slot(&self, slot_id: String) {
        let store = *self;
        let prepared = self.session.with(|slot| {
            let session = slot.as_ref()?;
            let description = Some(format!(
                "턴 {} — {}",
                session.engine.game.turn, session.engine.game.current_scene_id
            ));
            Some(build_envelope(session, &slot_id, description))
        });
        let Some(envelope) = prepared else {
            return;
        };
        let root = crate::dirs::saves_dir();
        let write = blocking(move || {
            SaveStore::open(&root)
                .and_then(|saves| saves.save(envelope))
                .map_err(|e| e.to_string())
        });
        spawn(async move {
            match write.await {
                Ok(Ok(())) => {}
                Ok(Err(message)) => {
                    tracing::warn!(%message, "manual save failed");
                    store.notice.set(Some(DomainErrorView {
                        code: "save_failed".to_string(),
                        title_ko: "저장하지 못했어요".to_string(),
                        message_ko: message,
                        recoverable: true,
                    }));
                }
                Err(join) => tracing::warn!(%join, "manual save join failed"),
            }
        });
    }

    /// Load a slot into the running session.
    pub fn load_slot(&self, slot_id: String) {
        let restored = self.session.with(|slot| {
            let Some(session) = slot.as_mut() else {
                return Err("진행 중인 이야기가 없어요".to_string());
            };
            let envelope = session
                .saves
                .load(&slot_id)
                .map_err(|e| format!("저장을 읽지 못했어요: {e}"))?;
            let engine = engine_from_envelope(&session.pack, envelope)
                .map_err(|e| format!("저장을 복원하지 못했어요: {e}"))?;
            if let Some(token) = session.cancel.take() {
                token.cancel();
            }
            session.engine = engine;
            Ok(())
        });
        match restored {
            Ok(()) => {
                self.notice.set(None);
                self.refresh_view_from_engine();
            }
            Err(message) => {
                tracing::warn!(%message, "load failed");
                self.notice.set(Some(DomainErrorView {
                    code: "load_failed".to_string(),
                    title_ko: "불러오지 못했어요".to_string(),
                    message_ko: message,
                    recoverable: true,
                }));
            }
        }
    }

    // -- engine driver ------------------------------------------------------

    /// Send a command to the engine and interpret its effects.
    pub fn dispatch(&self, cmd: EngineCommand) {
        let effects = self.session.with(|slot| {
            let session = slot.as_mut()?;
            match reduce(&session.engine, cmd, &session.pack) {
                Ok(transition) => {
                    session.engine = transition.state;
                    Some(transition.effects)
                }
                Err(error) => {
                    tracing::warn!(%error, "engine rejected command");
                    Some(Vec::new())
                }
            }
        });
        if let Some(effects) = effects {
            self.apply_effects(effects);
        }
    }

    fn apply_effects(&self, effects: Vec<EngineEffect>) {
        for effect in effects {
            match effect {
                EngineEffect::PublishView(view) => {
                    self.view.set(Some(*view));
                    self.refresh_history();
                }
                EngineEffect::ShowRecoverableError(error) => {
                    self.notice.set(Some(error));
                }
                EngineEffect::PersistStableState {
                    slot_id,
                    description,
                } => {
                    let prepared = self.session.with(|slot| {
                        slot.as_ref()
                            .map(|session| build_envelope(session, &slot_id, description))
                    });
                    if let Some(envelope) = prepared {
                        let root = crate::dirs::saves_dir();
                        let write = blocking(move || {
                            SaveStore::open(&root)
                                .and_then(|saves| saves.save(envelope))
                                .map_err(|e| e.to_string())
                        });
                        spawn(async move {
                            match write.await {
                                Ok(Ok(())) => {}
                                Ok(Err(message)) => tracing::warn!(%message, "autosave failed"),
                                Err(join) => tracing::warn!(%join, "autosave join failed"),
                            }
                        });
                    }
                }
                EngineEffect::RequestGeneration {
                    generation_id,
                    request,
                } => {
                    self.run_generation(generation_id, request);
                }
                EngineEffect::RequestDirector { generation_id, .. }
                | EngineEffect::RequestWriter { generation_id, .. }
                | EngineEffect::RequestTranslation { generation_id, .. } => {
                    // v1 runs the single-pass pipeline; degrade gracefully so
                    // the engine never hangs on a pending generation.
                    tracing::warn!("multi-stage pipeline requested; degrading to an error");
                    self.dispatch(EngineCommand::ProviderFailed {
                        generation_id,
                        error: DomainErrorView {
                            code: "unsupported_pipeline".to_string(),
                            title_ko: "지원하지 않는 생성 방식".to_string(),
                            message_ko: "이 버전은 한 번에 생성하는 방식만 지원해요".to_string(),
                            recoverable: true,
                        },
                    });
                }
            }
        }
    }

    fn run_generation(&self, generation_id: Uuid, request: TurnRequest) {
        let started = self.session.with(|slot| {
            let session = slot.as_mut()?;
            let token = CancellationToken::new();
            session.cancel = Some(token.clone());
            Some((session.provider.clone(), token))
        });
        let Some((provider, token)) = started else {
            return;
        };
        let store = *self;
        spawn(async move {
            let result =
                match background(async move { provider.generate_turn(request, token).await }).await
                {
                    Ok(result) => result,
                    Err(join) => {
                        tracing::warn!(%join, "generation join failed");
                        return;
                    }
                };
            match result {
                Ok(mut draft) => {
                    draft.generation_id = generation_id;
                    store.dispatch(EngineCommand::AcceptGeneration {
                        draft: Box::new(draft),
                    });
                }
                Err(error) => {
                    tracing::warn!(%error, "generation failed");
                    store.dispatch(EngineCommand::ProviderFailed {
                        generation_id,
                        error: provider_error_view(&error),
                    });
                }
            }
        });
    }

    /// Publish the current engine state (after a resume or load).
    fn refresh_view_from_engine(&self) {
        let view = self.session.with(|slot| {
            let session = slot.as_ref()?;
            Some(build_view(
                &session.engine,
                &session.pack,
                session.engine.pending.as_ref(),
                None,
            ))
        });
        if let Some(view) = view {
            self.view.set(Some(view));
            self.refresh_history();
        }
    }

    fn refresh_history(&self) {
        let blocks = self.session.with(|slot| {
            let Some(session) = slot.as_ref() else {
                return Vec::new();
            };
            let mut blocks = Vec::with_capacity(session.engine.game.history.len() + 1);
            blocks.push(HistoryBlock {
                id: "opening".to_string(),
                turn: 0,
                player_text: None,
                narration: session.pack.opening_md.clone(),
            });
            for entry in &session.engine.game.history {
                blocks.push(HistoryBlock {
                    id: entry.id.to_string(),
                    turn: entry.turn,
                    player_text: entry
                        .player_action
                        .as_ref()
                        .map(|a| a.original_text.clone()),
                    narration: entry.narration.clone(),
                });
            }
            blocks
        });
        self.history.set(blocks);
    }
}

fn engine_from_envelope(pack: &StoryPack, envelope: SaveEnvelope) -> Result<EngineState, String> {
    let metadata = &pack.metadata;
    if envelope.story_id != metadata.story_id
        || envelope.story_version != metadata.story_version
        || envelope.pack_schema_version != metadata.schema_version
    {
        return Err("현재 Story Pack과 다른 버전의 저장입니다".to_string());
    }
    Ok(EngineState::from_snapshot_payload(pack, envelope.payload))
}

fn build_envelope(session: &Session, slot_id: &str, description: Option<String>) -> SaveEnvelope {
    let game = &session.engine.game;
    SaveEnvelope {
        save_schema_version: SAVE_SCHEMA_VERSION,
        engine_version: env!("CARGO_PKG_VERSION").to_string(),
        story_id: game.story_id.clone(),
        story_version: game.story_version.clone(),
        pack_schema_version: game.pack_schema_version.clone(),
        slot_id: slot_id.to_string(),
        description,
        saved_at: story_model::chrono::Utc::now(),
        chapter_label: game.current_chapter.clone(),
        scene_label: game.current_scene_id.clone(),
        checksum_algorithm: CHECKSUM_ALGORITHM.to_string(),
        payload_checksum: String::new(),
        payload: session.engine.snapshot_payload(),
    }
}

fn provider_error_view(error: &ProviderError) -> DomainErrorView {
    DomainErrorView {
        code: "provider_failed".to_string(),
        title_ko: "생성에 실패했어요".to_string(),
        message_ko: error.to_string(),
        recoverable: true,
    }
}
