use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use serde_json::json;
use story_nsh::App;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

#[test]
fn generate_preview_place_and_cancel_without_sending_story_implicitly() {
    let root = tempfile::tempdir().unwrap();
    story_nsh::set_root_override(root.path().to_owned());
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(MockServer::start());
    rt.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/images/generations"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data":[{"b64_json":PNG}]})),
            )
            .mount(&server),
    );
    let settings = root.path().join("settings.json");
    std::fs::write(
        &settings,
        json!({"images":{"base_url":format!("{}/v1",server.uri()), "style":"watercolor"}})
            .to_string(),
    )
    .unwrap();
    let mut app = Headless::start(EngineConfig::new(nsh_core::element::Root::of::<App>())).unwrap();
    app.wait_for("비가 그친 뒤").unwrap();
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("선택지").unwrap();
    app.press("이미지").unwrap();
    app.press("이미지 생성").unwrap();
    app.press("이미지 생성 설정").unwrap();
    app.type_text("API 키 · 선택", "fixture-image-key").unwrap();
    app.submit("fixture-image-key").unwrap();
    app.press("생성 설정 접기").unwrap();
    app.type_text("그릴 장면을 입력하세요", "달빛 아래 카페")
        .unwrap();
    assert!(rt.block_on(server.received_requests()).unwrap().is_empty());
    app.press("이미지 1장 생성").unwrap();
    app.wait_for("최근 턴에 삽화 넣기…").unwrap();
    let requests = rt.block_on(server.received_requests()).unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].headers["authorization"],
        "Bearer fixture-image-key"
    );
    assert_eq!(
        requests[0].body_json::<serde_json::Value>().unwrap(),
        json!({"model":"gpt-image-1","prompt":"watercolor, 달빛 아래 카페","size":"1024x1024","n":1})
    );
    assert!(
        !std::fs::read_to_string(settings)
            .unwrap()
            .contains("fixture-image-key")
    );
    let assets = story_assets::AssetStore::new(&root.path().join("stories/rainy-reunion")).unwrap();
    let catalog = assets.load().unwrap();
    let generated = catalog
        .assets
        .iter()
        .find(|a| a.name.starts_with("생성 이미지"))
        .unwrap();
    assert!(generated.mime.starts_with("image/"));
    app.press("최근 턴에 삽화 넣기…").unwrap();
    app.press("text:/^1문단 ·/").unwrap();
    app.wait_for(&generated.name).unwrap();
    rt.block_on(server.reset());
    rt.block_on(
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(30)))
            .mount(&server),
    );
    app.press("이미지").unwrap();
    app.press("이미지 생성").unwrap();
    app.press("새 이미지 생성").unwrap();
    app.press("생성 취소").unwrap();
    app.wait_for("요청을 취소했어요. 서버 작업은 계속될 수 있어요.")
        .unwrap();
    assert_eq!(assets.load().unwrap().assets.len(), catalog.assets.len());
    let sd = rt.block_on(MockServer::start());
    rt.block_on(
        Mock::given(method("GET"))
            .and(path("/sdapi/v1/sd-models"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!([{"title":"local-style"}])),
            )
            .mount(&sd),
    );
    rt.block_on(
        Mock::given(method("POST"))
            .and(path("/sdapi/v1/txt2img"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"images":[PNG]})))
            .mount(&sd),
    );
    app.press("이미지 생성 설정").unwrap();
    app.press("SD WebUI").unwrap();
    app.clear("text:http://127.0.0.1:7860").unwrap();
    app.type_text("text:https://api.openai.com/v1", &sd.uri())
        .unwrap();
    app.submit(&format!("text:{}", sd.uri())).unwrap();
    app.press("이미지 서버 모델 목록").unwrap();
    app.wait_for("local-style").unwrap();
    app.press("local-style").unwrap();
    app.type_text("제외할 요소", "blur").unwrap();
    app.submit("blur").unwrap();
    app.press("이미지 1장 생성").unwrap();
    app.wait_for("최근 턴에 삽화 넣기…").unwrap();
    let requests = rt.block_on(sd.received_requests()).unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|r| !r.headers.contains_key("authorization"))
    );
    let body = requests[1].body_json::<serde_json::Value>().unwrap();
    assert_eq!(
        body["override_settings"]["sd_model_checkpoint"],
        "local-style"
    );
    assert_eq!(body["negative_prompt"], "blur");
    assert_eq!(body["seed"], -1);
    assert_eq!(body["steps"], 24);
    assert_eq!(body["width"], 1024);
}
