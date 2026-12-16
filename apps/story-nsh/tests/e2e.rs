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

    let other = story_persistence::PackLoader::load(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stories/starlight-station"),
    )
    .unwrap();
    let saves = story_persistence::SaveStore::open(&root.path().join("saves")).unwrap();
    saves
        .save(story_runtime::saves::snapshot(
            &story_core::engine::EngineState::initial(&other),
            "slot-2".into(),
            Some("별빛 정거장 기록".into()),
        ))
        .unwrap();
    let mut app = start();

    // The library extracted and scanned the bundled starter pack.
    app.wait_for("비가 그친 뒤")
        .expect("the starter pack appears in the library");

    app.press("설정…").expect("open settings before play");
    app.press("한국어 단일 생성").expect("open pipeline select");
    app.press("감독 계획 후 집필")
        .expect("choose two-stage writing");
    app.wait_for_gone("한국어 단일 생성", std::time::Duration::from_secs(3))
        .expect("the pipeline selector closed");
    app.press("← 뒤로").expect("return to the library");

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

    app.settle();
    let top = |app: &Headless, label: &str| {
        let id = app.screen().id(label).unwrap();
        app.screen()
            .layout_nodes()
            .into_iter()
            .find(|n| n.id == id)
            .unwrap()
            .bounds
            .origin
            .y
    };
    let choices = top(&app, "선택지");
    assert!(choices < top(&app, "보내기"));
    app.scroll("id:reading-scroll", nsh_core::prelude::px(-200.0))
        .unwrap();
    assert!(top(&app, "선택지") > choices);
    app.press("맨 아래로 ↓").unwrap();
    app.settle();
    assert_eq!(top(&app, "선택지"), choices);
    app.press("이미지").unwrap();
    app.wait_for("에셋 갤러리").unwrap();
    app.press("닫기").unwrap();

    // Save to the first slot.
    app.press("label:이야기 메뉴")
        .expect("open the session menu");
    app.press("저장…").expect("open the save dialog");
    app.wait_for("빈 칸 — 여기에 저장")
        .expect("the empty slot row shows");
    app.on_dialog(|_| nsh_testing::DialogAnswer::Press("취소".into()));
    app.press("text:/^별빛 정거장 기록/")
        .expect("foreign saves are visibly occupied");
    app.wait_for("빈 칸 — 여기에 저장")
        .expect("cancel keeps the chooser open");
    assert_eq!(
        saves.load("slot-2").unwrap().story_id,
        other.metadata.story_id
    );
    app.press("빈 칸 — 여기에 저장 >> nth=0")
        .expect("save to slot-1");
    let slot = root.path().join("saves").join("slot-1.json");
    app.wait_for_gone("빈 칸 — 여기에 저장", std::time::Duration::from_secs(3))
        .expect("the save dialog closed");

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
    assert!(slot.is_file(), "slot-1.json exists at {}", slot.display());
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
    let pack_id = saves.load("slot-1").unwrap().story_id;
    let autosave = saves
        .slot_path(&story_runtime::saves::autosave_slot(&pack_id))
        .unwrap();
    std::fs::write(&autosave, b"broken").unwrap();
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("자동 저장을 불러오지 못했어요").unwrap();
    app.press("다른 저장 불러오기").unwrap();
    app.wait_for("text:/^턴 2 — cafe-reunion/").unwrap();
    app.press("text:/^턴 2 — cafe-reunion/").unwrap();
    app.wait_for("text:/^2턴 /").unwrap();
    assert_eq!(std::fs::read(&autosave).unwrap(), b"broken");
    app.press("← 뒤로").unwrap();
    app.wait_for("설정…").unwrap();
    app.press("설정…").expect("open settings");
    app.wait_for("생성 방식")
        .expect("the settings page renders");

    // Flip the provider mode: the change applies and persists.
    app.press("오프라인 내장 엔진")
        .expect("open the provider select");
    app.press("OpenAI 호환 서버").expect("pick the server mode");
    app.wait_for("서버 주소")
        .expect("the server fields show in server mode");
    app.press("감독 계획 후 집필")
        .expect("open server pipeline select");
    app.wait_for("영어 집필 후 한국어 번역")
        .expect("the server offers translation");
    let settings = std::fs::read_to_string(root.path().join("settings.json"))
        .expect("settings were persisted once changed");
    assert!(settings.contains("\"director_writer\""));
    assert!(
        settings.contains("\"server\""),
        "the server mode is stored: {settings}"
    );
}
