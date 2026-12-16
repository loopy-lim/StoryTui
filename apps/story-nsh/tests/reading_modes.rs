use nsh_core::element::Root;
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use std::time::Duration;
use story_nsh::App;

#[test]
fn switching_reading_modes_preserves_the_same_committed_history() {
    let root = tempfile::tempdir().unwrap();
    story_nsh::set_root_override(root.path().to_owned());
    let mut app = Headless::start(EngineConfig::new(Root::of::<App>())).unwrap();
    app.wait_for("비가 그친 뒤").unwrap();
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("선택지").unwrap();
    app.type_text(
        "무엇을 하나요? 자유롭게 써 보세요",
        "빗소리를 잠시 들어 본다",
    )
    .unwrap();
    app.press("보내기").unwrap();
    app.wait_for("text:/^2턴 ·/").unwrap();
    for (current, next) in [
        ("독서", "채팅"),
        ("채팅", "비주얼 노벨"),
        ("비주얼 노벨", "독서"),
    ] {
        app.press("← 뒤로").unwrap();
        app.wait_for("설정…").unwrap();
        app.press("설정…").unwrap();
        app.press(current).unwrap();
        app.press(next).unwrap();
        app.press("← 뒤로").unwrap();
        app.wait_for("비가 그친 뒤").unwrap();
        app.press("비가 그친 뒤").unwrap();
        app.wait_for("text:/^2턴 ·/").unwrap();
        app.wait_for("text:/➤ 빗소리를 잠시 들어 본다/").unwrap();
        if next == "비주얼 노벨" {
            app.wait_for_gone("text:/비가 저녁 내내/", Duration::from_secs(2))
                .unwrap();
            app.press("이전 장면 보기 / 접기").unwrap();
        }
        app.wait_for("text:/비가 저녁 내내/").unwrap();
    }
}
