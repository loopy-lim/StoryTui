#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use story_model::uuid::Uuid;
use story_model::{
    ChatMessage, DirectorRequest, ProviderCapabilities, ProviderError, ProviderHealth, TokenUsage,
    TranslationRequest, TurnRequest, WriterEvent, WriterRequest,
};
use story_provider::{AntigravityConfig, AntigravityProvider, LlmProvider};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

struct TestDir(PathBuf);

impl TestDir {
    fn new(label: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("storytui-agy-test-{label}-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).expect("create test temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write_script(&self, name: &str, body: &str) -> PathBuf {
        let script_path = self.0.join(name);
        fs::write(&script_path, body).expect("write script");
        let mut perms = fs::metadata(&script_path).expect("metadata").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script_path, perms).expect("chmod +x");
        script_path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cfg_for(script: &Path, model: &str) -> AntigravityConfig {
    AntigravityConfig {
        program: script.to_string_lossy().into_owned(),
        model: model.to_string(),
        print_timeout_s: 30,
        translation_model: None,
    }
}

fn sample_turn_json() -> serde_json::Value {
    serde_json::json!({
        "narration": "비가 그치고 골목 끝에 작은 불빛이 켜졌다.",
        "choices": [
            {
                "id": "c1",
                "label": "불빛 쪽으로 걸어간다",
                "intent": "explore",
                "tone": null,
                "target": null,
                "risk": "safe",
                "hidden_requirements": [],
                "preview": null
            }
        ],
        "state_patch": {
            "affection_delta": {},
            "trust_delta": {},
            "tension_delta": {},
            "relationship_transitions": {},
            "set_flags": {},
            "number_delta": {},
            "set_strings": {},
            "inventory_delta": {},
            "add_events": [],
            "next_location": null,
            "next_time_slot": null,
            "proposed_route": null
        },
        "summary": {
            "facts": ["불빛을 발견했다"],
            "unresolved": [],
            "relationship_changes": [],
            "knowledge_changes": [],
            "interpretation": null,
            "address_form_changes": [],
            "important_player_actions": [],
            "source_history_ids": []
        }
    })
}

fn turn_request(generation_id: Uuid, schema: Option<serde_json::Value>) -> TurnRequest {
    TurnRequest {
        generation_id,
        messages: vec![
            ChatMessage {
                role: "system".to_string(),
                content: "SYSTEM_RULE_MARKER".to_string(),
            },
            ChatMessage {
                role: "user".to_string(),
                content: "USER_MOVE_MARKER".to_string(),
            },
            ChatMessage {
                role: "assistant".to_string(),
                content: "ASSISTANT_PRIOR_MARKER".to_string(),
            },
        ],
        model: "mock".to_string(),
        temperature: 0.9,
        top_p: 0.95,
        top_k: 40,
        max_tokens: 2048,
        json_schema: schema,
        frequency_penalty: Some(0.5),
        presence_penalty: Some(0.2),
    }
}

#[test]
fn config_defaults_and_validation_match_contract() {
    let def = AntigravityConfig::default();
    assert_eq!(def.program, "agy");
    assert_eq!(def.model, "");
    assert_eq!(def.print_timeout_s, 600);
    assert_eq!(def.translation_model, None);

    let err = AntigravityProvider::new(def).expect_err("empty model must fail");
    assert_eq!(
        err,
        ProviderError::Unavailable("antigravity: model not set".to_string())
    );

    let empty_prog = AntigravityConfig {
        program: "   ".to_string(),
        model: "gemini-4-hydrogen-high".to_string(),
        ..Default::default()
    };
    assert!(matches!(
        AntigravityProvider::new(empty_prog),
        Err(ProviderError::Unavailable(_))
    ));
}

#[tokio::test]
async fn metadata_and_capabilities_match_contract() {
    let dir = TestDir::new("meta");
    let script = dir.write_script("agy", "#!/bin/sh\nexit 0\n");
    let provider =
        AntigravityProvider::new(cfg_for(&script, "gemini-4-hydrogen-high")).expect("provider");

    assert_eq!(provider.id(), "antigravity");
    assert_eq!(provider.model_name(), "gemini-4-hydrogen-high");
    assert_eq!(
        provider.capabilities(),
        ProviderCapabilities {
            supports_structured_output: true,
            supports_director: true,
            supports_streaming: true,
            supports_translation: true,
        }
    );
}

#[tokio::test]
async fn records_cli_args_schema_file_isolated_cwd_and_prompt_sections() {
    let dir = TestDir::new("args");
    let argv_file = dir.path().join("argv.txt");
    let schema_copy = dir.path().join("captured_schema.json");
    let cwd_file = dir.path().join("cwd.txt");
    let turn_json = sample_turn_json();
    let result_line = serde_json::json!({
        "event": "result",
        "result": {
            "status": "SUCCESS",
            "structured_output": turn_json,
            "usage": {"input_tokens": 12, "output_tokens": 34, "total_tokens": 46}
        }
    });

    let script_body = format!(
        r#"#!/bin/sh
pwd > "{cwd}"
: > "{argv}"
NEXT_SCHEMA=""
for arg in "$@"; do
  printf '%s\n---ARG_SEP---\n' "$arg" >> "{argv}"
  if [ "$NEXT_SCHEMA" = "1" ]; then
    cp "$arg" "{schema_copy}"
    NEXT_SCHEMA=""
  fi
  if [ "$arg" = "--json-schema" ]; then
    NEXT_SCHEMA="1"
  fi
done
printf '%s\n' '{{"event":"init","init":{{"session":"s1"}}}}'
printf '%s\n' '{result}'
"#,
        cwd = cwd_file.display(),
        argv = argv_file.display(),
        schema_copy = schema_copy.display(),
        result = result_line,
    );
    let script = dir.write_script("agy", &script_body);
    let provider =
        AntigravityProvider::new(cfg_for(&script, "gemini-4-hydrogen-high")).expect("provider");

    let custom_schema = serde_json::json!({
        "type": "object",
        "required": ["narration", "choices"]
    });
    let gen_id = Uuid::new_v4();
    let draft = provider
        .generate_turn(
            turn_request(gen_id, Some(custom_schema.clone())),
            CancellationToken::new(),
        )
        .await
        .expect("generate_turn");

    assert_eq!(draft.generation_id, gen_id);
    assert_eq!(
        draft.usage,
        Some(TokenUsage {
            prompt_tokens: 12,
            completion_tokens: 34,
            total_tokens: 46,
        })
    );

    let raw_argv = fs::read_to_string(&argv_file).expect("read argv");
    let args: Vec<&str> = raw_argv
        .split("\n---ARG_SEP---\n")
        .filter(|s| !s.is_empty())
        .collect();
    assert!(!args.contains(&"--dangerously-skip-permissions"));
    assert!(
        args.windows(2)
            .any(|w| w == ["--output-format", "stream-json"])
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--model", "gemini-4-hydrogen-high"])
    );
    assert!(args.windows(2).any(|w| w == ["--print-timeout", "30s"]));

    let prompt_arg = args
        .windows(2)
        .find_map(|w| (w[0] == "-p").then_some(w[1]))
        .expect("-p prompt arg");
    assert!(prompt_arg.contains("## 지침\nSYSTEM_RULE_MARKER"));
    assert!(prompt_arg.contains("## 사용자\nUSER_MOVE_MARKER"));
    assert!(prompt_arg.contains("## 이야기\nASSISTANT_PRIOR_MARKER"));
    assert!(prompt_arg.contains("JSON 스키마에 맞춰 JSON 객체 하나로만 출력하세요."));
    assert!(prompt_arg.contains("도구를 사용하지 마세요."));

    let captured_schema: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&schema_copy).expect("read captured schema"))
            .expect("valid schema json");
    assert_eq!(captured_schema, custom_schema);

    let child_cwd = PathBuf::from(fs::read_to_string(&cwd_file).expect("read cwd").trim());
    assert_ne!(child_cwd, std::env::current_dir().expect("parent cwd"));
    assert!(!child_cwd.exists(), "temp dir must be removed after run");
}

#[tokio::test]
async fn write_stream_emits_agent_response_chunks_in_order_and_ignores_other_steps() {
    let dir = TestDir::new("stream");
    let events = [
        serde_json::json!({"event": "init", "init": {"conversation_id": "c1"}}),
        serde_json::json!({
            "event": "step_update",
            "step_update": {"step_type": "user_input", "state": "DONE", "text_delta": "IGNORED_INPUT"}
        }),
        serde_json::json!({
            "event": "step_update",
            "step_update": {"step_type": "tool", "state": "ACTIVE", "text_delta": "IGNORED_TOOL"}
        }),
        serde_json::json!({
            "event": "step_update",
            "step_update": {"step_type": "agent_response", "state": "ACTIVE", "text_delta": "첫째 문장. "}
        }),
        serde_json::json!({
            "event": "step_update",
            "step_update": {"step_type": "checkpoint", "state": "DONE", "text_delta": "IGNORED_CKPT"}
        }),
        serde_json::json!({
            "event": "step_update",
            "step_update": {"step_type": "agent_response", "state": "ACTIVE", "text_delta": "둘째 문장."}
        }),
        serde_json::json!({
            "event": "step_update",
            "step_update": {"step_type": "agent_response", "state": "DONE", "text_delta": ""}
        }),
        serde_json::json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "response": "첫째 문장. 둘째 문장.",
                "usage": {"input_tokens": 5, "output_tokens": 7, "total_tokens": 12}
            }
        }),
    ];
    let ndjson: String = events
        .iter()
        .map(|v| format!("{v}\n"))
        .collect::<Vec<_>>()
        .join("");
    let script = dir.write_script("agy", &format!("#!/bin/sh\ncat <<'EOF'\n{ndjson}EOF\n"));
    let provider =
        AntigravityProvider::new(cfg_for(&script, "gemini-4-hydrogen-high")).expect("provider");

    let (tx, mut rx) = mpsc::channel(16);
    let gen_id = Uuid::new_v4();
    let finish = provider
        .write_stream(
            WriterRequest {
                generation_id: gen_id,
                messages: vec![ChatMessage {
                    role: "user".to_string(),
                    content: "써 줘".to_string(),
                }],
                model: String::new(),
                temperature: 0.7,
                top_p: 0.9,
                top_k: 0,
                max_tokens: 1000,
                plan_digest: "deadbeef".to_string(),
            },
            tx,
            CancellationToken::new(),
        )
        .await
        .expect("write_stream");

    let mut chunks = Vec::new();
    let mut saw_done = false;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            WriterEvent::Chunk { text } => chunks.push(text),
            WriterEvent::Done { finish_reason, .. } => {
                saw_done = true;
                assert_eq!(finish_reason.as_deref(), Some("stop"));
            }
            WriterEvent::Error { detail } => panic!("unexpected error event: {detail}"),
        }
    }

    assert_eq!(chunks, vec!["첫째 문장. ", "둘째 문장."]);
    assert_eq!(finish.generation_id, gen_id);
    assert_eq!(finish.full_text, chunks.concat());
    assert_eq!(finish.finish_reason.as_deref(), Some("stop"));
    assert!(saw_done);
}

#[tokio::test]
async fn generate_turn_stream_extracts_narration_deltas_and_parses_draft() {
    let dir = TestDir::new("turn-stream");
    let turn_json = sample_turn_json();
    let events = [
        serde_json::json!({"event": "init", "init": {}}),
        serde_json::json!({
            "event": "step_update",
            "step_update": {"step_type": "agent_response", "state": "ACTIVE", "text_delta": "{\"narration\": \"비가 그치고 "}
        }),
        serde_json::json!({
            "event": "step_update",
            "step_update": {"step_type": "agent_response", "state": "ACTIVE", "text_delta": "골목 끝에 작은 불빛이 켜졌다.\", \"choices\": []}"}
        }),
        serde_json::json!({
            "event": "result",
            "result": {
                "status": "SUCCESS",
                "structured_output": turn_json,
                "usage": {"input_tokens": 10, "output_tokens": 20}
            }
        }),
    ];
    let ndjson: String = events.iter().map(|v| format!("{v}\n")).collect();
    let script = dir.write_script("agy", &format!("#!/bin/sh\ncat <<'EOF'\n{ndjson}EOF\n"));
    let provider =
        AntigravityProvider::new(cfg_for(&script, "gemini-4-hydrogen-high")).expect("provider");

    let (tx, mut rx) = mpsc::channel(16);
    let gen_id = Uuid::new_v4();
    let draft = provider
        .generate_turn_stream(turn_request(gen_id, None), tx, CancellationToken::new())
        .await
        .expect("generate_turn_stream");

    let mut streamed = String::new();
    while let Ok(ev) = rx.try_recv() {
        if let WriterEvent::Chunk { text } = ev {
            streamed.push_str(&text);
        }
    }
    assert_eq!(streamed, "비가 그치고 골목 끝에 작은 불빛이 켜졌다.");
    assert_eq!(draft.generation_id, gen_id);
    assert_eq!(draft.narration, "비가 그치고 골목 끝에 작은 불빛이 켜졌다.");
    assert_eq!(
        draft.usage,
        Some(TokenUsage {
            prompt_tokens: 10,
            completion_tokens: 20,
            total_tokens: 30,
        })
    );
}

#[tokio::test]
async fn success_with_fenced_response_and_direct_and_translate_work() {
    let dir = TestDir::new("fenced-and-others");
    let turn_str = serde_json::to_string_pretty(&sample_turn_json()).unwrap();
    let fenced_turn = format!("```json\n{turn_str}\n```");
    let turn_script = dir.write_script(
        "agy-turn",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' '{}'\n",
            serde_json::json!({
                "event": "result",
                "result": {"status": "SUCCESS", "response": fenced_turn}
            })
        ),
    );
    let turn_provider = AntigravityProvider::new(cfg_for(&turn_script, "m1")).expect("provider");
    let gen_id = Uuid::new_v4();
    let draft = turn_provider
        .generate_turn(turn_request(gen_id, None), CancellationToken::new())
        .await
        .expect("fenced turn");
    assert_eq!(draft.generation_id, gen_id);
    assert_eq!(draft.choices.len(), 1);

    let plan_json = serde_json::json!({
        "scene_goal": "재회",
        "choices": [{
            "id": "c1",
            "label": "인사한다",
            "intent": "greet",
            "tone": null,
            "target": null,
            "risk": "safe",
            "hidden_requirements": [],
            "preview": null
        }],
        "end_condition": "next turn"
    });
    let director_script = dir.write_script(
        "agy-dir",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' '{}'\n",
            serde_json::json!({
                "event": "result",
                "result": {"status": "SUCCESS", "structured_output": plan_json}
            })
        ),
    );
    let dir_provider = AntigravityProvider::new(cfg_for(&director_script, "m1")).expect("provider");
    let plan = dir_provider
        .direct(
            DirectorRequest {
                generation_id: gen_id,
                messages: vec![ChatMessage {
                    role: "system".to_string(),
                    content: "plan".to_string(),
                }],
                model: String::new(),
                temperature: 0.7,
                top_p: 0.9,
                top_k: 0,
                max_tokens: 1024,
                json_schema: None,
            },
            CancellationToken::new(),
        )
        .await
        .expect("direct");
    assert_eq!(plan.scene_goal, "재회");

    let trans_script = dir.write_script(
        "agy-trans",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' '{}'\n",
            serde_json::json!({
                "event": "result",
                "result": {
                    "status": "SUCCESS",
                    "response": "번역된 문장입니다.",
                    "usage": {"input_tokens": 3, "output_tokens": 4, "total_tokens": 7}
                }
            })
        ),
    );
    let mut trans_cfg = cfg_for(&trans_script, "m1");
    trans_cfg.translation_model = Some("m-trans".to_string());
    let trans_provider = AntigravityProvider::new(trans_cfg).expect("provider");
    let translated = trans_provider
        .translate(
            TranslationRequest {
                messages: vec![ChatMessage {
                    role: "user".to_string(),
                    content: "Translate this".to_string(),
                }],
                max_tokens: 512,
            },
            CancellationToken::new(),
        )
        .await
        .expect("translate");
    assert_eq!(translated.text, "번역된 문장입니다.");
    assert_eq!(
        translated.usage,
        Some(TokenUsage {
            prompt_tokens: 3,
            completion_tokens: 4,
            total_tokens: 7,
        })
    );
}

#[tokio::test]
async fn error_and_non_success_statuses_map_to_expected_provider_errors() {
    let dir = TestDir::new("errors");

    let error_script = dir.write_script(
        "agy-err",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' '{}'\nexit 1\n",
            serde_json::json!({
                "event": "result",
                "result": {"status": "ERROR", "error": "authentication required"}
            })
        ),
    );
    let p_err = AntigravityProvider::new(cfg_for(&error_script, "m1")).expect("provider");
    let res = p_err
        .generate_turn(turn_request(Uuid::new_v4(), None), CancellationToken::new())
        .await;
    assert_eq!(
        res,
        Err(ProviderError::Unavailable(
            "authentication required".to_string()
        ))
    );

    let canceled_script = dir.write_script(
        "agy-canceled",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' '{}'\n",
            serde_json::json!({
                "event": "result",
                "result": {"status": "CANCELED"}
            })
        ),
    );
    let p_cancel = AntigravityProvider::new(cfg_for(&canceled_script, "m1")).expect("provider");
    assert_eq!(
        p_cancel
            .generate_turn(turn_request(Uuid::new_v4(), None), CancellationToken::new())
            .await,
        Err(ProviderError::Cancelled)
    );

    let interrupted_script = dir.write_script(
        "agy-interrupted",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' '{}'\n",
            serde_json::json!({
                "event": "result",
                "result": {"status": "INTERRUPTED"}
            })
        ),
    );
    let p_int = AntigravityProvider::new(cfg_for(&interrupted_script, "m1")).expect("provider");
    assert_eq!(
        p_int
            .generate_turn(turn_request(Uuid::new_v4(), None), CancellationToken::new())
            .await,
        Err(ProviderError::Protocol(
            "antigravity status INTERRUPTED".to_string()
        ))
    );

    let no_result_script = dir.write_script(
        "agy-no-result",
        "#!/bin/sh\nprintf '%s\\n' '{\"event\":\"init\",\"init\":{}}'\n",
    );
    let p_none = AntigravityProvider::new(cfg_for(&no_result_script, "m1")).expect("provider");
    assert_eq!(
        p_none
            .generate_turn(turn_request(Uuid::new_v4(), None), CancellationToken::new())
            .await,
        Err(ProviderError::Protocol(
            "antigravity: no result event".to_string()
        ))
    );
}

#[tokio::test]
async fn cancellation_kills_child_and_returns_cancelled() {
    let dir = TestDir::new("cancel");
    let pid_file = dir.path().join("child.pid");
    let script = dir.write_script(
        "agy-sleep",
        &format!(
            "#!/bin/sh\necho $$ > \"{}\"\nprintf '%s\\n' '{{\"event\":\"init\",\"init\":{{}}}}'\nexec sleep 30\n",
            pid_file.display()
        ),
    );
    let provider = AntigravityProvider::new(cfg_for(&script, "m1")).expect("provider");

    let cancel = CancellationToken::new();
    let cancel_trigger = cancel.clone();
    let pid_wait = pid_file.clone();
    tokio::spawn(async move {
        for _ in 0..50 {
            if pid_wait.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
        cancel_trigger.cancel();
    });

    let started = std::time::Instant::now();
    let res = provider
        .generate_turn(turn_request(Uuid::new_v4(), None), cancel)
        .await;
    assert_eq!(res, Err(ProviderError::Cancelled));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "cancellation must return promptly"
    );

    let pid_raw = fs::read_to_string(&pid_file).expect("child pid recorded");
    let pid = pid_raw.trim();
    // Give the OS a moment to reap the killed child.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let alive = std::process::Command::new("kill")
        .args(["-0", pid])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(!alive, "child process {pid} must be killed on cancel");
}

#[tokio::test]
async fn list_models_and_health_parse_agy_models_output() {
    let dir = TestDir::new("models");
    let script = dir.write_script(
        "agy",
        r#"#!/bin/sh
if [ "$1" = "models" ]; then
  printf 'gemini-4-hydrogen-high  Gemini 4 Hydrogen (High)\n'
  printf '\n'
  printf 'gemini-4-hydrogen-low   Gemini 4 Hydrogen (Low)\n'
  exit 0
fi
exit 1
"#,
    );

    let ready_provider =
        AntigravityProvider::new(cfg_for(&script, "gemini-4-hydrogen-high")).expect("provider");
    let models = ready_provider.list_models().await.expect("list_models");
    assert_eq!(
        models,
        vec![
            "gemini-4-hydrogen-high".to_string(),
            "gemini-4-hydrogen-low".to_string(),
        ]
    );
    assert_eq!(
        ready_provider.health().await.expect("health"),
        ProviderHealth::Ready
    );

    let misconfigured =
        AntigravityProvider::new(cfg_for(&script, "unknown-model")).expect("provider");
    assert_eq!(
        misconfigured.health().await.expect("health"),
        ProviderHealth::Misconfigured
    );
}

#[tokio::test]
async fn missing_program_returns_unavailable() {
    let dir = TestDir::new("missing");
    let missing_path = dir.path().join("does-not-exist-agy");
    let provider = AntigravityProvider::new(cfg_for(&missing_path, "m1")).expect("provider");

    let turn_res = provider
        .generate_turn(turn_request(Uuid::new_v4(), None), CancellationToken::new())
        .await;
    assert!(matches!(turn_res, Err(ProviderError::Unavailable(_))));

    let models_res = provider.list_models().await;
    assert!(matches!(models_res, Err(ProviderError::Unavailable(_))));

    assert_eq!(
        provider.health().await.expect("health"),
        ProviderHealth::Unavailable
    );
}

#[tokio::test]
async fn timeout_kills_child_and_returns_timeout() {
    let dir = TestDir::new("timeout");
    let pid_file = dir.path().join("child.pid");
    let script = dir.write_script(
        "agy-hang",
        &format!(
            "#!/bin/sh\necho $$ > \"{}\"\nexec sleep 30\n",
            pid_file.display()
        ),
    );
    let mut cfg = cfg_for(&script, "m1");
    cfg.print_timeout_s = 1;
    let provider = AntigravityProvider::new(cfg).expect("provider");

    let res = provider
        .generate_turn(turn_request(Uuid::new_v4(), None), CancellationToken::new())
        .await;
    assert!(matches!(res, Err(ProviderError::Timeout { .. })));

    let pid_raw = fs::read_to_string(&pid_file).expect("child pid recorded");
    let pid = pid_raw.trim();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let alive = std::process::Command::new("kill")
        .args(["-0", pid])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(!alive, "timed-out child process {pid} must be killed");
}
