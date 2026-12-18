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
use story_assets::{AssetStore, Catalog};
use story_core::action_parse::player_input;
use story_core::engine::{AUTOSAVE_SLOT, EngineState, build_view, reduce};
use story_core::engine_cmd::{EngineCommand, EngineEffect};
use story_model::{DomainErrorView, StoryPack, uuid::Uuid};
use story_persistence::{PackLoader, SaveStore, SlotMeta};
use story_provider::LlmProvider;
use story_runtime::Stage;

mod extensions;
mod gallery;
pub(crate) mod library;
mod transfers;
use story_runtime::automation::{AUTO_RETRY_DELAY, TurnAutomation};
use story_runtime::saves::{self, SaveQueue};
use tokio_util::sync::CancellationToken;

use crate::dirs::PackMeta;
use crate::nav::{self, Route};
use crate::settings::{self, Settings};

pub use library::{
    CharacterEdit, Filter, RoomMeta, Sort, description_of, parse_tags, relative_time,
};

/// One narration block in the reading scroll.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryBlock {
    pub id: Option<Uuid>,
    /// Turn number the narration belongs to.
    pub turn: u32,
    /// What the player did, when this turn came from a free action.
    pub player_text: Option<String>,
    /// Narration prose.
    pub narration: String,
    pub media: Vec<story_model::MediaCue>,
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
    auxiliary: Option<Arc<dyn LlmProvider>>,
    last_auxiliary: bool,
    /// Save slots.
    pub saves: SaveStore,
    /// Cancellation token of the in-flight generation, if any.
    cancel: Option<CancellationToken>,
    pipeline: settings::Pipeline,
    models: story_runtime::StageModels,
    stream: bool,
    temperature: f32,
    top_p: f32,
    automation: TurnAutomation,
    assets: Result<AssetStore, String>,
    thumbnails: gallery::ThumbnailCache,
    pending_vars: Option<crate::extensions::Vars>,
    variant_vars: std::collections::VecDeque<(u32, String, crate::extensions::Vars)>,
    pub room: Option<library::Room>,
}

impl Session {
    fn active_provider(&self) -> Arc<dyn LlmProvider> {
        if self.last_auxiliary
            && let Some(provider) = &self.auxiliary
        {
            return provider.clone();
        }
        self.provider.clone()
    }
}

/// The app store: a `Copy` handle provided as context by the root.
#[derive(Clone, Copy)]
pub struct Store {
    owner: Owner,
    io: Stored<SaveQueue>,
    /// Packs found in the stories directory.
    packs: Signal<Vec<PackMeta>>,
    /// True while the library scan runs.
    loading_packs: Signal<bool>,
    /// True while a pack is being opened.
    opening: Signal<bool>,
    pub greetings: Signal<Vec<String>>,
    pub transfer: transfers::Transfers,
    pub library: library::Library,
    greeting_reply: Stored<Option<tokio::sync::oneshot::Sender<Option<usize>>>>,
    catalog: Signal<Arc<Catalog>>,
    asset_busy: Signal<bool>,
    pub image_status: Signal<String>,
    pub generated_id: Signal<Option<String>>,
    pub image_prompt: Signal<String>,
    pub image_job: Signal<Option<CancellationToken>>,
    /// The engine's published view while a session runs.
    view: Signal<Option<story_model::AppViewModel>>,
    /// The reading scroll's narration blocks.
    history: Signal<Vec<HistoryBlock>>,
    preview: Signal<String>,
    pub draft: Signal<String>,
    requested_choices: Signal<Option<Uuid>>,
    pub editing: Signal<bool>,
    pub editing_entry: Signal<Option<Uuid>>,
    pub editing_draft: Signal<String>,
    retryable: Signal<bool>,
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
            owner: Owner::current(),
            io: stored(SaveQueue::start()),
            packs: signal(Vec::new()),
            loading_packs: signal(true),
            opening: signal(false),
            greetings: signal(Vec::new()),
            transfer: transfers::Transfers::new(),
            library: Self::new_library(),
            greeting_reply: stored(None),
            catalog: signal(Arc::new(Catalog::default())),
            asset_busy: signal(false),
            image_status: signal(String::new()),
            generated_id: signal(None),
            image_prompt: signal(String::new()),
            image_job: signal(None),
            view: signal(None),
            history: signal(Vec::new()),
            preview: signal(String::new()),
            draft: signal(String::new()),
            requested_choices: signal(None),
            editing: signal(false),
            editing_entry: signal(None),
            editing_draft: signal(String::new()),
            retryable: signal(false),
            notice: signal(None),
            settings: signal(settings::load_or_default()),
            session: stored(None),
        }
    }

    /// Run a task under the store's owner, so it outlives the page or
    /// dialog that asked for it.
    pub(crate) fn spawn_session(&self, task: impl Future<Output = ()> + 'static) {
        self.owner.run(|| {
            spawn(task);
        });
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
    /// The chat rooms on disk are read in the same pass.
    pub fn refresh_packs(&self) {
        let store = *self;
        self.loading_packs.set(true);
        let scan = blocking(|| {
            crate::dirs::ensure_starter_pack();
            (crate::dirs::scan_packs(), library::scan_rooms())
        });
        self.spawn_session(async move {
            match scan.await {
                Ok((packs, rooms)) => {
                    store.seed_library(&packs);
                    store.packs.set(packs);
                    store.library.rooms.set(rooms);
                }
                Err(error) => tracing::warn!(%error, "pack scan join failed"),
            }
            store.loading_packs.set(false);
        });
    }

    pub fn import_card(&self) {
        if self.opening.get_untracked() {
            return;
        }
        let store = *self;
        let root = crate::dirs::stories_dir();
        let pick = pick_files(
            nsh_core::picker::FilePickRequest::default()
                .filter(nsh_core::file_dialog::FileFilter::new(
                    "캐릭터 카드",
                    ["json", "png", "charx"],
                ))
                .max_size(64 * 1024 * 1024),
        );
        self.opening.set(true);
        self.spawn_session(async move {
            let result = match pick.await.into_iter().next() {
                    Some(file) => {
                        let import = blocking(move || story_import::library::import_bytes(&root, &file.name, file.data.bytes()));
                        import.await.map_err(|error| error.to_string()).and_then(|result| result).map(Some)
                    }
                    None => Ok(None),
            };
            store.opening.set(false);
            match result {
                Ok(Some(output)) => {
                    store.refresh_packs();
                    let report = output.report;
                    store.notice.set(Some(DomainErrorView {
                        code: "card_imported".into(), title_ko: format!("{} · 서재에 추가했어요", report.card_name),
                        message_ko: format!("로어북 {}개 · 제외 {}개 · 경고 {}개. 자세한 내용은 팩의 import-report.md에서 확인하세요.", report.lorebook_entries, report.ignored_fields.len(), report.warnings.len()), recoverable: true,
                    }));
                }
                Err(message_ko) => store.notice.set(Some(DomainErrorView { code: "import_failed".into(), title_ko: "카드를 가져오지 못했어요".into(), message_ko, recoverable: true })),
                Ok(None) => {}
            }
        });
    }

    /// Start a session over a pack: the restored engine (or a fresh one) in
    /// the given room, whose slot the autosave goes to.
    fn start_session(
        &self,
        pack: Arc<StoryPack>,
        saves: SaveStore,
        restored: Result<Option<EngineState>, String>,
        assets: Result<(AssetStore, Catalog), String>,
        room: Option<library::Room>,
    ) -> Result<(), String> {
        let settings = self.settings.get_untracked();
        let config = settings::provider_config(&settings);
        let provider = settings::build_engine(&settings)?;
        let auxiliary = settings::build_auxiliary(&settings)?;
        let pipeline = settings.active_pipeline();
        let start_new = matches!(restored, Ok(None));
        let mut engine = match restored {
            Ok(Some(engine)) => engine,
            Ok(None) => EngineState::initial(&pack),
            Err(message) => {
                tracing::warn!(%message, "autosave was not resumed");
                self.notice.set(Some(DomainErrorView {
                    code: "resume_failed".into(),
                    title_ko: "자동 저장을 불러오지 못했어요".into(),
                    message_ko:
                        "기존 파일은 그대로예요. 다른 저장을 불러오거나 처음부터 다시 시작하세요."
                            .into(),
                    recoverable: true,
                }));
                EngineState::initial(&pack)
            }
        };
        pipeline.configure(&mut engine);
        self.reset_input();
        self.session.with(|slot| {
            if let Some(session) = slot.as_mut()
                && let Some(token) = session.cancel.take()
            {
                token.cancel();
            }
            *slot = Some(Session {
                engine,
                pipeline,
                models: settings.active_models(),
                stream: config.stream_turns,
                temperature: config.temperature,
                top_p: config.top_p,
                automation: TurnAutomation::default(),
                thumbnails: gallery::ThumbnailCache::default(),
                pending_vars: None,
                variant_vars: Default::default(),
                assets: assets.map(|(store, catalog)| {
                    self.catalog.set(Arc::new(catalog));
                    store
                }),
                pack,
                provider,
                auxiliary,
                last_auxiliary: false,
                saves,
                cancel: None,
                room,
            });
        });
        if !start_new {
            self.refresh_view_from_engine();
        }
        self.library.details.set(None);
        nav::push(Route::Story);
        if start_new {
            self.dispatch(EngineCommand::StartNewGame);
        }
        Ok(())
    }

    // -- view projection --------------------------------------------------

    /// The engine's published view (tracked where it is read).
    pub fn view(&self) -> Option<story_model::AppViewModel> {
        self.view.get()
    }

    /// The reading scroll's blocks (tracked where it is read).
    pub fn history_len(&self) -> usize {
        self.history.with(Vec::len)
    }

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
        let error = self
            .view
            .with_untracked(|view| view.as_ref().and_then(|view| view.error.clone()));
        if self.retryable.get_untracked() && self.notice.get_untracked() != error && error.is_some()
        {
            self.notice.set(error);
            return;
        }
        self.notice.set(None);
        if self.retryable.get_untracked() {
            self.dispatch(EngineCommand::DismissError);
        }
    }

    pub fn toggle_media(&self, id: Option<Uuid>, paragraph: u32) {
        let command = self.session.with(|slot| {
            let entry = slot.as_ref()?.engine.game.history.last()?;
            if Some(entry.id) != id {
                return None;
            }
            let mut media = entry.media.clone()?;
            let cue = media.iter_mut().find(|cue| cue.paragraph == paragraph)?;
            cue.hidden = !cue.hidden;
            Some(EngineCommand::SetTurnMedia {
                entry_id: entry.id,
                generation_id: entry.generation_id,
                media,
            })
        });
        if let Some(command) = command {
            self.dispatch(command);
        }
    }

    pub fn journal(
        &self,
    ) -> (
        Vec<story_model::MemoryEntry>,
        Vec<story_model::LorebookEntry>,
    ) {
        self.session.with(|slot| {
            slot.as_ref()
                .map(|s| {
                    (
                        s.engine.game.memories.clone(),
                        s.engine
                            .lorebook_override
                            .clone()
                            .unwrap_or_else(|| s.pack.lorebook.entries.clone()),
                    )
                })
                .unwrap_or_default()
        })
    }

    pub async fn save_lorebook(
        &self,
        entries: Vec<story_model::LorebookEntry>,
    ) -> Result<(), String> {
        let (_, pack) = self.save_context()?;
        let mut book = pack.lorebook.clone();
        book.entries = entries;
        let root = pack.pack_root.clone();
        self.io
            .with(|queue| queue.submit(move || story_persistence::save_lorebook(&root, &book)))
            .await
    }

    pub fn set_editor(&self, open: bool) {
        self.editing_entry.set(None);
        self.editing_draft.set(String::new());
        self.editing.set(open);
    }

    fn reset_input(&self) {
        self.set_editor(false);
        self.preview.set(String::new());
        self.draft.set(String::new());
        self.retryable.set(false);
    }

    pub fn retryable(&self) -> bool {
        self.retryable.get()
    }

    pub fn writing_blocked(&self) -> bool {
        self.busy() || self.retryable() || self.history.with(|blocks| blocks.len() <= 1)
    }

    pub fn restart(&self) {
        if !self.busy() {
            self.reset_input();
            self.notice.set(None);
            self.dispatch(EngineCommand::StartNewGame);
        }
    }

    pub fn regenerate(&self) {
        if self.busy() || self.retryable() {
            self.notice.set(None);
            self.dispatch(EngineCommand::RegenerateCurrentTurn);
        }
    }

    pub fn can_delete_from(&self, entry_id: Uuid) -> bool {
        self.session.with(|slot| {
            let Some(session) = slot.as_ref() else {
                return false;
            };
            session
                .engine
                .game
                .history
                .iter()
                .find(|entry| entry.id == entry_id)
                .is_some_and(|entry| {
                    entry.turn > 1
                        && session
                            .engine
                            .checkpoints
                            .iter()
                            .any(|cp| cp.game.turn == entry.turn - 1)
                })
        })
    }

    /// The settings (tracked where it is read).
    pub fn settings(&self) -> Settings {
        self.settings.get()
    }

    pub fn layout_keys(&self) -> (String, String) {
        self.session.with(|slot| {
            slot.as_ref()
                .map(|s| {
                    let story = &s.engine.game.story_id;
                    let room = s
                        .room
                        .as_ref()
                        .map(|r| r.slot_id.clone())
                        .unwrap_or_else(|| story_runtime::saves::autosave_slot(story));
                    (format!("story:{story}"), format!("room:{room}"))
                })
                .unwrap_or_default()
        })
    }

    pub fn layout(&self) -> settings::Layout {
        let (story, room) = self.layout_keys();
        self.settings.with(|s| {
            s.layouts
                .get(&room)
                .or_else(|| s.layouts.get(&story))
                .or_else(|| s.layouts.get("default"))
                .copied()
                .unwrap_or(settings::Layout {
                    mode: s.reading,
                    ..Default::default()
                })
        })
    }

    pub fn set_layout(&self, value: settings::Layout, room_only: bool) {
        let (story, room) = self.layout_keys();
        let mut saved = self.settings.get_untracked();
        if story.is_empty() {
            saved.reading = value.mode;
            saved.layouts.insert("default".into(), value);
        } else if room_only {
            saved.layouts.insert(room, value);
        } else {
            saved.layouts.remove(&room);
            saved.layouts.insert(story, value);
        }
        saved.chose_layout = true;
        self.settings.set(saved.clone());
        let persist = self
            .io
            .with(|queue| queue.submit(move || settings::save(&saved)));
        self.spawn_session(async move {
            if let Err(message) = persist.await {
                tracing::warn!(%message,"layout save failed");
            }
        });
    }

    pub fn location_id(&self) -> String {
        self.session.with(|slot| {
            slot.as_ref()
                .map(|s| s.engine.game.location.0.clone())
                .unwrap_or_default()
        })
    }

    pub fn speaker(&self) -> String {
        self.session.with(|slot| {
            slot.as_ref()
                .map(|s| crate::extensions::character(&s.pack).to_owned())
                .unwrap_or_default()
        })
    }

    /// Change settings, persist them, and apply them to an idle session.
    pub fn apply_settings(&self, mut next: Settings) {
        let previous = self.settings.get_untracked();
        if previous.base_url != next.base_url {
            next.main_key = Default::default();
        }
        if previous.auxiliary_url != next.auxiliary_url {
            next.auxiliary_key = Default::default();
        }
        if previous.images.base_url != next.images.base_url {
            next.image_key = Default::default();
        }
        self.settings.set(next.clone());
        let saved = next.clone();
        let persist = self
            .io
            .with(|queue| queue.submit(move || settings::save(&saved)));
        self.spawn_session(async move {
            if let Err(message) = persist.await {
                tracing::warn!(%message, "settings save failed");
            }
        });
        self.rebuild_provider(&next);
    }

    /// Swap the live session onto the provider `next` selects when it is idle,
    /// without persisting anything (the settings on disk already say `next`).
    pub fn rebuild_provider(&self, next: &Settings) {
        let config = settings::provider_config(next);
        let pipeline = next.active_pipeline();
        let models = next.active_models();
        let rebuild = self.session.with(|slot| {
            let session = slot.as_mut()?;
            if session.engine.pending.is_some() {
                return None; // busy: new settings apply to the next session
            }
            Some(settings::build_engine(next).and_then(|provider| {
                session.auxiliary = settings::build_auxiliary(next)?;
                session.provider = provider;
                session.pipeline = pipeline;
                session.models = models;
                session.stream = config.stream_turns;
                session.temperature = config.temperature;
                session.top_p = config.top_p;
                pipeline.configure(&mut session.engine);
                Ok(())
            }))
        });
        match rebuild {
            Some(Ok(())) => tracing::info!("provider rebuilt"),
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
        let parsed = self
            .view
            .with_untracked(|view| view.as_ref().map(|view| player_input(text, &view.cast)));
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
            self.preview.set(String::new());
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
        self.requested_choices.set(
            self.session
                .with(|slot| slot.as_ref()?.engine.game.stable_generation_id),
        );
        self.dispatch(EngineCommand::RegenerateChoices);
    }

    pub fn dismiss_page(&self, index: usize) {
        let routes = nav::open_routes();
        if routes
            .get(index..)
            .is_some_and(|removed| removed.contains(&Route::Story))
        {
            self.leave_session();
        } else {
            nav::truncate(index);
        }
    }

    /// Leave the session and return to the library.
    pub fn leave_session(&self) {
        self.catalog.set(Arc::new(Catalog::default()));
        self.asset_busy.set(false);
        if let Some(token) = self.image_job.get_untracked() {
            token.cancel();
        }
        self.image_job.set(None);
        self.image_status.set(String::new());
        self.generated_id.set(None);
        self.image_prompt.set(String::new());
        self.session.with(|slot| {
            if let Some(session) = slot.as_mut()
                && let Some(token) = session.cancel.take()
            {
                token.cancel();
            }
            *slot = None;
        });
        self.reset_input();
        self.view.set(None);
        self.history.set(Vec::new());
        self.notice.set(None);
        self.refresh_rooms();
        nav::truncate(1);
    }

    // -- saves --------------------------------------------------------------

    pub async fn save_slots(&self, writing: bool) -> Result<Vec<SlotMeta>, String> {
        let (saves, pack) = self.save_context()?;
        self.io
            .with(|queue| {
                queue.submit(move || Ok(saves::slots(&saves, &pack.metadata.story_id, writing)))
            })
            .await
    }

    fn save_context(&self) -> Result<(SaveStore, Arc<StoryPack>), String> {
        self.session
            .with(|slot| {
                slot.as_ref()
                    .map(|session| (session.saves.clone(), session.pack.clone()))
            })
            .ok_or_else(|| "진행 중인 이야기가 없어요".to_owned())
    }

    /// Save the current state to a slot.
    pub fn save_to_slot(&self, slot_id: String, description: Option<String>, overwrite: bool) {
        let store = *self;
        let Some((saves, pack, envelope)) = self.session.with(|slot| {
            let session = slot.as_ref()?;
            let game = &session.engine.game;
            let autosave = saves::autosave_slot(&game.story_id);
            // The engine's autosave goes to the room the session plays in
            // and, in a named room, is named after it; the default room and
            // a manual slot keep their turn label.
            let room = (slot_id == AUTOSAVE_SLOT)
                .then_some(session.room.as_ref())
                .flatten()
                .filter(|room| room.name.is_some());
            let id = room
                .map(|room| room.slot_id.clone())
                .unwrap_or(if slot_id == AUTOSAVE_SLOT {
                    autosave
                } else {
                    slot_id
                });
            let description = room
                .and_then(|room| room.name.clone())
                .or(description)
                .or_else(|| Some(format!("턴 {} — {}", game.turn, game.current_scene_id)));
            Some((
                session.saves.clone(),
                session.pack.clone(),
                saves::snapshot(&session.engine, id, description),
            ))
        }) else {
            return;
        };
        let write = self.io.with(|queue| {
            queue.submit(move || {
                if !overwrite
                    && saves
                        .slot_path(&envelope.slot_id)
                        .and_then(|p| p.try_exists())
                        .map_err(|e| e.to_string())?
                {
                    return Err(
                        "이미 사용 중인 저장 칸이에요. 목록을 다시 열어 확인해 주세요.".into(),
                    );
                }
                saves.save(envelope).map_err(|error| error.to_string())
            })
        });
        self.spawn_session(async move {
            if let Err(message) = write.await {
                tracing::warn!(%message, "save failed");
                if store.session.with(|slot| {
                    slot.as_ref()
                        .is_none_or(|session| Arc::ptr_eq(&pack, &session.pack))
                }) {
                    store.notice.set(Some(DomainErrorView {
                        code: "save_failed".into(),
                        title_ko: "저장하지 못했어요".into(),
                        message_ko: message,
                        recoverable: true,
                    }));
                }
            }
        });
    }

    /// Load a slot into the running session.
    pub async fn load_slot(&self, slot_id: String) {
        self.restore_session(Some(slot_id)).await;
    }

    pub fn recover_autosave(&self) {
        let store = *self;
        self.spawn_session(async move {
            store.restore_session(None).await;
        });
    }

    async fn restore_session(&self, slot_id: Option<String>) {
        let Ok((saves, pack)) = self.save_context() else {
            return;
        };
        let source = pack.clone();
        // A named room recovers from its own slot's backups.
        let room = self.session_room().map(|room| room.slot_id);
        let restored = self
            .io
            .with(|queue| {
                queue.submit(move || {
                    let Some(slot_id) = slot_id else {
                        return match room {
                            Some(slot_id) => library::recover_room(&saves, &source, &slot_id),
                            None => saves::recover_autosave(&saves, &source),
                        };
                    };
                    let envelope = saves.load(&slot_id).map_err(|error| error.to_string())?;
                    saves::restore(&source, envelope)
                })
            })
            .await;
        if !self.session.with(|slot| {
            slot.as_ref()
                .is_some_and(|session| Arc::ptr_eq(&session.pack, &pack))
        }) {
            return;
        }
        let restored = restored.map(|mut engine| {
            self.session.with(|slot| {
                if let Some(session) = slot.as_mut() {
                    if let Some(token) = session.cancel.take() {
                        token.cancel();
                    }
                    session.pipeline.configure(&mut engine);
                    session.automation.reset_turn();
                    session.pending_vars = None;
                    session.variant_vars.clear();
                    session.engine = engine;
                }
            })
        });
        match restored {
            Ok(()) => {
                self.notice.set(None);
                self.reset_input();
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
        let mut follow_up = None;
        let effects = self.session.with(|slot| {
            let session = slot.as_mut()?;
            let accepting = matches!(
                cmd,
                EngineCommand::AcceptGeneration { .. }
                    | EngineCommand::AcceptWriterFinish { .. }
                    | EngineCommand::AcceptTranslation { .. }
                    | EngineCommand::TranslationFailed { .. }
            );
            session.automation.observe(&cmd);
            match session.reduce_with_extensions(cmd, &self.settings.get_untracked().extensions) {
                Ok(mut transition) => {
                    if accepting
                        && !self.settings.get_untracked().manual_images
                        && transition.state.game.history.len() > session.engine.game.history.len()
                        && let Some(entry) = transition.state.game.history.last()
                        && entry.media.is_none()
                        && let catalog = self.catalog.get_untracked()
                        && !catalog.assets.is_empty()
                    {
                        let command = EngineCommand::SetTurnMedia {
                            entry_id: entry.id,
                            generation_id: entry.generation_id,
                            media: story_assets::select_turn(
                                &catalog,
                                &transition.state.game,
                                &session.pack,
                            ),
                        };
                        match reduce(&transition.state, command, &session.pack) {
                            Ok(projected) => transition.state = projected.state,
                            Err(error) => tracing::warn!(%error, "media selection rejected"),
                        }
                    }
                    let finished_side = session
                        .engine
                        .pending
                        .as_ref()
                        .is_some_and(|pending| pending.side_kind.is_some())
                        && transition.state.pending.is_none();
                    session.engine = transition.state;
                    self.retryable.set(session.engine.retry_pending.is_some());
                    if let Some(suggestion) = session.engine.take_suggested_action() {
                        self.draft.update(|draft| {
                            if !draft.is_empty() && !draft.ends_with(char::is_whitespace) {
                                draft.push(' ');
                            }
                            draft.push_str(&suggestion);
                        });
                    }
                    if accepting
                        && session.engine.pending.is_none()
                        && session.engine.retry_pending.is_none()
                        && !transition.effects.is_empty()
                    {
                        follow_up = session
                            .automation
                            .follow_up(session.engine.empty_side_result, session.engine.truncation);
                    }
                    if finished_side && session.engine.empty_side_result && follow_up.is_none() {
                        self.notice.set(Some(DomainErrorView {
                            code: "empty_side_result".into(),
                            title_ko: "새로 생성된 내용이 없어요".into(),
                            message_ko: "이전 내용은 그대로예요. 다시 시도해 보세요.".into(),
                            recoverable: true,
                        }));
                    }
                    if session.engine.pending.is_none()
                        && let Some(token) = session.cancel.take()
                    {
                        token.cancel();
                        self.preview.set(String::new());
                    }
                    if transition
                        .audit
                        .iter()
                        .any(|entry| entry.reason_code.as_deref() == Some("translation_degraded"))
                    {
                        self.notice.set(Some(DomainErrorView {
                            code: "translation_degraded".into(),
                            title_ko: "한국어 번역에 실패했어요".into(),
                            message_ko:
                                "이번 턴은 영어 원문으로 표시해요. 그대로 이어갈 수 있어요.".into(),
                            recoverable: true,
                        }));
                    }
                    Some(transition.effects)
                }
                Err(error) => {
                    tracing::warn!(%error, "engine rejected command");
                    Some(vec![EngineEffect::ShowRecoverableError(DomainErrorView {
                        code: "command_rejected".into(),
                        title_ko: "요청을 처리하지 못했어요".into(),
                        message_ko: error,
                        recoverable: true,
                    })])
                }
            }
        });
        if let Some(effects) = effects {
            self.apply_effects(effects);
        }
        if let Some(command) = follow_up {
            self.dispatch(command);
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
                    self.save_to_slot(slot_id, description, true);
                }
                EngineEffect::RequestGeneration {
                    generation_id,
                    request,
                } => {
                    self.run_generation(generation_id, Stage::Turn(request));
                }
                EngineEffect::RequestDirector {
                    generation_id,
                    request,
                } => self.run_generation(generation_id, Stage::Director(request)),
                EngineEffect::RequestWriter {
                    generation_id,
                    request,
                } => self.run_generation(generation_id, Stage::Writer(request)),
                EngineEffect::RequestTranslation {
                    generation_id,
                    request,
                } => self.run_generation(generation_id, Stage::Translation(request)),
            }
        }
    }

    pub fn preview(&self) -> String {
        self.preview.get()
    }

    fn watch_server(&self, generation_id: Uuid) {
        let store = *self;
        self.spawn_session(async move {
            let waiting = || {
                store.session.with(|slot| {
                    let s = slot.as_ref()?;
                    (s.engine.retry_pending.as_ref()?.generation_id == generation_id)
                        .then(|| s.active_provider())
                })
            };
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                let Some(provider) = waiting() else {
                    break;
                };
                let probe = provider.clone();
                let ready = background(async move {
                    matches!(probe.health().await, Ok(story_model::ProviderHealth::Ready))
                })
                .await
                .unwrap_or(false);
                if ready && waiting().is_some_and(|active| Arc::ptr_eq(&active, &provider)) {
                    store.notice.update(|notice| {
                        if let Some(error) = notice
                            && matches!(
                                error.code.as_str(),
                                "provider_timeout" | "provider_unavailable" | "provider_loading"
                            )
                        {
                            error.title_ko = "모델 서버에 다시 연결됐어요".into();
                            error.message_ko = "다시 시도를 누르면 이전 입력을 보냅니다.".into();
                        }
                    });
                    break;
                }
            }
        });
    }

    fn run_generation(&self, generation_id: Uuid, mut stage: Stage) {
        let token = CancellationToken::new();
        let started = self.session.with(|slot| {
            let session = slot.as_mut()?;
            let pending = session.engine.pending.as_ref()?;
            if pending.generation_id != generation_id {
                return None;
            }
            session.last_auxiliary = matches!(stage, Stage::Director(_) | Stage::Translation(_))
                || (pending.choice_refresh && matches!(stage, Stage::Turn(_)));
            session.models.apply(&mut stage, pending.choice_refresh);
            let play = self
                .settings
                .with_untracked(|s| s.extensions.policy(&session.engine.game));
            if !play.prompt.trim().is_empty() && play.mode != crate::extensions::Mode::Chat {
                let messages = match &mut stage {
                    Stage::Director(request) => Some(&mut request.messages),
                    Stage::Turn(request) => Some(&mut request.messages),
                    _ => None,
                };
                if let Some(system) =
                    messages.and_then(|ms| ms.iter_mut().find(|m| m.role == "system"))
                {
                    system.content.push_str("\n선택지 작성 지침: ");
                    system.content.push_str(&play.prompt);
                }
            }
            match &mut stage {
                Stage::Director(request) => {
                    request.temperature = session.temperature;
                    request.top_p = session.top_p;
                }
                Stage::Writer(request) => {
                    request.temperature = session.temperature;
                    request.top_p = session.top_p;
                }
                Stage::Turn(_) | Stage::Translation(_) => {}
            }
            if let Some(previous) = session.cancel.replace(token.clone()) {
                previous.cancel();
            }
            let hidden_draft = matches!(stage, Stage::Turn(_))
                && session.pipeline == settings::Pipeline::Translate;
            Some((session.active_provider(), session.stream && !hidden_draft))
        });
        let Some((provider, stream)) = started else {
            return;
        };
        self.preview.set(String::new());
        let store = *self;
        let surfaced = std::sync::atomic::AtomicBool::new(false);
        let (sink, events) = tokio::sync::mpsc::channel(32);
        self.spawn_session(async move {
            let worker = token.clone();
            let task = background(async move {
                story_runtime::run_stage(
                    provider.as_ref(),
                    generation_id,
                    stage,
                    stream,
                    sink,
                    worker,
                )
                .await
            });
            let result = story_runtime::pump_writer_events(events, task, |text| {
                if stream && !token.is_cancelled() {
                    surfaced.store(true, std::sync::atomic::Ordering::Relaxed);
                    store.preview.update(|draft| draft.push_str(&text));
                }
            })
            .await;
            if !token.is_cancelled() {
                store.preview.set(String::new());
                let command = result.unwrap_or_else(|_| story_runtime::failed(generation_id));
                let transient = matches!(&command, EngineCommand::ProviderFailed { error, .. } if matches!(error.code.as_str(), "provider_timeout" | "provider_unavailable" | "provider_loading"));
                // Text the player already saw is never regenerated behind their back.
                let retry = transient
                    && !surfaced.load(std::sync::atomic::Ordering::Relaxed)
                    && store.session.with(|slot| slot.as_mut().is_some_and(|s| s.automation.arm_retry(generation_id, std::time::Instant::now())));
                if retry {
                    store.view.update(|view| {
                        if let Some(loading) = view.as_mut().and_then(|v| v.loading.as_mut()) {
                            loading.message_ko = "서버 연결을 다시 시도해요 (1/1)".into();
                        }
                    });
                    tokio::select! {
                        biased;
                        _ = token.cancelled() => {},
                        _ = tokio::time::sleep(AUTO_RETRY_DELAY) => store.dispatch(EngineCommand::RegenerateCurrentTurn),
                    }
                } else {
                    store.dispatch(command);
                    if transient && store.retryable() { store.watch_server(generation_id); }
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
            let extras = self.settings.get_untracked().extensions;
            let display = |text: &str| {
                extensions::display(text, &session.engine.game, &session.pack, &extras)
            };
            let mut blocks = Vec::with_capacity(session.engine.game.history.len() + 1);
            blocks.push(HistoryBlock {
                id: None,
                turn: 0,
                player_text: None,
                narration: display(&session.pack.opening_md),
                media: Vec::new(),
            });
            for entry in &session.engine.game.history {
                blocks.push(HistoryBlock {
                    id: Some(entry.id),
                    turn: entry.turn,
                    player_text: entry
                        .player_action
                        .as_ref()
                        .map(|a| a.original_text.clone()),
                    narration: display(&entry.narration),
                    media: entry.media.clone().unwrap_or_default(),
                });
            }
            blocks
        });
        self.history.set(blocks);
    }
}
