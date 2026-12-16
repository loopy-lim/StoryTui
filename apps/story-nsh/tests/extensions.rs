use nsh_core::{ImageData, picker::PickedFile};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use std::time::Duration;
use story_nsh::App;

#[test]
fn install_review_activate_undo_and_switch_modes() {
    let root = tempfile::tempdir().unwrap();
    story_nsh::set_root_override(root.path().to_owned());
    let mut app = Headless::start(EngineConfig::new(nsh_core::element::Root::of::<App>())).unwrap();
    app.wait_for("비가 그친 뒤").unwrap();
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("선택지").unwrap();
    app.press("진행·모듈").unwrap();
    app.press("자유 채팅").unwrap();
    app.press("변경 사항 적용").unwrap();
    app.wait_for_gone("선택지", Duration::from_secs(2)).unwrap();
    app.press("진행·모듈").unwrap();
    app.press("인터랙티브 소설").unwrap();
    app.press("모듈 관리").unwrap();
    app.on_pick(|_| {
        vec![PickedFile::new(
            "travel.json",
            "application/json",
            ImageData::new(include_bytes!("fixtures/travel-module.json")),
        )]
    });
    app.press("모듈 설치·업데이트…").unwrap();
    app.wait_for("text:/^1. 여행 수첩/").unwrap();
    use nsh_core::prelude::{Size, px};
    app.set_viewport(Size::new(px(360.0), px(680.0))).unwrap();
    app.wait_for("권한 허용하고 켜기").unwrap();
    app.set_viewport(Size::new(px(880.0), px(760.0))).unwrap();
    app.press("권한 허용하고 켜기").unwrap();
    app.press("이 대화").unwrap();
    app.press("변경 사항 적용").unwrap();
    app.wait_for("목적지로 걸어간다").unwrap();
    app.wait_for_gone("보내기", Duration::from_secs(2)).unwrap();
    app.press("접기").unwrap();
    app.wait_for_gone("목적지로 걸어간다", Duration::from_secs(2))
        .unwrap();
    app.press("펼치기").unwrap();
    app.press("목적지로 걸어간다").unwrap();
    app.wait_for("➤ 등대로 걸어간다").unwrap();
    app.wait_for("text:/나침반이 북쪽을 가리킨다/").unwrap();
    app.press("진행·모듈").unwrap();
    app.press("상태·인벤토리").unwrap();
    app.wait_for("compass × 1").unwrap();
    app.press("닫기").unwrap();
    app.press("label:이야기 메뉴").unwrap();
    app.press("이어쓰기").unwrap();
    app.wait_for("나침반 · 2").unwrap();
    app.press("진행·모듈").unwrap();
    app.press("상태·인벤토리").unwrap();
    app.wait_for("compass × 2").unwrap();
    app.press("닫기").unwrap();
    app.press("label:이야기 메뉴").unwrap();
    app.press("되돌리기").unwrap();
    app.wait_for_gone("➤ 등대로 걸어간다", Duration::from_secs(3))
        .unwrap();
    app.press("진행·모듈").unwrap();
    app.press("상태·인벤토리").unwrap();
    app.wait_for("아직 소지품이 없어요.").unwrap();
    app.press("진행 방식").unwrap();
    app.press("선택지 혼합").unwrap();
    app.press("모듈 관리").unwrap();
    app.on_pick(|_| {
        vec![PickedFile::new(
            "lantern.risum",
            "application/octet-stream",
            ImageData::new(include_bytes!("fixtures/lantern.risum")),
        )]
    });
    app.press("모듈 설치·업데이트…").unwrap();
    app.wait_for("text:/^2. 등불/").unwrap();
    app.press("켜기").unwrap();
    app.press("변경 사항 적용").unwrap();
    app.type_text("무엇을 하나요? 자유롭게 써 보세요", "편지")
        .unwrap();
    app.press("보내기").unwrap();
    app.wait_for("➤ 노란 등불").unwrap();
    app.press("진행·모듈").unwrap();
    app.press("상태·인벤토리").unwrap();
    app.wait_for("light × 3").unwrap();
}
