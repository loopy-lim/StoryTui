//! The character library on the headless engine: the portrait grid, the
//! search, favorites, folders, tags and sort, the details (portrait counts,
//! creator, description) and the character edit. The offline built-in
//! provider keeps everything deterministic. The data root override is
//! process-global, so this file owns exactly one test.

use std::time::Duration;

use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use story_nsh::App;

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn x(app: &Headless, selector: &str) -> f32 {
    app.screen()
        .layout(selector)
        .unwrap_or_else(|error| panic!("{selector}: {error}"))
        .unwrap_or_else(|| panic!("{selector} is not laid out"))
        .bounds
        .origin
        .x
        .0
}

fn shows_every(app: &Headless, texts: &[&str]) {
    for text in texts {
        assert!(
            app.screen().shows(text),
            "{text} should show; on screen: {:?}",
            app.screen().texts()
        );
    }
}

#[test]
fn grid_search_filing_sort_details_and_edit() {
    let root = tempfile::tempdir().unwrap();
    story_nsh::set_root_override(root.path().to_owned());
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    copy_dir(
        &workspace.join("stories/starlight-station"),
        &root.path().join("stories/starlight-station"),
    );
    let mut app = Headless::start(EngineConfig::new(nsh_core::element::Root::of::<App>())).unwrap();
    app.wait_for("비가 그친 뒤").unwrap();
    app.wait_for("별빛 정거장").unwrap();
    app.wait_for("캐릭터 2").unwrap();

    // The grid: one settings button, two portrait cards with their details
    // action, and nothing played yet. Unplayed characters sort by title;
    // the sort tabs re-order them.
    assert_eq!(app.screen().count("설정…").unwrap(), 1);
    assert_eq!(
        app.screen()
            .count("id:card-details-starlight-station")
            .unwrap(),
        1
    );
    assert_eq!(
        app.screen()
            .count("id:card-favorite-starlight-station")
            .unwrap(),
        1
    );
    assert!(app.screen().shows("아직 대화 없음"));
    fn title_order(app: &Headless) -> bool {
        x(app, "text:별빛 정거장") < x(app, "text:비가 그친 뒤")
    }
    assert!(title_order(&app), "별 comes before 비");
    app.press("이름순").unwrap();
    app.settle();
    assert!(title_order(&app));
    app.press("최근 추가순").unwrap();
    app.settle();
    assert!(
        !title_order(&app),
        "added at the same moment, the two keep their pack order"
    );
    app.press("최근 대화순").unwrap();
    app.settle();
    assert!(title_order(&app));

    // The search narrows the grid by name.
    app.type_text("id:library-search", "비가").unwrap();
    app.wait_for("캐릭터 1").unwrap();
    app.wait_for_gone("별빛 정거장", Duration::from_secs(2))
        .unwrap();
    assert!(app.screen().shows("비가 그친 뒤"));
    app.clear("id:library-search").unwrap();
    app.wait_for("캐릭터 2").unwrap();

    // The details: portrait counts, who made it, the description and rooms.
    app.press("id:card-details-rainy-reunion").unwrap();
    app.wait_for("초상화").unwrap();
    shows_every(
        &app,
        &[
            "1장",
            "3개",
            "1개",
            "0항목",
            "0개",
            "만든 사람 없음",
            "설명",
            "대화 방",
            "아직 대화가 없어요",
        ],
    );
    assert!(app.screen().shows(
        "배경은 현재의 서울이다. 초자연적 요소는 없다. 이동과 시간은 현실적인 범위에서 진행한다."
    ));
    app.press("닫기").unwrap();
    app.wait_for_gone("초상화", Duration::from_secs(2)).unwrap();

    // Favorites and the filter chip.
    app.press("id:card-favorite-rainy-reunion").unwrap();
    app.wait_for("label:비가 그친 뒤 즐겨찾기 해제").unwrap();
    app.press("즐겨찾기").unwrap();
    app.wait_for("캐릭터 1").unwrap();
    app.wait_for_gone("별빛 정거장", Duration::from_secs(2))
        .unwrap();
    app.press("전체").unwrap();
    app.wait_for("캐릭터 2").unwrap();

    // A folder and tags, filed from the details, become filter chips.
    app.press("id:card-details-rainy-reunion").unwrap();
    app.wait_for("초상화").unwrap();
    app.type_text("id:filing-folder", "로맨스").unwrap();
    app.submit("id:filing-folder").unwrap();
    app.wait_for("폴더 · 로맨스").unwrap();
    app.type_text("id:filing-tag", "비, 카페").unwrap();
    app.submit("id:filing-tag").unwrap();
    app.wait_for("#비 ×").unwrap();
    app.wait_for("#카페 ×").unwrap();
    app.press("#카페 ×").unwrap();
    app.wait_for_gone("#카페 ×", Duration::from_secs(2))
        .unwrap();
    app.press("닫기").unwrap();
    app.wait_for_gone("초상화", Duration::from_secs(2)).unwrap();
    app.wait_for("폴더 · 로맨스").unwrap();
    app.wait_for("#비").unwrap();
    app.press("#비").unwrap();
    app.wait_for("캐릭터 1").unwrap();
    app.wait_for_gone("별빛 정거장", Duration::from_secs(2))
        .unwrap();
    app.press("전체").unwrap();
    app.wait_for("캐릭터 2").unwrap();
    app.press("폴더 · 로맨스").unwrap();
    app.wait_for("캐릭터 1").unwrap();
    app.press("전체").unwrap();
    app.wait_for("캐릭터 2").unwrap();
    // The search also finds what a character is about (its description).
    app.type_text("id:library-search", "서울").unwrap();
    app.wait_for("캐릭터 1").unwrap();
    app.wait_for_gone("별빛 정거장", Duration::from_secs(2))
        .unwrap();
    app.clear("id:library-search").unwrap();
    app.wait_for("캐릭터 2").unwrap();

    // The search is gone but the filing stays: it is written to the library.
    let index: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.path().join("library.json")).unwrap())
            .unwrap();
    assert_eq!(index["characters"]["rainy-reunion"]["favorite"], true);
    assert_eq!(index["characters"]["rainy-reunion"]["folder"], "로맨스");
    assert_eq!(
        index["characters"]["rainy-reunion"]["tags"],
        serde_json::json!(["비"])
    );

    // The character edit: the name and description go into the pack, the
    // creator, folder and tags into the library.
    app.press("id:card-details-starlight-station").unwrap();
    app.wait_for("초상화").unwrap();
    shows_every(&app, &["0장", "0개", "만든 사람 없음"]);
    app.press("편집…").unwrap();
    app.wait_for("캐릭터 편집").unwrap();
    app.clear("id:edit-name").unwrap();
    app.type_text("id:edit-name", "정거장의 세라").unwrap();
    app.clear("id:edit-description").unwrap();
    app.type_text("id:edit-description", "관제실의 수석 관제사")
        .unwrap();
    app.type_text("id:edit-creator", "달 궤도").unwrap();
    app.type_text("id:edit-folder", "판타지").unwrap();
    app.clear("id:edit-tags").unwrap();
    app.type_text("id:edit-tags", "SF, 우주").unwrap();
    app.press("저장").unwrap();
    app.wait_for_gone("캐릭터 편집", Duration::from_secs(3))
        .unwrap();
    app.wait_for("정거장의 세라").unwrap();
    shows_every(
        &app,
        &[
            "만든 사람 · 달 궤도",
            "폴더 · 판타지",
            "#SF",
            "#우주",
            "관제실의 수석 관제사",
        ],
    );
    app.press("닫기").unwrap();
    app.wait_for_gone("초상화", Duration::from_secs(2)).unwrap();
    app.wait_for_gone("별빛 정거장", Duration::from_secs(2))
        .unwrap();
    assert!(app.screen().shows("정거장의 세라"));
    app.wait_for("폴더 · 판타지").unwrap();
    app.wait_for("#SF").unwrap();
    let pack_dir = root.path().join("stories/starlight-station");
    let pack = story_persistence::PackLoader::load(&pack_dir).unwrap();
    assert_eq!(pack.metadata.title, "정거장의 세라");
    assert_eq!(
        pack.characters
            .values()
            .next()
            .unwrap()
            .description_md
            .as_deref(),
        Some("관제실의 수석 관제사")
    );
    let index: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.path().join("library.json")).unwrap())
            .unwrap();
    assert_eq!(
        index["characters"]["starlight-station"]["creator"],
        "달 궤도"
    );
    assert_eq!(index["characters"]["starlight-station"]["folder"], "판타지");
    assert_eq!(
        index["characters"]["starlight-station"]["tags"],
        serde_json::json!(["SF", "우주"])
    );
}
