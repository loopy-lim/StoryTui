//! Save/resume and manual-slot operations for the interactive host.

use story_core::engine::{EngineState, build_view};
use story_model::{DomainErrorView, StoryPack};
use story_persistence::SaveStore;
use story_runtime::saves::{restore, resume, slots, snapshot};
use story_tui::{App, SaveLoadMode, SaveLoadRequest};
use tokio_util::sync::CancellationToken;

/// Push history/memory lists and the delete-availability mask derived from
/// the checkpoint ring (History `d` only when `turn - 1` is still rewindable).
pub fn refresh_app_lists(app: &mut App, engine: &EngineState, pack: &StoryPack) {
    let checkpoint_turns: Vec<u32> = engine
        .checkpoints
        .iter()
        .map(|checkpoint| checkpoint.game.turn)
        .collect();
    app.set_lists_with_checkpoints(
        &engine.game.history,
        &engine.game.memories,
        &pack.metadata.initial_state.location,
        &checkpoint_turns,
    );
}

/// Resume only the verified autosave belonging to the loaded Pack.
pub fn restore_autosave(save_store: &SaveStore, pack: &StoryPack) -> Option<EngineState> {
    match resume(save_store, pack) {
        Ok(engine) => engine,
        Err(error) => {
            tracing::warn!(%error, "autosave was not resumed");
            None
        }
    }
}

#[allow(clippy::too_many_arguments)] // host adapter keeps all effect-owned handles explicit
pub fn handle_request(
    request: SaveLoadRequest,
    engine: &mut EngineState,
    app: &mut App,
    pack: &StoryPack,
    save_store: &SaveStore,
    use_director_writer: bool,
    narration_language: story_core::NarrationLanguage,
    cancellation: &mut Option<(story_model::uuid::Uuid, CancellationToken)>,
) {
    match request {
        SaveLoadRequest::Open(mode) => app.open_save_load(
            mode,
            slots(
                save_store,
                &pack.metadata.story_id,
                mode == SaveLoadMode::Save,
            ),
        ),
        SaveLoadRequest::Save { slot_id } => {
            let description = Some(format!(
                "턴 {} — {}",
                engine.game.turn, engine.game.current_scene_id
            ));
            match save_engine_snapshot(save_store, engine, slot_id, description) {
                Ok(()) => app.close_save_load(),
                Err(error) => {
                    app.close_save_load();
                    app.view.error = Some(save_error_view("수동 저장 실패", error));
                }
            }
        }
        SaveLoadRequest::Load { slot_id } => {
            let restored = save_store
                .load(&slot_id)
                .map_err(|error| error.to_string())
                .and_then(|envelope| restore(pack, envelope));
            match restored {
                Ok(mut restored) => {
                    if let Some((_, token)) = cancellation.take() {
                        token.cancel();
                    }
                    restored.use_director_writer = use_director_writer;
                    restored.narration_language = narration_language;
                    *engine = restored;
                    app.close_save_load();
                    refresh_app_lists(app, engine, pack);
                    app.set_view(build_view(engine, pack, None, None));
                    app.follow_story_end();
                }
                Err(error) => {
                    app.close_save_load();
                    app.view.error = Some(save_error_view("저장 불러오기 실패", error));
                }
            }
        }
    }
}

pub fn save_engine_snapshot(
    save_store: &SaveStore,
    engine: &EngineState,
    slot_id: String,
    description: Option<String>,
) -> Result<(), String> {
    let envelope = snapshot(engine, slot_id, description);
    save_store.save(envelope).map_err(|error| error.to_string())
}

pub fn save_error_view(title: &str, message: String) -> DomainErrorView {
    DomainErrorView {
        code: "save_failed".to_string(),
        title_ko: title.to_string(),
        message_ko: message,
        recoverable: true,
    }
}
