use nsh_engine::EngineConfig;
use nsh_testing::{DialogAnswer, Headless};
use std::time::Duration;
use story_nsh::App;

fn menu(app: &mut Headless, action: &str) {
    app.press("label:이야기 메뉴").unwrap();
    app.press(action).unwrap();
}

#[test]
fn writing_tools_preserve_turns_and_require_explicit_submission() {
    let root = tempfile::tempdir().unwrap();
    story_nsh::set_root_override(root.path().to_owned());
    let mut app = Headless::start(EngineConfig::new(nsh_core::element::Root::of::<App>())).unwrap();
    app.wait_for("비가 그친 뒤").unwrap();
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("선택지").unwrap();
    menu(&mut app, "이어쓰기");
    app.wait_for("text:/잠시 정적|창밖 빗소리|컵 가장자리|문 바깥쪽/")
        .unwrap();
    app.wait_for("text:/^1턴 ·/").unwrap();
    menu(&mut app, "행동 제안");
    app.wait_for("text:/최근 일정|봉투의 날짜|자리를 옮겨|메시지 시각/")
        .unwrap();
    app.wait_for("text:/^1턴 ·/").unwrap();
    app.press("보내기").unwrap();
    app.wait_for("text:/^2턴 ·/").unwrap();
    menu(&mut app, "본문 편집…");
    app.press("text:/^2턴 · / >> nth=0").unwrap();
    app.clear("text:/^당신이 /").unwrap();
    app.type_text("수정할 본문", "수첩 사이에서 작은 편지가 떨어졌다.")
        .unwrap();
    app.set_viewport(nsh_core::prelude::Size {
        width: nsh_core::prelude::px(820.0),
        height: nsh_core::prelude::px(1024.0),
    })
    .unwrap();
    app.wait_for("수첩 사이에서 작은 편지가 떨어졌다.").unwrap();
    app.press("수정 적용").unwrap();
    app.wait_for_gone("수정 적용", Duration::from_secs(2))
        .unwrap();
    app.wait_for("수첩 사이에서 작은 편지가 떨어졌다.").unwrap();
    menu(&mut app, "본문 편집…");
    app.press("text:/^2턴 · 수첩/").unwrap();
    app.on_dialog(|_| DialogAnswer::Press("삭제".into()));
    app.press("이 턴부터 삭제…").unwrap();
    app.wait_for("text:/^1턴 ·/").unwrap();
    app.wait_for_gone(
        "수첩 사이에서 작은 편지가 떨어졌다.",
        Duration::from_secs(2),
    )
    .unwrap();
    app.type_text("무엇을 하나요? 자유롭게 써 보세요", "메모를 다시 읽어 본다")
        .unwrap();
    app.press("보내기").unwrap();
    app.wait_for("이전 버전").unwrap();
    app.press("이전 버전").unwrap();
    app.wait_for("수첩 사이에서 작은 편지가 떨어졌다.").unwrap();
    app.press("다음 버전").unwrap();
    app.wait_for_gone(
        "수첩 사이에서 작은 편지가 떨어졌다.",
        Duration::from_secs(2),
    )
    .unwrap();
    menu(&mut app, "되돌리기");
    app.wait_for("text:/^1턴 ·/").unwrap();
    app.press("← 뒤로").unwrap();
    app.wait_for("설정…").unwrap();
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("text:/^1턴 ·/").unwrap();
    app.wait_for("text:/잠시 정적|창밖 빗소리|컵 가장자리|문 바깥쪽/")
        .unwrap();
    app.on_dialog(|_| DialogAnswer::Press("다시 시작".into()));
    menu(&mut app, "처음부터 다시…");
    app.wait_for_gone(
        "text:/잠시 정적|창밖 빗소리|컵 가장자리|문 바깥쪽/",
        Duration::from_secs(3),
    )
    .unwrap();
    app.wait_for("선택지").unwrap();
}
