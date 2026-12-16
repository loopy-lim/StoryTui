use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use serde_json::{Value, json};
use story_nsh::App;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

fn completion(content: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id":"test", "object":"chat.completion", "model":"fixture",
        "choices":[{"index":0,"message":{"role":"assistant","content":content},"finish_reason":"stop"}]
    }))
}

#[test]
fn profile_restores_two_servers_and_routes_the_turn_by_role() {
    let root = tempfile::tempdir().unwrap();
    story_nsh::set_root_override(root.path().to_owned());
    let rt = tokio::runtime::Runtime::new().unwrap();
    let main = rt.block_on(MockServer::start());
    let auxiliary = rt.block_on(MockServer::start());
    let plan = json!({"scene_goal":"카페에서 인사한다", "required_beats":["문을 연다"], "choices":[
        {"id":"c1","label":"떠난 이유를 솔직하게 묻는다","intent":"이별의 원인을 확인한다","risk":"high","hidden_requirements":[],"preview":"과거를 꺼내며 신뢰를 시험한다"},
        {"id":"c2","label":"탁자의 편지를 꺼내 읽어본다","intent":"단서를 찾는다","risk":"low","hidden_requirements":[],"preview":"편지의 날짜를 확인한다"},
        {"id":"c3","label":"대화를 위해 복도로 이동한다","intent":"자리를 바꾼다","risk":"medium","hidden_requirements":[],"preview":"둘만의 시간을 제안한다"}
    ],"end_condition":"scene continues"});
    rt.block_on(
        Mock::given(method("POST"))
            .respond_with(completion(&plan.to_string()))
            .mount(&auxiliary),
    );
    let delta = json!({"choices":[{"delta":{"content":"비가 그친 거리에서 카페의 문을 열었다. 따뜻한 커피 향이 코끝을 스쳤다."}}]});
    let sse = format!("data: {delta}\n\ndata: [DONE]\n\n");
    rt.block_on(
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(sse, "text/event-stream"))
            .mount(&main),
    );
    let settings = root.path().join("settings.json");
    std::fs::write(
        &settings,
        json!({
            "mode": "server", "base_url": main.uri(), "auxiliary_url": auxiliary.uri(),
            "model": "writer", "auxiliary_model": "planner", "pipeline": "director_writer",
            "temperature": 0.8, "sampling": {"stream": false, "max_tokens": 2048, "top_p": 0.95}
        })
        .to_string(),
    )
    .unwrap();
    let mut app = Headless::start(EngineConfig::new(nsh_core::element::Root::of::<App>())).unwrap();
    app.wait_for("설정…").unwrap();
    app.press("설정…").unwrap();
    app.type_text("API 키 · 선택 >> nth=0", "main-fixture")
        .unwrap();
    app.submit("main-fixture").unwrap();
    app.type_text("API 키 · 선택", "aux-fixture").unwrap();
    app.submit("aux-fixture").unwrap();
    app.press("모델 프리셋 관리").unwrap();
    app.type_text("프리셋 이름", "두 서버").unwrap();
    app.press("현재 설정 저장").unwrap();
    app.wait_for("두 서버 불러오기").unwrap();
    app.press("감독 계획 후 집필").unwrap();
    app.press("한국어 단일 생성").unwrap();
    app.press("두 서버 불러오기").unwrap();
    app.wait_for("감독 계획 후 집필").unwrap();
    app.press("← 뒤로").unwrap();
    app.press("비가 그친 뒤").unwrap();
    app.wait_for("선택지").unwrap();
    for (server, model, key) in [
        (&main, "writer", "main-fixture"),
        (&auxiliary, "planner", "aux-fixture"),
    ] {
        let requests = rt.block_on(server.received_requests()).unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].headers["authorization"],
            format!("Bearer {key}")
        );
        let body: Value = requests[0].body_json().unwrap();
        assert_eq!(body["model"], model);
        assert_eq!(body["max_tokens"], 2048);
        assert_eq!(body["temperature"], 0.8, "{model} temperature");
        assert_eq!(body["top_p"], 0.95, "{model} top_p");
    }
    let saved = std::fs::read_to_string(settings).unwrap();
    assert!(!saved.contains("-fixture"));
    assert!(saved.contains("두 서버"));
}
