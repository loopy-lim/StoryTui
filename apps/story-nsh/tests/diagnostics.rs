use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use serde_json::json;
use story_nsh::App;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

#[test]
fn model_discovery_only_probes_the_selected_server_and_does_not_send_prose() {
    let root = tempfile::tempdir().unwrap();
    story_nsh::set_root_override(root.path().to_owned());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = runtime.block_on(MockServer::start());
    let mut models: Vec<_> = (0..50)
        .map(|i| json!({"id":format!("other-{i}")}))
        .collect();
    models.extend([json!({"id":"test-voice"}), json!({"id":"test-writer"})]);
    runtime.block_on(
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":models})))
            .mount(&server),
    );
    let path = root.path().join("settings.json");
    std::fs::write(
        &path,
        json!({"mode":"server", "model":"initial", "base_url":server.uri()}).to_string(),
    )
    .unwrap();
    let mut app = Headless::start(EngineConfig::new(nsh_core::element::Root::of::<App>())).unwrap();
    app.wait_for("설정…").unwrap();
    app.press("설정…").unwrap();
    app.wait_for("연결 확인·모델 목록").unwrap();
    assert!(
        runtime
            .block_on(server.received_requests())
            .unwrap()
            .is_empty()
    );
    app.press("연결 확인·모델 목록").unwrap();
    app.wait_for("서버가 응답했어요.").unwrap();
    app.wait_for("모델 더 보기").unwrap();
    app.type_text("모델 ID 검색", "WRITER").unwrap();
    app.press("test-writer").unwrap();
    app.wait_for("test-writer").unwrap();
    app.press("보조 모델 선택").unwrap();
    app.type_text("모델 ID 검색", "voice").unwrap();
    app.press("test-voice").unwrap();
    app.wait_for("test-voice").unwrap();
    app.wait_for("test-writer").unwrap();
    let requests = runtime.block_on(server.received_requests()).unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|r| r.method.as_str() == "GET" && r.body.is_empty())
    );
}
