//! Chat rooms on the headless engine: a new chat names a room and picks a
//! greeting, every room keeps its own progress as an ordinary save, and the
//! library switches between rooms without losing any of them. The offline
//! built-in provider keeps every step deterministic. The data root override
//! is process-global, so this file owns exactly one test.

use std::time::Duration;

use nsh_engine::EngineConfig;
use nsh_testing::{DialogAnswer, Headless};
use story_nsh::App;

fn start() -> Headless {
    Headless::start(EngineConfig::new(nsh_core::element::Root::of::<App>()))
        .expect("the app starts")
}

/// One free-action turn through the composer.
fn play_turn(app: &mut Headless, action: &str) {
    app.type_text("무엇을 하나요? 자유롭게 써 보세요", action)
        .unwrap();
    app.press("보내기").unwrap();
    app.wait_for(&format!("➤ {action}")).unwrap();
}

/// Leave the session through its menu, confirming.
fn leave(app: &mut Headless) {
    app.press("label:이야기 메뉴").unwrap();
    app.on_dialog(|_| DialogAnswer::Press("나가기".to_string()));
    app.press("홈으로").unwrap();
    app.wait_for("설정…").unwrap();
    app.wait_for_gone("label:이야기 메뉴", Duration::from_secs(2))
        .unwrap();
}

fn turn_of(root: &std::path::Path, slot: &str) -> u32 {
    let saves = story_persistence::SaveStore::open(&root.join("saves")).unwrap();
    let envelope = saves.load(slot).unwrap();
    assert_eq!(envelope.story_id, "rainy-reunion");
    let engine = story_runtime::saves::restore(
        &story_persistence::PackLoader::load(&root.join("stories/rainy-reunion")).unwrap(),
        envelope,
    )
    .unwrap();
    engine.game.turn
}

#[test]
fn named_rooms_keep_their_own_progress_and_switch_from_the_library() {
    let root = tempfile::tempdir().unwrap();
    story_nsh::set_root_override(root.path().to_owned());
    let autosave = story_runtime::saves::autosave_slot("rainy-reunion");
    let mut app = start();
    app.wait_for("비가 그친 뒤").unwrap();

    // Pressing the character starts a fresh game in its default room; one
    // accepted turn is the room's autosave.
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("선택지").unwrap();
    play_turn(&mut app, "창가 자리로 걸어가 앉는다");
    app.wait_for("text:/^2턴 /").unwrap();
    leave(&mut app);
    assert_eq!(turn_of(root.path(), &autosave), 2);
    app.wait_for("기본 대화 · 방금 전").unwrap();

    // A new chat: the prompt names the room and picks the first scene.
    app.press("id:card-details-rainy-reunion").unwrap();
    app.wait_for("대화 방").unwrap();
    assert!(app.screen().shows("1개"));
    assert!(app.screen().shows("기본 대화"));
    app.press("새 대화…").unwrap();
    app.wait_for("새 대화").unwrap();
    assert!(
        app.screen().matches("text:대화 2").unwrap(),
        "the room is numbered after the existing ones: {:?}",
        app.screen().texts()
    );
    app.clear("id:new-room-name").unwrap();
    app.type_text("id:new-room-name", "카페 두 번째 이야기")
        .unwrap();
    app.press("기본 오프닝").unwrap();
    app.wait_for_gone("기본 오프닝", Duration::from_secs(2))
        .unwrap();
    app.wait_for("선택지").unwrap();
    app.wait_for("text:/^1턴 /").unwrap();
    play_turn(&mut app, "창밖의 비를 바라본다");
    app.wait_for("text:/^2턴 /").unwrap();
    leave(&mut app);

    // The new room is an ordinary save of the pack, named after itself; the
    // default room kept its turn.
    let saves = story_persistence::SaveStore::open(&root.path().join("saves")).unwrap();
    let room = saves
        .list_slots()
        .into_iter()
        .find(|slot| slot.slot_id.starts_with("room-"))
        .expect("the new chat wrote a room save");
    assert_eq!(room.description.as_deref(), Some("카페 두 번째 이야기"));
    assert_eq!(turn_of(root.path(), &autosave), 2);
    assert_eq!(turn_of(root.path(), &room.slot_id), 2);
    assert!(
        app.screen().shows("카페 두 번째 이야기 · 방금 전"),
        "{:?}",
        app.screen().texts()
    );

    // Switching back to the default room resumes its own turn, and the next
    // turn goes to the default room alone.
    app.press("id:card-details-rainy-reunion").unwrap();
    app.wait_for("대화 방").unwrap();
    assert!(app.screen().shows("2개"));
    app.press("기본 대화").unwrap();
    app.wait_for("text:/^2턴 /").unwrap();
    app.wait_for("선택지").unwrap();
    play_turn(&mut app, "주문을 하러 카운터로 간다");
    app.wait_for("text:/^3턴 /").unwrap();
    leave(&mut app);
    assert_eq!(turn_of(root.path(), &autosave), 3);
    assert_eq!(turn_of(root.path(), &room.slot_id), 2);
    app.wait_for("기본 대화 · 방금 전").unwrap();

    // Pressing the character continues the room played last.
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("text:/^3턴 /").unwrap();
    leave(&mut app);

    // A named room can be renamed, then deleted; the default room stays.
    app.press("id:card-details-rainy-reunion").unwrap();
    app.wait_for("대화 방").unwrap();
    app.press("label:대화 방 메뉴").unwrap();
    app.press("이름 변경…").unwrap();
    app.wait_for("id:room-name").unwrap();
    app.clear("id:room-name").unwrap();
    app.type_text("id:room-name", "두 번째 방").unwrap();
    app.press("저장").unwrap();
    app.wait_for("두 번째 방").unwrap();
    app.wait_for_gone("id:room-name", Duration::from_secs(2))
        .unwrap();
    assert_eq!(
        saves.load(&room.slot_id).unwrap().description.as_deref(),
        Some("두 번째 방")
    );
    app.press("label:대화 방 메뉴").unwrap();
    app.on_dialog(|_| DialogAnswer::Press("삭제".to_string()));
    app.press("삭제…").unwrap();
    app.wait_for_gone("두 번째 방", Duration::from_secs(3))
        .unwrap();
    assert!(saves.load(&room.slot_id).is_err());
    assert_eq!(turn_of(root.path(), &autosave), 3);
    assert!(app.screen().shows("1개"));
}
