use std::path::Path;
use story_core::engine::{AUTOSAVE_SLOT, EngineState};
use story_model::StoryPack;
use story_persistence::{PackLoader, SaveStore};
use story_runtime::saves::{SaveQueue, autosave_slot, resume, slots, snapshot};

fn pack(name: &str) -> StoryPack {
    PackLoader::load(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../stories")
            .join(name),
    )
    .unwrap()
}

#[test]
fn pack_autosaves_do_not_overwrite_each_other_or_the_legacy_slot() {
    let root = tempfile::tempdir().unwrap();
    let saves = SaveStore::open(root.path()).unwrap();
    let first = pack("rainy-reunion");
    let second = pack("starlight-station");
    let mut state = EngineState::initial(&first);
    saves
        .save(snapshot(&state, AUTOSAVE_SLOT.into(), None))
        .unwrap();
    assert!(resume(&saves, &first).unwrap().is_some());
    assert!(resume(&saves, &second).unwrap().is_none());
    state.game.revision = 7;
    saves
        .save(snapshot(
            &state,
            autosave_slot(&first.metadata.story_id),
            None,
        ))
        .unwrap();
    saves
        .save(snapshot(
            &EngineState::initial(&second),
            autosave_slot(&second.metadata.story_id),
            None,
        ))
        .unwrap();
    assert_eq!(resume(&saves, &first).unwrap().unwrap().game.revision, 7);
    assert_eq!(
        resume(&saves, &second).unwrap().unwrap().game.story_id,
        second.metadata.story_id
    );
    assert_eq!(
        saves.load(AUTOSAVE_SLOT).unwrap().story_id,
        first.metadata.story_id
    );
}

#[test]
fn backup_recovery_skips_corrupt_copies_and_never_rewrites_the_live_slot() {
    let root = tempfile::tempdir().unwrap();
    let saves = SaveStore::open(root.path()).unwrap();
    let pack = pack("rainy-reunion");
    let id = autosave_slot(&pack.metadata.story_id);
    let mut state = EngineState::initial(&pack);
    for revision in 1..=3 {
        state.game.revision = revision;
        saves.save(snapshot(&state, id.clone(), None)).unwrap();
    }
    let path = saves.slot_path(&id).unwrap();
    std::fs::write(&path, b"truncated").unwrap();
    std::fs::write(path.with_extension("json.bak"), b"damaged").unwrap();
    assert!(resume(&saves, &pack).is_err());
    let recovered = story_runtime::saves::recover_autosave(&saves, &pack).unwrap();
    assert_eq!(recovered.game.revision, 1);
    assert_eq!(std::fs::read(path).unwrap(), b"truncated");
}

#[test]
fn foreign_checkpoint_cannot_be_restored_under_a_matching_header() {
    let first = pack("rainy-reunion");
    let other = pack("starlight-station");
    let mut envelope = snapshot(&EngineState::initial(&first), "slot-1".into(), None);
    envelope
        .payload
        .undo_stack
        .push(EngineState::initial(&other).game);
    assert!(story_runtime::saves::restore(&first, envelope).is_err());
}

#[test]
fn foreign_and_unreadable_slots_are_never_offered_as_empty() {
    let root = tempfile::tempdir().unwrap();
    let saves = SaveStore::open(root.path()).unwrap();
    let pack = pack("rainy-reunion");
    saves
        .save(snapshot(
            &EngineState::initial(&pack),
            "slot-1".into(),
            None,
        ))
        .unwrap();
    std::fs::write(root.path().join("slot-2.json"), b"broken").unwrap();
    let rows = slots(&saves, "other", true);
    assert_eq!(rows[0].story_id, pack.metadata.story_id);
    assert!(!rows[1].story_id.is_empty());
    assert!(rows[2].story_id.is_empty());
    assert!(slots(&saves, "other", false).is_empty());
}

#[tokio::test]
async fn a_panicking_job_does_not_discard_later_requests() {
    let queue = SaveQueue::start();
    let failed = queue.submit(|| -> Result<(), String> { panic!("isolated save failure") });
    let next = queue.submit(|| Ok(42));
    assert!(failed.await.is_err());
    assert_eq!(next.await.unwrap(), 42);
}

#[tokio::test]
async fn queued_restore_reads_last_edit_even_if_save_observers_are_dropped() {
    let root = tempfile::tempdir().unwrap();
    let saves = SaveStore::open(root.path()).unwrap();
    let pack = pack("rainy-reunion");
    let mut state = EngineState::initial(&pack);
    let queue = SaveQueue::start();
    for revision in [1, 2, 3, 1] {
        state.game.revision = revision;
        let envelope = snapshot(&state, autosave_slot(&pack.metadata.story_id), None);
        let writer = saves.clone();
        drop(queue.submit(move || writer.save(envelope).map_err(|error| error.to_string())));
    }
    let restored = queue
        .submit(move || resume(&saves, &pack))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restored.game.revision, 1);
}
