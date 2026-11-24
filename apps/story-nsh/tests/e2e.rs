//! End-to-end tests of the app on the headless engine: the library, a
//! session's opening, free input, the save/load round trip, and settings.
//! The offline built-in provider keeps every step deterministic. The data
//! root override is process-global, so this file owns exactly one test.

use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use story_nsh::App;

fn start() -> Headless {
    Headless::start(EngineConfig::new(nsh_core::element::Root::of::<App>()))
        .expect("the app starts")
}

/// The loop a player makes on a fresh install: the bundled pack is extracted
/// into the data root, opened, played one free-action turn, saved to a slot,
/// loaded back, and the settings page flips the provider mode.
#[test]
fn library_open_play_save_load_and_settings() {
    let root = tempfile::tempdir().expect("temp root");
    story_nsh::set_root_override(root.path().to_path_buf());

    let mut app = start();

    // The library extracted and scanned the bundled starter pack.
    app.wait_for("비가 그친 뒤")
        .expect("the starter pack appears in the library");

    // Opening it starts a session: the opening narration and choices show.
    app.press("비가 그친 뒤").expect("open the pack");
    app.wait_for("선택지").expect("the opening choices render");

    // A free-action turn through the composer.
    app.type_text(
        "무엇을 하나요? 자유롭게 써 보세요",
        "창가 자리로 걸어가 앉는다",
    )
    .expect("type a free action");
    app.press("보내기").expect("send the action");
    app.wait_for("➤ 창가 자리로 걸어가 앉는다")
        .expect("the player's action is echoed before the narration");

    // Save to the first slot.
    app.press("label:이야기 메뉴")
        .expect("open the session menu");
    app.press("저장…").expect("open the save dialog");
    app.wait_for("빈 칸 — 여기에 저장")
        .expect("the empty slot row shows");
    app.press("빈 칸 — 여기에 저장 >> nth=0")
        .expect("save to slot-1");
    let slot = root.path().join("saves").join("slot-1.json");
    assert!(slot.is_file(), "slot-1.json exists at {}", slot.display());

    // Leave to the library (confirming), then reopen: the session resumes
    // from the engine's autosave.
    app.press("label:이야기 메뉴")
        .expect("open the menu to leave");
    app.on_dialog(|_| nsh_testing::DialogAnswer::Press("나가기".to_string()));
    app.press("홈으로").expect("ask to leave");
    app.wait_for("비가 그친 뒤").expect("back at the library");
    app.press("비가 그친 뒤").expect("reopen the pack");
    app.wait_for("text:/^2턴 /")
        .expect("the autosave resumed at turn 2");

    // The saved slot loads over the session.
    app.press("label:이야기 메뉴")
        .expect("open the session menu");
    app.press("불러오기…").expect("open the load dialog");
    app.wait_for("text:/^턴 2 — cafe-reunion/")
        .expect("the occupied slot row shows");
    app.press("text:/^턴 2 — cafe-reunion/")
        .expect("load slot-1");
    app.wait_for_gone("불러오기", std::time::Duration::from_secs(3))
        .expect("the load dialog closed");

    // Settings open over the library and persist a mode change.
    app.press("label:이야기 메뉴")
        .expect("open the menu to leave");
    app.press("홈으로").expect("leave to the library");
    app.wait_for("설정…").expect("back at the library");
    app.press("설정…").expect("open settings");
    app.wait_for("생성 방식")
        .expect("the settings page renders");

    // Flip the provider mode: the change applies and persists.
    app.press("오프라인 내장 엔진")
        .expect("open the provider select");
    app.press("로컬 서버 (OpenAI 호환)")
        .expect("pick the server mode");
    app.wait_for("서버 주소")
        .expect("the server fields show in server mode");
    let settings = std::fs::read_to_string(root.path().join("settings.json"))
        .expect("settings were persisted once changed");
    assert!(
        settings.contains("\"server\""),
        "the server mode is stored: {settings}"
    );
}
