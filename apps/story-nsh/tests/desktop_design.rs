//! Desktop layout, custom header, progressive disclosure, switch persistence,
//! and reduced-motion/dark-mode coverage.

use std::time::Duration;

use nsh_core::{
    platform::{Idiom, Os},
    prelude::{Size, px},
};
use nsh_engine::{ColorScheme, EngineConfig, Environment, Root};
use nsh_testing::Headless;
use story_nsh::App;

#[test]
fn desktop_header_settings_disclosure_and_switch_work_in_dark_reduced_motion() {
    let root = tempfile::tempdir().expect("temp root");
    story_nsh::set_root_override(root.path().to_path_buf());

    let environment = Environment {
        os: Os::Linux,
        idiom: Idiom::Desktop,
        color_scheme: ColorScheme::Dark,
        reduce_motion: true,
        ..Environment::default()
    };
    let mut app = Headless::start(EngineConfig {
        viewport: Size::new(px(880.0), px(760.0)),
        environment,
        ..EngineConfig::new(Root::of::<App>())
    })
    .expect("desktop app starts");

    // Library header shows exactly one settings button on desktop.
    app.wait_for("비가 그친 뒤").expect("starter pack loads");
    assert_eq!(app.window_ids().unwrap(), ["main"]);
    assert_eq!(app.screen().count("설정…").unwrap(), 1);

    // Settings: clean 3 sections, hardware keyboard switch persists,
    // and per-role model overrides stay tucked behind progressive disclosure.
    app.press("설정…").expect("open settings");
    app.wait_for("읽기와 문체")
        .expect("reading section renders");
    app.wait_for("하드웨어 키보드 사용")
        .expect("hardware keyboard toggle renders");
    app.press("role:switch")
        .expect("toggle hardware keyboard switch");

    app.press("오프라인 내장 엔진")
        .expect("open provider mode select");
    app.press("OpenAI 호환 서버")
        .expect("switch to server mode");
    app.wait_for("역할별 모델 세부 설정")
        .expect("role model disclosure appears");
    assert!(!app.screen().shows("감독"));
    app.press("열기").expect("expand role models");
    app.wait_for("감독").expect("role model fields expand");
    app.scroll("id:settings-scroll", px(5000.0)).unwrap();
    app.press("자동 배치").unwrap();
    app.press("직접 배치만").unwrap();
    app.scroll("id:settings-scroll", px(-5000.0)).unwrap();
    app.press("접기").expect("collapse role models");
    app.wait_for_gone("감독", Duration::from_secs(2))
        .expect("role model fields collapse");

    // Switch back to built-in so we can open the story deterministically.
    app.press("OpenAI 호환 서버")
        .expect("reopen provider select");
    app.press("오프라인 내장 엔진")
        .expect("return to builtin mode");
    let saved =
        std::fs::read_to_string(root.path().join("settings.json")).expect("settings persisted");
    assert!(saved.contains("\"manual_images\": true"));
    assert!(
        saved.contains("\"hardware_keyboard\": true"),
        "switch state persisted: {saved}"
    );

    // Return to library and open the story: desktop header shows story title & one menu trigger.
    app.press("← 뒤로").expect("back to library");
    app.wait_for("비가 그친 뒤").expect("library visible");
    app.press("비가 그친 뒤").expect("open story");
    app.wait_for("선택지").expect("opening turn rendered");
    assert_eq!(app.screen().count("label:이야기 메뉴").unwrap(), 1);
    assert!(app.screen().shows("비가 그친 뒤"));

    app.press("label:이야기 메뉴")
        .expect("open grouped session menu");
    app.wait_for("집필 도구")
        .expect("writing tools group shown");
    app.wait_for("기록 · 미디어")
        .expect("journal & media group shown");
}
