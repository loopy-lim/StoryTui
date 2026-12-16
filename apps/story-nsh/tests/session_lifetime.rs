use nsh_core::prelude::{Size, px};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use serde_json::json;
use std::time::Duration;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

#[test]
fn resizing_keeps_generation_alive_but_leaving_discards_it() {
    let root = tempfile::tempdir().unwrap();
    story_nsh::set_root_override(root.path().to_owned());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = runtime.block_on(MockServer::start());
    let choices = json!([
        {"id":"relationship", "label":"먼저 사과한다", "intent":"과거의 침묵을 인정하고 신뢰 회복을 시도한다", "risk":"medium", "preview":"상대의 방어심이 누그러질 수 있다.", "hidden_requirements":[]},
        {"id":"evidence", "label":"편지 날짜를 확인한다", "intent":"봉투에 찍힌 소인과 발송 시점을 대조한다", "risk":"low", "preview":"시간순의 빈틈 하나가 드러난다.", "hidden_requirements":[]},
        {"id":"situation", "label":"창가 자리를 부탁한다", "intent":"조용한 구석 테이블로 이동해 대화를 이어간다", "risk":"medium", "preview":"주변 소음과 시선에서 벗어난다.", "hidden_requirements":[]}
    ]);
    let draft = json!({
        "narration": "The rain stopped outside the cafe. Yuna set down her cup and opened a notebook by the window.",
        "choices": choices,
        "state_patch": story_model::StatePatch::default(),
        "summary": {"facts": [], "unresolved": [], "relationship_changes": [], "knowledge_changes": [], "address_form_changes": [], "important_player_actions": [], "source_history_ids": []}
    });
    let turn = json!({"choices":[{"message":{"role":"assistant","content": draft.to_string()},"finish_reason":"stop"}]});
    runtime.block_on(
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401))
            .up_to_n_times(1)
            .mount(&server),
    );
    runtime.block_on(
        Mock::given(method("POST"))
            .respond_with(move |req: &wiremock::Request| {
                let body = req.body_json::<serde_json::Value>().unwrap();
                if req.url.path().ends_with("/audio/speech") {
                    ResponseTemplate::new(200).set_body_bytes(b"ID3-mock-audio".to_vec())
                } else if body.to_string().contains("번역할 영어 원문") {
                    ResponseTemplate::new(200)
                        .insert_header("content-type", "text/event-stream")
                        .set_body_string(
                            "data: {\"choices\":[{\"delta\":{\"content\":\"미완성 문장\"}}]}\n\n",
                        )
                        .set_delay(Duration::from_millis(900))
                } else if body["stream"] == true {
                    let delta = json!({"choices":[{"delta":{"content": turn["choices"][0]["message"]["content"]}}]});
                    ResponseTemplate::new(200).insert_header("content-type", "text/event-stream")
                        .set_body_string(format!("data: {delta}\n\ndata: [DONE]\n\n"))
                } else {
                    ResponseTemplate::new(200).set_body_json(&turn)
                }
            })
            .mount(&server),
    );
    let settings = json!({"mode":"server", "pipeline":"translate", "base_url": server.uri(), "model":"offline-test", "models":{"translator":"test-translator"}});
    std::fs::write(root.path().join("settings.json"), settings.to_string()).unwrap();
    let mut app = Headless::start(EngineConfig::new(nsh_core::element::Root::of::<
        story_nsh::App,
    >()))
    .unwrap();
    app.wait_for("비가 그친 뒤").unwrap();
    let assets = story_assets::AssetStore::new(&root.path().join("stories/rainy-reunion")).unwrap();
    let mut catalog = assets.load().unwrap();
    assets
        .import_local(
            &mut catalog,
            "window.png",
            include_bytes!("../../../stories/rainy-reunion/images/locations/cafe-namu.png"),
        )
        .unwrap();
    catalog.assets[0].metadata.tags = vec!["notebook".into(), "window".into()];
    catalog.assets[0].metadata.description = "창가에 놓인 수첩".into();
    assets.save(&catalog).unwrap();
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("다시 시도").unwrap();
    app.press("다시 시도").unwrap();
    app.wait_for("번역 중...").unwrap();
    app.press("← 뒤로").unwrap();
    app.wait_for("설정…").unwrap();
    app.wait(Duration::from_millis(1100)).unwrap();
    let saves = story_persistence::SaveStore::open(&root.path().join("saves")).unwrap();
    assert!(saves.list_slots().is_empty());
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("번역 중...").unwrap();
    app.set_viewport(Size {
        width: px(780.0),
        height: px(960.0),
    })
    .unwrap();
    app.wait_for("한국어 번역에 실패했어요").unwrap();
    app.wait_for("text:/^The rain stopped outside the cafe/")
        .unwrap();
    app.wait_for("선택지").unwrap();
    app.wait_for_gone("그만두기", Duration::from_secs(2))
        .unwrap();
    app.wait_for("창가에 놓인 수첩").unwrap();
    app.press("삽화 숨기기").unwrap();
    app.wait_for("삽화 다시 보기").unwrap();
    app.press("← 뒤로").unwrap();
    app.wait_for("설정…").unwrap();
    catalog.assets.clear();
    assets.save(&catalog).unwrap();
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("삽화 다시 보기").unwrap();
    app.press("삽화 다시 보기").unwrap();
    app.wait_for("창가에 놓인 수첩").unwrap();
    app.press("label:이야기 메뉴").unwrap();
    app.press("인물·기억·로어북…").unwrap();
    app.wait_for("서버로 보내 합성").unwrap();
    assert!(
        runtime
            .block_on(server.received_requests())
            .unwrap()
            .iter()
            .all(|r| !r.url.path().ends_with("/audio/speech"))
    );
    app.press("서버로 보내 합성").unwrap();
    app.wait_for("합성 완료").unwrap();
    let requests = runtime.block_on(server.received_requests()).unwrap();
    let speech = requests
        .iter()
        .find(|r| r.url.path().ends_with("/audio/speech"))
        .unwrap()
        .body_json::<serde_json::Value>()
        .unwrap();
    assert!(
        speech["input"]
            .as_str()
            .unwrap()
            .starts_with("The rain stopped")
    );
    assert!(
        requests
            .iter()
            .all(|r| !String::from_utf8_lossy(&r.body).contains("창가에 놓인 수첩"))
    );
    let translations = requests
        .iter()
        .filter_map(|request| {
            let body = request.body_json::<serde_json::Value>().unwrap();
            body.to_string()
                .contains("번역할 영어 원문")
                .then_some(body)
        })
        .collect::<Vec<_>>();
    assert!(!translations.is_empty());
    assert!(
        translations
            .iter()
            .all(|body| body["model"] == "test-translator")
    );
}
