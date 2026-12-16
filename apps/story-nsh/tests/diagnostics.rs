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
    runtime.block_on(
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"data":[{"id":"test-voice"},{"id":"test-writer"}]})),
            )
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
    app.press("test-writer").unwrap();
    app.wait_for("text:/^test-writer$/ >> nth=1").unwrap();
    let requests = runtime.block_on(server.received_requests()).unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|r| r.method.as_str() == "GET" && r.body.is_empty())
    );
}
