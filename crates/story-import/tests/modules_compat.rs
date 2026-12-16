use std::collections::BTreeMap;

use story_import::modules::{Module, TriggerStage, parse};
use story_import::risum::RPACK_DECODE;
use story_model::LorebookEntry;

fn rpack_encode(original: u8) -> u8 {
    let mut table = [0_u8; 256];
    for (encoded, orig) in RPACK_DECODE.iter().enumerate() {
        table[*orig as usize] = encoded as u8;
    }
    table[original as usize]
}

fn encode_risum(json: &str) -> Vec<u8> {
    let mut out = vec![0x6F, 0x00];
    let payload: Vec<u8> = json.as_bytes().iter().map(|b| rpack_encode(*b)).collect();
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    out.push(0x00);
    out
}

#[test]
fn public_api_end_to_end_korean_risum_module() {
    let json = r#"{
        "type": "risuModule",
        "module": {
            "name": "호감도 시스템",
            "id": "affection-kr-v1",
            "description": "대화에 따라 호감도를 추적합니다.",
            "prompt": "응답 끝에 [호감도:+N] 형식으로 변화를 적으세요.",
            "lorebook": [
                {
                    "key": "선물, 꽃다발",
                    "secondkey": "생일",
                    "selective": true,
                    "insertorder": 20,
                    "comment": "생일 선물 규칙",
                    "content": "{{char}}는 생일 선물을 받으면 크게 기뻐한다.",
                    "mode": "normal",
                    "alwaysActive": false,
                    "activationPercent": 100
                }
            ],
            "regex": [
                {
                    "comment": "입력 인사 정규화",
                    "in": "^/인사\\s*(.*)$",
                    "out": "반갑게 손을 흔들며 말한다: $1",
                    "type": "editinput",
                    "flag": "g",
                    "ableFlag": true
                },
                {
                    "comment": "출력 호감도 파싱",
                    "in": "\\[호감도:([+-]?\\d+)\\]",
                    "out": "{{addvar::호감도::$1}}",
                    "type": "editoutput",
                    "flag": "g",
                    "ableFlag": true
                },
                {
                    "comment": "표시 상태 배지",
                    "in": "\\{\\{상태\\}\\}",
                    "out": "[호감도 {{getvar::호감도}} / {{getvar::단계}}]",
                    "type": "editdisplay",
                    "flag": "g",
                    "ableFlag": true
                }
            ],
            "trigger": [
                {
                    "comment": "초기화",
                    "type": "start",
                    "conditions": [
                        { "type": "var", "var": "호감도", "value": "", "operator": "null" }
                    ],
                    "effect": [
                        { "type": "setvar", "var": "호감도", "operator": "=", "value": "10" }
                    ]
                },
                {
                    "comment": "친밀 단계 승급",
                    "type": "display",
                    "conditions": [
                        { "type": "var", "var": "호감도", "value": "15", "operator": ">=" }
                    ],
                    "effect": [
                        { "type": "setvar", "var": "단계", "operator": "=", "value": "친밀" }
                    ]
                }
            ]
        }
    }"#;

    let bytes = encode_risum(json);
    let module: Module = parse(&bytes).expect("parse real risum");

    assert_eq!(module.name, "호감도 시스템");
    assert_eq!(module.id, "affection-kr-v1");
    assert!(
        module.warnings.is_empty(),
        "warnings: {:?}",
        module.warnings
    );
    assert_eq!(module.lore.len(), 1);
    let lore: &LorebookEntry = &module.lore[0];
    assert_eq!(lore.keys, vec!["선물", "꽃다발"]);
    assert_eq!(lore.secondary_keys, vec!["생일"]);

    let mut vars = BTreeMap::new();
    vars.insert("user".to_string(), "민수".to_string());

    module.run_triggers(TriggerStage::Start, "", &mut vars, "한별");
    assert_eq!(vars.get("호감도").map(String::as_str), Some("10"));

    let user_input = module.input("/인사 안녕 {{char}}!", &mut vars, "한별");
    assert_eq!(user_input, "반갑게 손을 흔들며 말한다: 안녕 한별!");

    let model_output = module.output(
        "{{char}}가 {{user}}를 보며 미소 짓는다. [호감도:+8]",
        &mut vars,
        "한별",
    );
    assert_eq!(model_output, "한별가 민수를 보며 미소 짓는다. ");
    assert_eq!(vars.get("호감도").map(String::as_str), Some("18"));

    let displayed = module.display("{{상태}} 미소가 번진다.", &mut vars, "한별");
    assert_eq!(displayed, "[호감도 18 / 친밀] 미소가 번진다.");

    let expanded = module.expand(
        "{{#when::var::단계::is::친밀}}{{char}}와 {{user}}는 친하다{{:else}}어색하다{{/when}}",
        &mut vars,
        "한별",
    );
    assert_eq!(expanded, "한별와 민수는 친하다");
}

#[test]
fn wrapper_json_nested_conditionals_and_unsupported_warnings() {
    let wrapped = br#"{
        "type": "risuModule",
        "module": {
            "name": "Mixed Safety Module",
            "id": "mix-01",
            "backgroundHTML": "<div>bg</div>",
            "regex": [
                {
                    "comment": "Safe replace",
                    "in": "foo",
                    "out": "bar",
                    "type": "editoutput",
                    "flag": "g",
                    "ableFlag": true
                },
                {
                    "comment": "Unsupported edittrans",
                    "in": "a",
                    "out": "b",
                    "type": "edittrans"
                }
            ],
            "trigger": [
                {
                    "comment": "V2 graph",
                    "type": "output",
                    "conditions": [],
                    "effect": [
                        { "type": "v2Header" },
                        { "type": "v2SetVar", "var": "x", "value": "1" }
                    ]
                },
                {
                    "comment": "Unknown condition fail-closed",
                    "type": "output",
                    "conditions": [
                        { "type": "future_cond", "value": "1" }
                    ],
                    "effect": [
                        { "type": "setvar", "var": "should_not_set", "operator": "=", "value": "1" }
                    ]
                }
            ]
        }
    }"#;

    let module = parse(wrapped).expect("parse wrapped json");
    assert_eq!(module.scripts.len(), 1);
    assert!(module.triggers.is_empty());

    let joined = module.warnings.join("\n");
    assert!(joined.contains("backgroundHTML"), "{joined}");
    assert!(joined.contains("edittrans"), "{joined}");
    assert!(joined.contains("Trigger V2"), "{joined}");
    assert!(joined.contains("fail-closed"), "{joined}");

    let mut vars = BTreeMap::new();
    assert_eq!(module.output("foo", &mut vars, "Aria"), "bar");
    assert!(!vars.contains_key("should_not_set"));

    // Nested `#if` with inner `{{:else}}` does not confuse outer `{{:else}}`.
    let nested = module.expand(
        "{{#if 1}}{{#if 0}}A{{:else}}B{{/if}}{{:else}}C{{/if}}",
        &mut vars,
        "Aria",
    );
    assert_eq!(nested, "B");
}
