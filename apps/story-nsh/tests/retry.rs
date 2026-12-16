use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use std::{net::TcpListener, time::Duration};
use story_nsh::App;

#[test]
fn unavailable_server_retries_once_and_wait_is_cancellable() {
    let root = tempfile::tempdir().unwrap();
    story_nsh::set_root_override(root.path().to_owned());
    let address = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let settings = serde_json::json!({"mode":"server", "base_url":format!("http://{address}"), "model":"disconnected"});
    std::fs::write(root.path().join("settings.json"), settings.to_string()).unwrap();
    let mut app = Headless::start(EngineConfig::new(nsh_core::element::Root::of::<App>())).unwrap();
    app.wait_for("비가 그친 뒤").unwrap();
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("서버 연결을 다시 시도해요 (1/1)").unwrap();
    app.press("그만두기").unwrap();
    app.wait(Duration::from_millis(1700)).unwrap();
    app.wait_for_gone("다시 시도", Duration::from_millis(200))
        .unwrap();
    app.press("← 뒤로").unwrap();
    app.wait_for("설정…").unwrap();
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("서버 연결을 다시 시도해요 (1/1)").unwrap();
    app.wait_for("다시 시도").unwrap();
    app.wait_for("모델 서버에 연결할 수 없어요").unwrap();
}
