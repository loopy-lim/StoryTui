use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use story_core::engine::{AUTOSAVE_SLOT, EngineState};
use story_model::{SAVE_SCHEMA_VERSION, SaveEnvelope, StoryPack};
use story_persistence::{CHECKSUM_ALGORITHM, SaveError, SaveStore, SlotMeta, checksum::hex_sha256};
use tokio::sync::oneshot;

pub const MANUAL_SLOTS: [&str; 3] = ["slot-1", "slot-2", "slot-3"];

pub fn autosave_slot(story_id: &str) -> String {
    format!("autosave-{}", &hex_sha256(story_id.as_bytes())[..32])
}

pub fn snapshot(
    engine: &EngineState,
    slot_id: String,
    description: Option<String>,
) -> SaveEnvelope {
    let game = &engine.game;
    SaveEnvelope {
        save_schema_version: SAVE_SCHEMA_VERSION,
        engine_version: env!("CARGO_PKG_VERSION").to_owned(),
        story_id: game.story_id.clone(),
        story_version: game.story_version.clone(),
        pack_schema_version: game.pack_schema_version.clone(),
        slot_id,
        description,
        saved_at: story_model::chrono::Utc::now(),
        chapter_label: game.current_chapter.clone(),
        scene_label: game.current_scene_id.clone(),
        checksum_algorithm: CHECKSUM_ALGORITHM.to_owned(),
        payload_checksum: String::new(),
        payload: engine.snapshot_payload(),
    }
}

pub fn restore(pack: &StoryPack, envelope: SaveEnvelope) -> Result<EngineState, String> {
    let metadata = &pack.metadata;
    if envelope.story_id != metadata.story_id
        || envelope.story_version != metadata.story_version
        || envelope.pack_schema_version != metadata.schema_version
        || std::iter::once(&envelope.payload.stable_state)
            .chain(&envelope.payload.undo_stack)
            .any(|game| {
                game.story_id != metadata.story_id
                    || game.story_version != metadata.story_version
                    || game.pack_schema_version != metadata.schema_version
            })
    {
        return Err("현재 Story Pack과 다른 버전의 저장입니다".to_owned());
    }
    Ok(EngineState::from_snapshot_payload(pack, envelope.payload))
}

pub fn recover_autosave(saves: &SaveStore, pack: &StoryPack) -> Result<EngineState, String> {
    let slot = autosave_slot(&pack.metadata.story_id);
    for generation in 0..story_persistence::json_store::DEFAULT_BAK_GENERATIONS {
        if let Ok(envelope) = saves.load_backup(&slot, generation)
            && envelope.slot_id == slot
            && let Ok(engine) = restore(pack, envelope)
        {
            return Ok(engine);
        }
    }
    Err("이 팩에서 복구할 수 있는 자동 저장 백업이 없어요.".into())
}

pub fn resume(saves: &SaveStore, pack: &StoryPack) -> Result<Option<EngineState>, String> {
    let slot = autosave_slot(&pack.metadata.story_id);
    let envelope = match saves.load(&slot) {
        Ok(envelope) => envelope,
        Err(SaveError::MissingSlot(_)) => match saves.load(AUTOSAVE_SLOT) {
            Ok(envelope) if envelope.story_id == pack.metadata.story_id => envelope,
            Ok(_) | Err(SaveError::MissingSlot(_)) => return Ok(None),
            Err(error) => {
                tracing::warn!(%error, "unreadable legacy autosave left untouched");
                return Ok(None);
            }
        },
        Err(error) => return Err(error.to_string()),
    };
    restore(pack, envelope).map(Some)
}

pub fn slots(saves: &SaveStore, story_id: &str, writing: bool) -> Vec<SlotMeta> {
    let mut existing = saves.list_slots();
    if !writing {
        existing.retain(|slot| slot.story_id == story_id);
        existing.sort_by_key(|slot| std::cmp::Reverse(slot.saved_at));
        return existing;
    }
    MANUAL_SLOTS
        .into_iter()
        .map(|id| {
            existing
                .iter()
                .find(|slot| slot.slot_id == id)
                .cloned()
                .unwrap_or_else(|| {
                    let occupied = saves
                        .slot_path(id)
                        .is_ok_and(|path| path.try_exists().unwrap_or(true));
                    SlotMeta {
                        slot_id: id.to_owned(),
                        story_id: if occupied {
                            "확인할 수 없는 저장".into()
                        } else {
                            String::new()
                        },
                        saved_at: story_model::chrono::Utc::now(),
                        chapter_label: String::new(),
                        scene_label: String::new(),
                        description: None,
                    }
                })
        })
        .collect()
}

type Job = Box<dyn FnOnce() + Send>;

pub struct SaveQueue {
    sender: Option<SyncSender<Job>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl SaveQueue {
    pub fn start() -> Self {
        let (sender, receiver) = sync_channel::<Job>(8);
        let worker = std::thread::Builder::new()
            .name("story-saves".into())
            .spawn(move || {
                for job in receiver {
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
                        tracing::error!("save job panicked");
                    }
                }
            })
            .ok();
        Self {
            sender: Some(sender),
            worker,
        }
    }

    pub fn submit<T: Send + 'static, F: FnOnce() -> Result<T, String> + Send + 'static>(
        &self,
        work: F,
    ) -> impl Future<Output = Result<T, String>> + use<T, F> {
        let (reply, result) = oneshot::channel();
        let queued = self.sender.as_ref().map(|sender| {
            sender.try_send(Box::new(move || {
                let _ = reply.send(work());
            }))
        });
        async move {
            match queued {
                Some(Ok(())) => {}
                Some(Err(TrySendError::Full(_))) => {
                    return Err("저장 요청이 밀려 있어요. 잠시 후 다시 시도해 주세요.".into());
                }
                Some(Err(TrySendError::Disconnected(_))) | None => {
                    return Err("저장 작업자가 중단됐어요. 앱을 다시 시작해 주세요.".into());
                }
            }
            result
                .await
                .map_err(|_| "저장 작업이 중단됐어요".to_owned())?
        }
    }
}

impl Drop for SaveQueue {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
