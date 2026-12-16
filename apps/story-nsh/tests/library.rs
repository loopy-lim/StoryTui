use nsh_core::{ImageData, picker::PickedFile};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use story_nsh::App;

#[test]
fn picked_card_is_local_and_duplicate_import_does_not_replace_it() {
    let root = tempfile::tempdir().unwrap();
    story_nsh::set_root_override(root.path().to_owned());
    let mut app = Headless::start(EngineConfig::new(nsh_core::element::Root::of::<App>())).unwrap();
    app.wait_for("비가 그친 뒤").unwrap();
    app.on_pick(|_| vec![PickedFile::new("story.json", "application/json", ImageData::new(r#"{"spec":"chara_card_v2","spec_version":"2.0","data":{"name":"은하수","description":"도서관 사서","first_mes":"오늘은 무슨 책을 찾으세요?","alternate_greetings":["도서관 문이 열렸다."],"character_book":{"entries":[{"keys":["도서관"],"content":"매주 월요일 휴관한다.","enabled":true,"comment":"휴관일"}]}}}"#.as_bytes()))]);
    app.press("카드 가져오기…").unwrap();
    app.wait_for("text:/은하수 · 서재에 추가했어요/").unwrap();
    app.press("카드 가져오기…").unwrap();
    app.wait_for("이미 서재에 있는 카드입니다.").unwrap();
    app.press("은하수").unwrap();
    app.wait_for("시작 인사 선택").unwrap();
    app.press("도서관 문이 열렸다.").unwrap();
    app.wait_for("도서관 문이 열렸다.").unwrap();
    app.wait_for("label:이야기 메뉴").unwrap();
    app.press("label:이야기 메뉴").unwrap();
    app.press("인물·기억·로어북…").unwrap();
    app.wait_for("등장인물").unwrap();
    app.wait_for("매주 월요일 휴관한다.").unwrap();
    app.press("내용 편집").unwrap();
    app.clear("매주 월요일 휴관한다.").unwrap();
    app.type_text("로어북 내용", "매주 화요일 휴관한다.")
        .unwrap();
    app.press("항목 적용").unwrap();
    app.press("이 팩에 로어북 저장").unwrap();
    app.wait_for("팩에 저장했어요. 다시 열면 새 기본값을 사용해요.")
        .unwrap();
    app.press("닫기").unwrap();
    app.press("label:이야기 메뉴").unwrap();
    app.press("에셋 갤러리…").unwrap();
    app.wait_for("이 팩에는 아직 에셋이 없어요.").unwrap();
    app.on_pick(|_| {
        vec![PickedFile::new(
            "cover.png",
            "image/png",
            ImageData::new(include_bytes!(
                "../../../stories/rainy-reunion/images/characters/yuna.png"
            )),
        )]
    });
    app.press("기기에서 추가…").unwrap();
    app.wait_for("cover.png · image/png").unwrap();
    app.press("cover.png · image/png").unwrap();
    app.type_text("장면 설명", "도서관 창가에 앉은 사서")
        .unwrap();
    app.type_text("검색 태그 (쉼표로 구분)", "도서관, 창가")
        .unwrap();
    app.press("더 보기").unwrap();
    app.wait_for("선호도 +1").unwrap();
    app.press("설명 저장").unwrap();
    app.wait_for("text:/^도서관 창가에 앉은 사서$/ >> nth=1")
        .unwrap();
    let pack = std::fs::read_dir(root.path().join("stories"))
        .unwrap()
        .flatten()
        .find(|entry| entry.file_name().to_string_lossy().starts_with("card-"))
        .unwrap();
    let loaded = story_persistence::PackLoader::load(&pack.path()).unwrap();
    assert_eq!(loaded.lorebook.entries[0].content, "매주 화요일 휴관한다.");
    let catalog = story_assets::AssetStore::new(&pack.path())
        .unwrap()
        .load()
        .unwrap();
    assert_eq!(catalog.assets[0].effective().tags, ["도서관", "창가"]);
    assert_eq!(catalog.assets[0].preference, 1);
    app.press("최근 턴에 삽화 넣기…").unwrap();
    app.press("text:/^1문단 · /").unwrap();
    app.wait_for("삽화 숨기기").unwrap();
    app.wait_for("도서관 창가에 앉은 사서").unwrap();
}
