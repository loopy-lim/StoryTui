//! Strict parser + limited recovery tests (ST-019).
//!
//! The first suite drives the 12 fixtures under `fixtures/parse/` through
//! [`parse_generated_turn`], asserting the Ok/Err outcome and the repair count
//! for each. The second suite covers focused behaviors that are awkward to
//! express as static files (stringified whole-body, no-JSON-object, raw-body
//! redaction in errors).

use story_model::uuid::Uuid;
use story_model::{ProviderError, ProviderHealth};
use story_provider::{
    LlmProvider, MockProvider, MockResponse, parse_generated_choices, parse_generated_turn,
};

// ---------------------------------------------------------------------------
// 12 fixtures
// ---------------------------------------------------------------------------

const F01_VALID: &str = include_str!("fixtures/parse/01_valid.json");
const F02_FENCED: &str = include_str!("fixtures/parse/02_fenced.json");
const F03_TRAILING_COMMA: &str = include_str!("fixtures/parse/03_trailing_comma.json");
const F04_FENCED_AND_TRAILING_COMMA: &str =
    include_str!("fixtures/parse/04_fenced_and_trailing_comma.json");
const F05_PROSE_WRAPPED: &str = include_str!("fixtures/parse/05_prose_wrapped.json");
const F06_UNKNOWN_FIELD_IN_PATCH: &str =
    include_str!("fixtures/parse/06_unknown_field_in_patch.json");
const F07_UNKNOWN_FIELD_AT_TOP: &str = include_str!("fixtures/parse/07_unknown_field_at_top.json");
const F08_INVALID_ENUM_RISK: &str = include_str!("fixtures/parse/08_invalid_enum_risk.json");
const F09_EMPTY_NARRATION: &str = include_str!("fixtures/parse/09_empty_narration.json");
const F10_TOO_MANY_CHOICES: &str = include_str!("fixtures/parse/10_too_many_choices.json");
const F11_ZERO_CHOICES: &str = include_str!("fixtures/parse/11_zero_choices.json");
const F12_MISSING_STATE_PATCH: &str = include_str!("fixtures/parse/12_missing_state_patch.json");

const GID: Uuid = Uuid::nil();

#[track_caller]
fn expect_ok(raw: &str, expected_repairs: usize) -> story_model::GeneratedTurnDraft {
    let outcome = parse_generated_turn(raw, GID).expect("expected parse to succeed");
    assert_eq!(
        outcome.repairs.len(),
        expected_repairs,
        "repair count mismatch (repairs={:?})",
        outcome.repairs
    );
    assert_eq!(
        outcome.draft.generation_id, GID,
        "parser must stamp the request generation_id"
    );
    outcome.draft
}

#[track_caller]
fn expect_err(raw: &str) -> ProviderError {
    match parse_generated_turn(raw, GID) {
        Ok(o) => panic!(
            "expected parse to fail, got Ok with {} repairs",
            o.repairs.len()
        ),
        Err(e) => e,
    }
}

#[test]
fn fixture_01_valid_parses_with_zero_repairs() {
    let d = expect_ok(F01_VALID, 0);
    assert_eq!(d.narration, "비가 그쳤다. 유나가 찻잔을 내려놓는다.");
    assert_eq!(d.choices.len(), 2);
}

#[test]
fn missing_choice_label_uses_player_facing_intent() {
    let mut raw: story_model::serde_json::Value =
        story_model::serde_json::from_str(F01_VALID).expect("valid fixture");
    let first = raw["choices"][0]
        .as_object_mut()
        .expect("choice must be an object");
    first.remove("label");
    first.insert(
        "intent".to_string(),
        story_model::serde_json::Value::String("우산을 유나에게 건넨다".to_string()),
    );

    let outcome = parse_generated_turn(&raw.to_string(), GID).expect("label should recover");
    assert_eq!(outcome.repairs, ["normalized compatible response fields"]);
    assert_eq!(outcome.draft.choices[0].label, "우산을 유나에게 건넨다");
}

#[test]
fn scene_string_alias_is_normalized_to_narration() {
    let mut raw: story_model::serde_json::Value =
        story_model::serde_json::from_str(F01_VALID).expect("valid fixture");
    let object = raw.as_object_mut().expect("turn must be an object");
    let narration = object.remove("narration").expect("narration");
    object.insert("scene".to_string(), narration);

    let outcome = parse_generated_turn(&raw.to_string(), GID).expect("scene alias should recover");
    assert_eq!(outcome.repairs, ["normalized compatible response fields"]);
    assert_eq!(
        outcome.draft.narration,
        "비가 그쳤다. 유나가 찻잔을 내려놓는다."
    );
}

#[test]
fn fixture_02_fenced_parses_with_one_repair() {
    let d = expect_ok(F02_FENCED, 1);
    assert_eq!(d.choices.len(), 1);
}

#[test]
fn fixture_03_trailing_comma_repairs() {
    let d = expect_ok(F03_TRAILING_COMMA, 1);
    assert_eq!(d.narration, "비가 그쳤다. 유나가 찻잔을 내려놓는다.");
}

#[test]
fn choice_only_response_maps_to_safe_compatibility_draft() {
    let raw = r#"{
      "choices": [
        {"id":"c1","label":"손을 잡고 묻는다","intent":"동의를 다시 확인한다","tone":"gentle","target":null,"risk":"safe","hidden_requirements":[],"preview":"대답에 따라 거리가 달라진다"},
        {"id":"c2","label":"문을 잠그자고 제안한다","intent":"둘만의 공간을 만든다","tone":"bold","target":null,"risk":"medium","hidden_requirements":[],"preview":"머물지 떠날지 바로 결정된다"},
        {"id":"c3","label":"숨긴 욕망을 고백한다","intent":"관계를 걸고 솔직해진다","tone":"intense","target":null,"risk":"high","hidden_requirements":[],"preview":"서로의 경계가 분명해진다"}
      ]
    }"#;
    let outcome = parse_generated_choices(raw, GID).expect("choice-only parse");
    assert_eq!(outcome.draft.generation_id, GID);
    assert_eq!(outcome.draft.narration, "선택지 갱신 전용");
    assert_eq!(outcome.draft.choices.len(), 3);
    assert!(outcome.draft.proposed_patch.affection_delta.is_empty());
    assert!(outcome.draft.summary.facts.is_empty());
}

#[test]
fn choice_only_compact_shape_and_numeric_ids_are_normalized() {
    let raw = r#"{
      "choices": [
        {"id":1,"label":"전시회 표를 탁자에 놓는다","intent":"과거 약속을 직접 다룬다","risk":"high","preview":"유나가 표를 받을지 밀어낼지 드러난다"},
        {"label":"마감 시간을 직원에게 확인한다","intent":"남은 대화 시간을 확보한다","risk":"low","preview":"둘에게 정확한 시한이 생긴다"},
        {"label":"함께 우산을 고르자고 제안한다","intent":"카페 밖 다음 행동을 정한다","risk":"medium","preview":"같이 나갈지 여기서 헤어질지 갈린다"}
      ]
    }"#;
    let outcome = parse_generated_choices(raw, GID).expect("compact choices should recover");
    assert_eq!(outcome.draft.choices[0].id, "choice-1");
    assert_eq!(outcome.draft.choices[1].id, "choice-2");
    assert!(
        outcome
            .draft
            .choices
            .iter()
            .all(|choice| choice.tone.is_none())
    );
    assert!(
        outcome
            .draft
            .choices
            .iter()
            .all(|choice| choice.hidden_requirements.is_empty())
    );
}

#[test]
fn choice_only_response_rejects_unknown_top_level_fields() {
    let error = parse_generated_choices(r#"{"choices":[],"narration":"ignored"}"#, GID)
        .expect_err("unknown field must remain a hard error");
    assert!(matches!(error, ProviderError::InvalidGeneration(_)));
}

#[test]
fn fixture_04_fenced_and_trailing_comma_two_repairs() {
    let d = expect_ok(F04_FENCED_AND_TRAILING_COMMA, 2);
    assert_eq!(d.narration, "비가 그쳤다.");
}

#[test]
fn fixture_05_prose_wrapped_locates_json() {
    let d = expect_ok(F05_PROSE_WRAPPED, 1);
    assert_eq!(d.choices.len(), 1);
}

#[test]
fn fixture_06_unknown_field_in_patch_is_rejected_not_dropped() {
    // Hard contract: deny_unknown_fields on StatePatch means an unknown key in
    // state_patch MUST be a hard error, never silently dropped.
    let err = expect_err(F06_UNKNOWN_FIELD_IN_PATCH);
    assert!(
        matches!(err, ProviderError::InvalidGeneration(_)),
        "expected InvalidGeneration, got {err:?}"
    );
    let msg = err.to_string();
    assert!(
        msg.contains("unknown field") || msg.contains("SANITY_SCORE_DELTA"),
        "error should mention the unknown field, got: {msg}"
    );
}

#[test]
fn fixture_07_unknown_field_at_top_level_is_rejected() {
    let err = expect_err(F07_UNKNOWN_FIELD_AT_TOP);
    assert!(matches!(err, ProviderError::InvalidGeneration(_)));
}

#[test]
fn fixture_08_invalid_enum_risk_is_rejected() {
    let err = expect_err(F08_INVALID_ENUM_RISK);
    assert!(matches!(err, ProviderError::InvalidGeneration(_)));
}

#[test]
fn fixture_09_empty_narration_is_rejected() {
    let err = expect_err(F09_EMPTY_NARRATION);
    let msg = err.to_string();
    assert!(
        msg.contains("narration") || msg.contains("empty"),
        "error should mention narration emptiness, got: {msg}"
    );
}

#[test]
fn fixture_10_too_many_choices_is_rejected() {
    let err = expect_err(F10_TOO_MANY_CHOICES);
    assert!(matches!(err, ProviderError::InvalidGeneration(_)));
}

#[test]
fn fixture_11_zero_choices_is_rejected() {
    let err = expect_err(F11_ZERO_CHOICES);
    assert!(matches!(err, ProviderError::InvalidGeneration(_)));
}

#[test]
fn fixture_12_missing_state_patch_is_rejected() {
    let err = expect_err(F12_MISSING_STATE_PATCH);
    assert!(matches!(err, ProviderError::InvalidGeneration(_)));
}

// ---------------------------------------------------------------------------
// focused behaviors
// ---------------------------------------------------------------------------

const VALID_BODY: &str = r#"{
  "narration": "비가 그쳤다.",
  "choices": [
    {"id":"c1","label":"a","intent":"i","tone":null,"target":null,"risk":"safe","hidden_requirements":[],"preview":null}
  ],
  "state_patch": {
    "affection_delta": {},"trust_delta": {},"tension_delta": {},"relationship_transitions": {},
    "set_flags": {},"number_delta": {},"set_strings": {},"inventory_delta": {},"add_events": [],
    "next_location": null,"next_time_slot": null,"proposed_route": null
  },
  "summary": {
    "facts": [],"unresolved": [],"relationship_changes": [],"knowledge_changes": [],
    "interpretation": null,"address_form_changes": [],"important_player_actions": [],
    "source_history_ids": []
  }
}"#;

#[test]
fn korean_enum_labels_from_local_model_are_normalized() {
    let raw = VALID_BODY
        .replace("\"risk\":\"safe\"", "\"risk\":\"낮음\"")
        .replace("\"next_time_slot\": null", "\"next_time_slot\": \"저녁\"");
    let draft = parse_generated_turn(&raw, GID)
        .expect("common Korean enum labels should parse")
        .draft;
    assert_eq!(draft.choices[0].risk, story_model::RiskLevel::Low);
    assert_eq!(
        draft.proposed_patch.next_time_slot,
        Some(story_model::TimeSlot::Evening)
    );
}

#[test]
fn duplicate_choice_labels_are_deduplicated() {
    let raw = VALID_BODY.replace(
        r#"{"id":"c1","label":"a","intent":"i","tone":null,"target":null,"risk":"safe","hidden_requirements":[],"preview":null}"#,
        r#"{"id":"c1","label":"같은 선택","intent":"i","tone":null,"target":null,"risk":"safe","hidden_requirements":[],"preview":null},{"id":"c2","label":"같은 선택","intent":"i","tone":null,"target":null,"risk":"safe","hidden_requirements":[],"preview":null}"#,
    );
    let draft = parse_generated_turn(&raw, GID)
        .expect("duplicate labels should be deduplicated, not rejected")
        .draft;
    assert_eq!(draft.choices.len(), 2);
    assert_ne!(draft.choices[0].label, draft.choices[1].label);
    assert!(
        draft.choices[1].label.contains("(2)"),
        "expected a (2) suffix on the colliding label: {}",
        draft.choices[1].label
    );
}

#[test]
fn legacy_text_choices_are_migrated_without_trusting_on_select_patch() {
    let raw = VALID_BODY.replace(
        r#"{"id":"c1","label":"a","intent":"i","tone":null,"target":null,"risk":"safe","hidden_requirements":[],"preview":null}"#,
        r#"{"text":"조심스럽게 안부를 묻는다.","on_select":"state_patch={\\\"set_flags\\\":{\\\"unsafe\\\":true}}"}"#,
    );
    let draft = parse_generated_turn(&raw, GID)
        .expect("legacy text choice should recover into the safe choice contract")
        .draft;
    assert_eq!(draft.choices[0].id, "choice-1");
    assert_eq!(draft.choices[0].label, "조심스럽게 안부를 묻는다.");
    assert_eq!(draft.choices[0].intent, "조심스럽게 안부를 묻는다.");
    assert_eq!(draft.choices[0].risk, story_model::RiskLevel::Low);
    assert!(draft.proposed_patch.is_empty());
}

#[test]
fn legacy_top_level_patches_alias_is_migrated_once() {
    let raw = VALID_BODY.replace("\"state_patch\"", "\"patches\"");
    let outcome = parse_generated_turn(&raw, GID).expect("known legacy alias should recover");
    assert_eq!(outcome.repairs.len(), 1);
    assert!(outcome.repairs[0].contains("patches"));
    assert!(outcome.draft.proposed_patch.is_empty());
}

#[test]
fn no_json_object_present_is_rejected() {
    let raw = "The model declined to answer. No JSON here.";
    let err = expect_err(raw);
    assert!(matches!(err, ProviderError::InvalidGeneration(_)));
}

#[test]
fn stringified_whole_body_is_unwrapped_and_parsed() {
    // The model sometimes emits the entire JSON object as an escaped string
    // literal (a double-encoding). The parser unwraps one layer and parses.
    let stringified = serde_json::to_string(VALID_BODY).expect("stringify");
    assert!(
        stringified.starts_with('"'),
        "fixture must be a JSON string literal"
    );
    let d = expect_ok(&stringified, 1);
    assert_eq!(d.narration, "비가 그쳤다.");
}

#[test]
fn error_does_not_embed_raw_response_body() {
    // Sanitization contract: the error message must NOT contain the raw body's
    // distinctive prose. We plant a unique marker and assert its absence.
    let marker = "UNIQUE_RAW_MARKER_DO_NOT_LEAK_42";
    let raw = format!("prose {marker} {{ not even valid json }}");
    let err = expect_err(&raw);
    let msg = err.to_string();
    assert!(
        !msg.contains(marker),
        "raw body marker leaked into error message: {msg}"
    );
}

#[test]
fn malformed_unquoted_key_is_rejected_without_raw_parser_body() {
    // A common model failure: Python/object-literal-looking output instead of
    // JSON. The parser must fail cleanly; the host maps its serde detail to a
    // player-safe generic message.
    let raw = r#"{narration: \"깨진 응답\", choices: []}"#;
    let err = expect_err(raw);
    assert!(matches!(err, ProviderError::InvalidGeneration(_)));
    assert!(!err.to_string().contains("깨진 응답"));
}

#[test]
fn malformed_single_quoted_object_is_rejected() {
    let raw = "{'narration': '깨진 응답', 'choices': []}";
    let err = expect_err(raw);
    assert!(matches!(err, ProviderError::InvalidGeneration(_)));
}

#[test]
fn truncated_json_is_classified_as_json_syntax() {
    let raw = &VALID_BODY[..VALID_BODY.len() - 1];
    let err = expect_err(raw);
    assert!(
        err.to_string().contains("json_syntax:"),
        "truncated JSON must be distinguishable from a schema mismatch: {err}"
    );
}

#[test]
fn valid_json_with_non_uuid_history_id_is_discarded_as_advisory_metadata() {
    let raw = VALID_BODY.replace(
        "\"source_history_ids\": []",
        "\"source_history_ids\": [\"turn-one\"]",
    );
    let outcome =
        parse_generated_turn(&raw, GID).expect("advisory history ids must not reject a scene");
    assert!(
        outcome.draft.summary.source_history_ids.is_empty(),
        "unknown aliases are dropped before UUID deserialization"
    );
    assert!(
        outcome
            .repairs
            .iter()
            .any(|repair| repair.contains("normalized compatible")),
        "the tolerant normalization is observable for diagnostics"
    );
}

#[test]
fn bare_dialogue_quotes_are_repaired_without_weakening_the_contract() {
    let raw = VALID_BODY.replace(
        "비가 그쳤다.",
        "유나가 \"괜찮아요\"라고 말한 뒤 찻잔을 내려놓는다.",
    );
    let outcome = parse_generated_turn(&raw, GID).expect("bare dialogue quotes should recover");
    assert_eq!(
        outcome.draft.narration,
        "유나가 \"괜찮아요\"라고 말한 뒤 찻잔을 내려놓는다."
    );
    assert!(
        outcome
            .repairs
            .iter()
            .any(|repair| repair.contains("bare quotes"))
    );
}

#[test]
fn top_level_array_is_rejected_as_invalid_generation() {
    let raw = "[{\"narration\":\"장면\"}]";
    let err = expect_err(raw);
    assert!(matches!(err, ProviderError::InvalidGeneration(_)));
}

#[test]
fn empty_and_null_responses_are_rejected_as_invalid_generation() {
    for raw in ["", "   ", "null", "{}"] {
        let err = expect_err(raw);
        assert!(
            matches!(err, ProviderError::InvalidGeneration(_)),
            "raw response should be invalid: {raw:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// reasoning / thinking blocks (Qwen3, DeepSeek-R1, …)
// ---------------------------------------------------------------------------

#[test]
fn qwen3_thinking_block_with_braces_is_stripped_before_locating_json() {
    // A hybrid reasoning model reasons about the JSON shape *inside* `<think>`,
    // embedding `{`/`}`. The old first-'{'..last-'}' locator captured from the
    // brace inside the thinking, corrupting the slice. Stripping the block first
    // must yield the clean JSON object.
    let raw = format!(
        "<think>장면을 구성한다. 출력은 {{\"narration\": \"...\", \"choices\": [...]}} 형태의 JSON 객체 하나다. \
         선택지는 서로 다른 방향으로 3개. 감정 변화가 있으면 state_patch에 반영한다.</think>\n{VALID_BODY}"
    );
    let outcome = parse_generated_turn(&raw, GID).expect("thinking block must be stripped");
    assert!(
        outcome
            .repairs
            .iter()
            .any(|r| r.contains("reasoning") || r.contains("thinking")),
        "a repair must be recorded: {:?}",
        outcome.repairs
    );
    assert_eq!(outcome.draft.narration, "비가 그쳤다.");
}

#[test]
fn thinking_tag_is_stripped_case_insensitively() {
    let raw = format!("<THINK>사고</THINK>{VALID_BODY}");
    let outcome = parse_generated_turn(&raw, GID).expect("case-insensitive tag stripped");
    assert_eq!(outcome.draft.narration, "비가 그쳤다.");
}

#[test]
fn unclosed_thinking_block_is_rejected_cleanly_without_raw_leak() {
    // Truncated generation: the model opened `<think>` and hit the token cap
    // before closing it or emitting any JSON. The parser must fail cleanly
    // (InvalidGeneration) rather than feed CoT prose to the JSON locator.
    let raw = "<think>장면을 구상 중이다. 유나가 찻잔을 내려놓고";
    let err = expect_err(raw);
    assert!(matches!(err, ProviderError::InvalidGeneration(_)));
}

#[test]
fn json_before_a_trailing_think_block_still_locates() {
    // Some servers splice reasoning after the answer. The JSON must still be
    // located even when thinking (with braces) trails it.
    let raw = format!("{VALID_BODY}\n<think>사후 사고 {{\"x\":1}}</think>");
    let outcome = parse_generated_turn(&raw, GID).expect("JSON before thinking must parse");
    assert_eq!(outcome.draft.narration, "비가 그쳤다.");
}

#[test]
fn non_uuid_history_ids_survive_a_thinking_corrupted_response() {
    // Production log: "UUID parsing failed: invalid character: found `t` at 0"
    // — a non-UUID provenance id (e.g. "turn-1") reached the Uuid deserializer,
    // most likely via a JSON slice corrupted by a leading <think> block whose
    // bare braces threw off the old first-'{'..last-'}' locator. After
    // thinking-strip + balanced locate + the retain guard, bad ids must be
    // discarded and the scene must parse.
    let body = VALID_BODY.replace(
        "\"source_history_ids\": []",
        "\"source_history_ids\": [\"turn-1\", \"turn-2\", \"not-a-uuid\"]",
    );
    let raw = format!(
        "<think>정리하자. 출력은 {{\"narration\":...}} 형태고 source_history_ids에 turn-N 값을 둔다.</think>\n{body}"
    );
    let outcome =
        parse_generated_turn(&raw, GID).expect("bad provenance ids must be discarded, not fatal");
    assert!(
        outcome.draft.summary.source_history_ids.is_empty(),
        "non-UUID provenance ids must be dropped: {:?}",
        outcome.draft.summary.source_history_ids
    );
}

// ---------------------------------------------------------------------------
// integration: MockProvider + recovery path (Draft is pre-parsed)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mock_draft_round_trips_through_parser() {
    // The Mock hands back a Draft directly (it does NOT go through recovery —
    // that's by design). This test confirms the two paths compose: serializing
    // a draft and re-parsing it yields an equivalent draft (0 repairs).
    let original = story_model::GeneratedTurnDraft {
        generation_id: GID,
        narration: "비가 그쳤다.".to_string(),
        choices: vec![story_model::Choice {
            id: "c1".to_string(),
            label: "a".to_string(),
            intent: "i".to_string(),
            tone: None,
            target: None,
            risk: story_model::RiskLevel::Safe,
            hidden_requirements: vec![],
            preview: None,
        }],
        proposed_patch: story_model::StatePatch::default(),
        summary: story_model::TurnSummary {
            facts: vec![],
            unresolved: vec![],
            relationship_changes: vec![],
            knowledge_changes: vec![],
            interpretation: None,
            address_form_changes: vec![],
            important_player_actions: vec![],
            source_history_ids: vec![],
        },
        usage: None,
        narration_source_en: None,
    };

    let provider = MockProvider::new("mock").with(MockResponse::Draft(original.clone()));
    let draft = provider
        .generate_turn(
            story_model::TurnRequest {
                generation_id: GID,
                messages: vec![],
                model: "m".to_string(),
                temperature: 0.0,
                top_p: 1.0,
                top_k: 0,
                max_tokens: 1,
                json_schema: None,
                frequency_penalty: None,
                presence_penalty: None,
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .expect("draft");
    assert_eq!(draft, original);
    let _ = provider.health().await; // keep ProviderHealth import meaningful
    let _ = ProviderHealth::Ready;
}
