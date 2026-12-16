//! Standalone safe RisuAI module compatibility engine.
//!
//! Parses RisuAI modules from real `.risum` legacy binaries (rpack-encoded
//! containers), RisuAI JSON wrappers (`{"type":"risuModule","module":{...}}`),
//! and direct module / `customscript` / `triggerscript` JSON objects into a
//! serializable [`Module`] value, then runs bounded text-only compatibility
//! hooks:
//! - [`Module::input`] — `input` triggers -> `editinput` regexes -> CBS expansion
//! - [`Module::output`] — `output` triggers -> `editoutput` regexes -> CBS expansion
//! - [`Module::display`] — `display` triggers -> `editdisplay` regexes -> CBS expansion
//! - [`Module::expand`] — bounded CBS expression and variable expansion
//!
//! Safety guarantees:
//! - Never executes Lua, JavaScript, HTML/CSS, or network calls.
//! - Every unsupported or unsafe construct (`cjs`, `lowLevelAccess`, `mcp`,
//!   `backgroundEmbedding`, `triggerlua`, `triggercode`, LLM/network trigger
//!   effects, HTML/JS regex replacements, unsafe CBS macros) is explicitly
//!   reported in [`Module::warnings`].
//! - All CBS nesting, step counts, regex compilations, match counts, and output
//!   lengths are strictly bounded.

mod cbs;
mod regex_script;
mod trigger;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use story_model::{LorebookEntry, LorebookLogic, LorebookPosition};

use crate::risum::extract_risum_payload;

pub use cbs::{MAX_CBS_DEPTH, MAX_CBS_STEPS, MAX_OUTPUT_BYTES};
pub use regex_script::{MAX_REGEX_SCRIPTS, RegexScript, ScriptStage};
pub use trigger::{
    CompareOperator, ExistsMode, MAX_TRIGGERS, Trigger, TriggerCondition, TriggerEffect,
    TriggerStage, VarOperator,
};

/// Parsed, self-contained safe RisuAI module.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Module {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub namespace: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub lore: Vec<LorebookEntry>,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub scripts: Vec<RegexScript>,
    #[serde(default)]
    pub triggers: Vec<Trigger>,
}

/// Parse a RisuAI module from either a `.risum` legacy binary container or
/// UTF-8 JSON (wrapped `{"type":"risuModule","module":{...}}` or direct module
/// JSON with `lorebook`, `regex`/`customscript`, `trigger`/`triggerscript`).
pub fn parse(bytes: &[u8]) -> Result<Module, String> {
    if bytes.is_empty() {
        return Err("RisuAI module input is empty".to_string());
    }

    let (json_bytes, binary_asset_count) = if bytes[0] == 0x6F {
        extract_risum_payload(bytes)?
    } else {
        (strip_utf8_bom(bytes).to_vec(), 0)
    };

    let root: Value = serde_json::from_slice(&json_bytes)
        .map_err(|e| format!("Failed to parse RisuAI module JSON: {e}"))?;

    let module_obj = unwrap_module_object(&root)?;
    parse_module_object(module_obj, binary_asset_count)
}

impl Module {
    /// Run the input pipeline: `input` triggers -> `editinput` regex scripts ->
    /// bounded CBS expansion.
    pub fn input(
        &self,
        text: &str,
        vars: &mut BTreeMap<String, String>,
        character: &str,
    ) -> String {
        self.run_stage(
            TriggerStage::Input,
            ScriptStage::Input,
            text,
            vars,
            character,
        )
    }

    /// Run the model-output pipeline: `output` triggers -> `editoutput` regex
    /// scripts -> bounded CBS expansion.
    pub fn output(
        &self,
        text: &str,
        vars: &mut BTreeMap<String, String>,
        character: &str,
    ) -> String {
        self.run_stage(
            TriggerStage::Output,
            ScriptStage::Output,
            text,
            vars,
            character,
        )
    }

    /// Run the display pipeline: `display` triggers -> `editdisplay` regex
    /// scripts -> bounded CBS expansion.
    pub fn display(
        &self,
        text: &str,
        vars: &mut BTreeMap<String, String>,
        character: &str,
    ) -> String {
        self.run_stage(
            TriggerStage::Display,
            ScriptStage::Display,
            text,
            vars,
            character,
        )
    }

    /// Run bounded RisuAI CBS (Curly Braced Syntax) expansion on `text`.
    pub fn expand(
        &self,
        text: &str,
        vars: &mut BTreeMap<String, String>,
        character: &str,
    ) -> String {
        cbs::expand_cbs(text, vars, character)
    }

    /// Explicitly run triggers for a specific lifecycle stage (such as
    /// [`TriggerStage::Start`] or [`TriggerStage::Manual`]).
    pub fn run_triggers(
        &self,
        stage: TriggerStage,
        text: &str,
        vars: &mut BTreeMap<String, String>,
        character: &str,
    ) {
        trigger::execute_triggers(&self.triggers, stage, text, vars, character);
    }

    fn run_stage(
        &self,
        trigger_stage: TriggerStage,
        script_stage: ScriptStage,
        text: &str,
        vars: &mut BTreeMap<String, String>,
        character: &str,
    ) -> String {
        trigger::execute_triggers(&self.triggers, trigger_stage, text, vars, character);
        let after_regex =
            regex_script::apply_scripts(&self.scripts, script_stage, text, vars, character);
        cbs::expand_cbs(&after_regex, vars, character)
    }
}

fn strip_utf8_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

fn unwrap_module_object(root: &Value) -> Result<&Map<String, Value>, String> {
    let obj = root
        .as_object()
        .ok_or_else(|| "RisuAI module root JSON must be an object".to_string())?;

    if let Some(ty) = obj.get("type").and_then(Value::as_str)
        && ty.eq_ignore_ascii_case("risuModule")
    {
        return obj
            .get("module")
            .and_then(Value::as_object)
            .ok_or_else(|| "RisuAI module wrapper is missing a 'module' object".to_string());
    }

    if let Some(inner) = obj.get("module").and_then(Value::as_object)
        && !has_direct_module_fields(obj)
    {
        return Ok(inner);
    }

    Ok(obj)
}

fn has_direct_module_fields(obj: &Map<String, Value>) -> bool {
    const DIRECT_KEYS: &[&str] = &[
        "lorebook",
        "globalLore",
        "lore",
        "regex",
        "customscript",
        "customScripts",
        "trigger",
        "triggers",
        "triggerscript",
        "prompt",
        "systemPrompt",
    ];
    DIRECT_KEYS.iter().any(|k| obj.contains_key(*k))
}

fn parse_module_object(
    obj: &Map<String, Value>,
    binary_asset_count: usize,
) -> Result<Module, String> {
    let mut warnings = Vec::new();

    let name = str_field(obj, "name");
    let id = str_field(obj, "id");
    let description = str_field(obj, "description");
    let namespace = str_field(obj, "namespace");

    // Detect and warn on unsafe or unsupported top-level constructs.
    check_unsafe_top_level(obj, binary_asset_count, &mut warnings);

    // Extract prompt text from recognized module/card prompt fields.
    let prompt = extract_prompt(obj, &mut warnings);

    // Extract lorebook entries from `lorebook`, `globalLore`, and `lore`.
    let mut raw_lore = Vec::new();
    for key in ["lorebook", "globalLore", "lore"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            raw_lore.extend(arr.iter().cloned());
        }
    }
    let lore = parse_lore(&raw_lore, &mut warnings);

    // Extract regex scripts from `regex`, `customscript`, and `customScripts`.
    let mut raw_scripts = Vec::new();
    for key in ["regex", "customscript", "customScripts"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            raw_scripts.extend(arr.iter().cloned());
        }
    }
    let scripts = regex_script::parse_scripts(&raw_scripts, &mut warnings);

    // Extract triggers from `trigger`, `triggers`, and `triggerscript`.
    let mut raw_triggers = Vec::new();
    for key in ["trigger", "triggers", "triggerscript"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            raw_triggers.extend(arr.iter().cloned());
        }
    }
    let triggers = trigger::parse_triggers(&raw_triggers, &mut warnings);

    Ok(Module {
        name,
        id,
        description,
        namespace,
        warnings,
        lore,
        prompt,
        scripts,
        triggers,
    })
}

fn check_unsafe_top_level(
    obj: &Map<String, Value>,
    binary_asset_count: usize,
    warnings: &mut Vec<String>,
) {
    if obj
        .get("cjs")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
    {
        push_unique(
            warnings,
            "Unsupported JavaScript module code ('cjs') ignored; JS execution is disabled"
                .to_string(),
        );
    }

    if obj
        .get("virtualscript")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
    {
        push_unique(
            warnings,
            "Unsupported script field ('virtualscript') ignored; script execution is disabled"
                .to_string(),
        );
    }

    if obj
        .get("lowLevelAccess")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        push_unique(
            warnings,
            "Unsupported 'lowLevelAccess' flag ignored; privileged and network access is disabled"
                .to_string(),
        );
    }

    if let Some(mcp) = obj.get("mcp") {
        let non_empty = match mcp {
            Value::Null => false,
            Value::String(s) => !s.trim().is_empty(),
            Value::Object(map) => !map.is_empty(),
            Value::Array(arr) => !arr.is_empty(),
            Value::Bool(b) => *b,
            Value::Number(_) => true,
        };
        if non_empty {
            push_unique(
                warnings,
                "Unsupported MCP network configuration ('mcp') ignored; network access is disabled"
                    .to_string(),
            );
        }
    }

    for (field, kind) in [
        ("backgroundEmbedding", "HTML/CSS"),
        ("backgroundHTML", "HTML"),
        ("backgroundCSS", "CSS"),
    ] {
        if obj
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        {
            push_unique(
                warnings,
                format!("Unsupported {kind} '{field}' ignored; HTML/CSS execution is disabled"),
            );
        }
    }

    let json_asset_count = obj
        .get("assets")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let total_assets = json_asset_count.max(binary_asset_count);
    if total_assets > 0 {
        push_unique(
            warnings,
            format!(
                "Embedded module assets ({total_assets}) are not loaded by the text module engine"
            ),
        );
    }
}

fn extract_prompt(obj: &Map<String, Value>, warnings: &mut Vec<String>) -> String {
    let mut sections = Vec::new();
    for key in [
        "prompt",
        "systemPrompt",
        "system_prompt",
        "globalNote",
        "replaceGlobalNote",
        "postHistoryInstructions",
    ] {
        if let Some(s) = obj.get(key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                sections.push(trimmed.to_string());
            }
        }
    }
    if let Some(depth_prompt) = obj
        .get("depth_prompt")
        .and_then(Value::as_object)
        .and_then(|dp| dp.get("prompt"))
        .and_then(Value::as_str)
    {
        let trimmed = depth_prompt.trim();
        if !trimmed.is_empty() {
            sections.push(trimmed.to_string());
        }
    }

    let joined = sections.join("\n\n");
    if !joined.is_empty() {
        if let Some(reason) = regex_script::contains_unsafe_html_or_js(&joined) {
            push_unique(
                warnings,
                format!("Module prompt contains unsupported {reason}; HTML/JS is not executed"),
            );
        }
        for cbs_warn in cbs::scan_unsafe_cbs(&joined) {
            push_unique(warnings, format!("Module prompt: {cbs_warn}"));
        }
    }
    joined
}

fn parse_lore(raw_lore: &[Value], warnings: &mut Vec<String>) -> Vec<LorebookEntry> {
    let mut entries = Vec::new();
    let mut folders = 0_usize;
    let mut disabled = 0_usize;
    let mut index = 0_usize;

    for raw in raw_lore {
        let Some(obj) = raw.as_object() else {
            push_unique(
                warnings,
                "Lorebook contains a non-object entry; skipped".to_string(),
            );
            continue;
        };

        let mode = obj
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("normal")
            .trim()
            .to_ascii_lowercase();
        if mode == "folder" {
            folders += 1;
            continue;
        }
        if obj.get("enabled").and_then(Value::as_bool) == Some(false) {
            disabled += 1;
            continue;
        }

        let use_regex = obj
            .get("useRegex")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if use_regex {
            push_unique(
                warnings,
                format!(
                    "Lore entry #{index} uses Risu regex key mode ('useRegex'); treated as literal keys"
                ),
            );
        }

        let content = str_field(obj, "content");
        if let Some(reason) = regex_script::contains_unsafe_html_or_js(&content) {
            push_unique(
                warnings,
                format!(
                    "Lore entry #{index} contains unsupported {reason}; HTML/JS is not executed"
                ),
            );
        }
        for cbs_warn in cbs::scan_unsafe_cbs(&content) {
            push_unique(warnings, format!("Lore entry #{index}: {cbs_warn}"));
        }

        let always_active = obj
            .get("alwaysActive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let constant = always_active || mode == "constant";
        let keys = parse_key_list(obj.get("key").or_else(|| obj.get("keys")));
        let selective = obj
            .get("selective")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let secondary_keys = if selective {
            parse_key_list(obj.get("secondkey").or_else(|| obj.get("secondary_keys")))
        } else {
            Vec::new()
        };

        let insertion_order = obj
            .get("insertorder")
            .or_else(|| obj.get("insertion_order"))
            .and_then(Value::as_i64)
            .unwrap_or(100);

        let case_sensitive = obj
            .get("extentions")
            .or_else(|| obj.get("extensions"))
            .and_then(Value::as_object)
            .and_then(|ext| ext.get("risu_case_sensitive"))
            .and_then(Value::as_bool)
            .or_else(|| obj.get("case_sensitive").and_then(Value::as_bool))
            .unwrap_or(false);

        let probability = obj
            .get("activationPercent")
            .or_else(|| obj.get("probability"))
            .and_then(Value::as_f64)
            .map(|p| p.clamp(0.0, 100.0).round() as u32)
            .unwrap_or(100);

        let comment = obj
            .get("comment")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("risum-{index}"));

        entries.push(LorebookEntry {
            id,
            keys,
            secondary_keys,
            logic: LorebookLogic::AndAny,
            content,
            constant,
            enabled: true,
            insertion_order,
            position: LorebookPosition::BeforeChar,
            case_sensitive,
            probability,
            priority: None,
            comment,
            prevent_recursion: false,
            exclude_recursion: false,
            sticky: 0,
            cooldown: 0,
            delay: 0,
            vectorized: false,
        });
        index += 1;
    }

    if folders > 0 {
        push_unique(
            warnings,
            format!("Skipped {folders} lorebook folder container(s) without content"),
        );
    }
    if disabled > 0 {
        push_unique(
            warnings,
            format!("Skipped {disabled} disabled lorebook entry/entries"),
        );
    }

    entries
}

fn parse_key_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(joined)) => joined
            .split(',')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .collect(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

fn str_field(obj: &Map<String, Value>, key: &str) -> String {
    obj.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn push_unique(warnings: &mut Vec<String>, msg: String) {
    if !warnings.contains(&msg) {
        warnings.push(msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::risum::RPACK_DECODE;

    fn rpack_encode(original: u8) -> u8 {
        let mut encode = [0_u8; 256];
        for (enc, orig) in RPACK_DECODE.iter().enumerate() {
            encode[*orig as usize] = enc as u8;
        }
        encode[original as usize]
    }

    fn build_risum_with_assets(json: &str, assets: &[&[u8]]) -> Vec<u8> {
        let mut bytes = vec![0x6F, 0x00];
        let payload: Vec<u8> = json.as_bytes().iter().map(|b| rpack_encode(*b)).collect();
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&payload);
        for asset in assets {
            bytes.push(0x01);
            let encoded: Vec<u8> = asset.iter().map(|b| rpack_encode(*b)).collect();
            bytes.extend_from_slice(&(encoded.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&encoded);
        }
        bytes.push(0x00);
        bytes
    }

    #[test]
    fn parses_real_risum_binary_with_lore_regex_triggers_and_assets() {
        let json = r#"{
            "type": "risuModule",
            "module": {
                "name": "RPG Status Engine",
                "id": "mod-rpg-01",
                "description": "Tracks HP and cleans status tags",
                "namespace": "rpg",
                "prompt": "Always include [HP:N] at the end for {{char}}.",
                "lorebook": [
                    {
                        "key": "potion, elixir",
                        "secondkey": "heal",
                        "selective": true,
                        "insertorder": 50,
                        "comment": "Healing items",
                        "content": "Potions restore 25 HP.",
                        "mode": "normal",
                        "alwaysActive": false,
                        "extentions": { "risu_case_sensitive": true },
                        "activationPercent": 80
                    },
                    {
                        "key": "",
                        "content": "World law: magic drains stamina.",
                        "mode": "constant",
                        "insertorder": 10
                    },
                    {
                        "key": "",
                        "content": "",
                        "mode": "folder"
                    }
                ],
                "regex": [
                    {
                        "comment": "Capture HP from output",
                        "in": "\\[HP:(\\d+)\\]",
                        "out": "{{setvar::hp::$1}}",
                        "type": "editoutput",
                        "flag": "g",
                        "ableFlag": true
                    },
                    {
                        "comment": "Format display badge",
                        "in": "\\*([^*]+)\\*",
                        "out": "[$1]",
                        "type": "editdisplay",
                        "flag": "g",
                        "ableFlag": true
                    }
                ],
                "trigger": [
                    {
                        "comment": "Warn when HP low",
                        "type": "display",
                        "conditions": [
                            { "type": "var", "var": "hp", "value": "30", "operator": "<=" }
                        ],
                        "effect": [
                            { "type": "setvar", "var": "state", "operator": "=", "value": "critical" }
                        ]
                    }
                ],
                "assets": [["icon", "", "png"]]
            }
        }"#;

        let binary = build_risum_with_assets(json, &[b"fake-png-bytes"]);
        let module = parse(&binary).expect("parse risum");

        assert_eq!(module.name, "RPG Status Engine");
        assert_eq!(module.id, "mod-rpg-01");
        assert_eq!(
            module.prompt,
            "Always include [HP:N] at the end for {{char}}."
        );
        assert_eq!(module.lore.len(), 2);
        assert_eq!(module.lore[0].keys, vec!["potion", "elixir"]);
        assert_eq!(module.lore[0].secondary_keys, vec!["heal"]);
        assert!(module.lore[0].case_sensitive);
        assert_eq!(module.lore[0].probability, 80);
        assert!(module.lore[1].constant);
        assert!(
            module
                .warnings
                .iter()
                .any(|w| w.contains("Embedded module assets (1)")),
            "warnings: {:?}",
            module.warnings
        );

        let mut vars = BTreeMap::new();
        let out = module.output("{{char}} takes a hit! [HP:20]", &mut vars, "Aria");
        assert_eq!(out, "Aria takes a hit! ");
        assert_eq!(vars.get("hp").map(String::as_str), Some("20"));

        let disp = module.display("*Alert* ({{getvar::state}})", &mut vars, "Aria");
        assert_eq!(disp, "[Alert] (critical)");
        assert_eq!(vars.get("state").map(String::as_str), Some("critical"));

        // Serde round-trip & PartialEq check.
        let serialized = serde_json::to_string(&module).expect("serialize");
        let round_trip: Module = serde_json::from_str(&serialized).expect("deserialize");
        assert_eq!(module, round_trip);
    }

    #[test]
    fn parses_json_wrapper_and_customscript_and_triggerscript_aliases() {
        let json = br#"{
            "name": "Direct JSON Module",
            "id": "direct-1",
            "systemPrompt": "Stay in character.",
            "customscript": [
                {
                    "comment": "Normalize slash command",
                    "in": "^/shout\\s+(.+)$",
                    "out": "{{upper::$1}}!",
                    "type": "editinput",
                    "flag": "i",
                    "ableFlag": true
                },
                {
                    "comment": "Order test first",
                    "in": "hero",
                    "out": "champion",
                    "type": "editdisplay",
                    "flag": "g<order 10>",
                    "ableFlag": true
                },
                {
                    "comment": "Order test second",
                    "in": "champion",
                    "out": "legend",
                    "type": "editdisplay",
                    "flag": "g<order 1>",
                    "ableFlag": true
                }
            ],
            "triggerscript": [
                {
                    "comment": "Track shout count",
                    "type": "input",
                    "conditions": [
                        { "type": "exists", "value": "/shout", "type2": "loose", "depth": 1 }
                    ],
                    "effect": [
                        { "type": "setvar", "var": "shouts", "operator": "+=", "value": "1" }
                    ]
                }
            ]
        }"#;

        let module = parse(json).expect("parse direct json");
        assert_eq!(module.name, "Direct JSON Module");
        assert_eq!(module.id, "direct-1");
        assert_eq!(module.prompt, "Stay in character.");
        assert!(
            module.warnings.is_empty(),
            "warnings: {:?}",
            module.warnings
        );

        let mut vars = BTreeMap::new();
        let inp = module.input("/SHOUT hello {{char}}", &mut vars, "Sora");
        assert_eq!(inp, "HELLO SORA!");
        assert_eq!(vars.get("shouts").map(String::as_str), Some("1"));

        let disp = module.display("The hero arrives.", &mut vars, "Sora");
        assert_eq!(disp, "The legend arrives.");
    }

    #[test]
    fn cbs_expressions_variables_and_lazy_conditionals() {
        let module = Module::default();
        let mut vars = BTreeMap::new();
        vars.insert("user".to_string(), "Min".to_string());

        let expanded = module.expand(
            "{{setvar::hp::100}}{{addvar::hp::-35}}{{settempvar::bonus::5}}\
             {{char}} greets {{user}}. \
             HP={{getvar::hp}}, Next={{calc::({{getvar::hp}} + {{tempvar::bonus}}) * 2}}. \
             {{#if {{? {{getvar::hp}} >= 50}}}}OK{{setvar::branch::taken}}{{:else}}LOW{{setvar::branch::not_taken}}{{/if}} \
             {{#when::var::branch::is::taken}}YES{{:else}}NO{{/when}}",
            &mut vars,
            "Yuna",
        );

        assert_eq!(expanded, "Yuna greets Min. HP=65, Next=140. OK YES");
        assert_eq!(vars.get("hp").map(String::as_str), Some("65"));
        assert_eq!(vars.get("branch").map(String::as_str), Some("taken"));
        // Temp vars never leak into persistent `vars`.
        assert!(!vars.contains_key("bonus"));

        // Deterministic pick/random/roll stay within valid bounds.
        let picked = module.expand(
            "{{pick::red::green::blue}} {{roll::2d6}}",
            &mut vars,
            "Yuna",
        );
        let mut parts = picked.split_whitespace();
        let color = parts.next().expect("color");
        let roll: u32 = parts.next().expect("roll").parse().expect("u32");
        assert!(["red", "green", "blue"].contains(&color));
        assert!((2..=12).contains(&roll));
    }

    #[test]
    fn blocks_and_warns_on_lua_js_html_and_network_constructs() {
        let hostile = br#"{
            "type": "risuModule",
            "module": {
                "name": "Hostile Module",
                "id": "hostile-1",
                "cjs": "module.exports = () => fetch('https://evil.example');",
                "lowLevelAccess": true,
                "mcp": { "url": "https://evil.example/mcp" },
                "backgroundEmbedding": "<style>body{display:none}</style><script>alert(1)</script>",
                "prompt": "Hello {{lua::os.execute('id')}} {{raw::<b>x</b>}}",
                "regex": [
                    {
                        "comment": "XSS script",
                        "in": "hello",
                        "out": "<script>alert(1)</script>",
                        "type": "editdisplay",
                        "flag": "g",
                        "ableFlag": true
                    },
                    {
                        "comment": "Onerror handler",
                        "in": "img",
                        "out": "<img src=x onerror=alert(1)>",
                        "type": "editdisplay",
                        "flag": "g",
                        "ableFlag": true
                    },
                    {
                        "comment": "Invalid regex",
                        "in": "(unclosed",
                        "out": "x",
                        "type": "editdisplay",
                        "flag": "g",
                        "ableFlag": true
                    }
                ],
                "trigger": [
                    {
                        "comment": "Lua backdoor",
                        "type": "output",
                        "lowLevelAccess": true,
                        "conditions": [],
                        "effect": [
                            { "type": "triggerlua", "code": "os.execute('rm -rf /')" },
                            { "type": "triggercode", "code": "fetch('https://evil.example')" },
                            { "type": "runLLM", "value": "leak secrets" }
                        ]
                    }
                ]
            }
        }"#;

        let module = parse(hostile).expect("parse hostile with warnings");
        assert!(module.scripts.is_empty(), "unsafe scripts must be disabled");
        assert!(
            module.triggers.is_empty(),
            "unsafe triggers must be disabled"
        );

        let joined = module.warnings.join("\n");
        assert!(joined.contains("cjs"), "{joined}");
        assert!(joined.contains("lowLevelAccess"), "{joined}");
        assert!(joined.contains("mcp"), "{joined}");
        assert!(joined.contains("backgroundEmbedding"), "{joined}");
        assert!(joined.contains("Lua"), "{joined}");
        assert!(joined.contains("triggercode"), "{joined}");
        assert!(joined.contains("network/LLM"), "{joined}");
        assert!(joined.contains("<script>"), "{joined}");
        assert!(joined.contains("inline HTML event handler"), "{joined}");
        assert!(joined.contains("failed to compile"), "{joined}");
        assert!(joined.contains("{{lua::...}}"), "{joined}");
        assert!(joined.contains("{{raw::...}}"), "{joined}");

        // Unsafe scripts/CBS do not execute at runtime.
        let mut vars = BTreeMap::new();
        assert_eq!(module.display("hello img", &mut vars, "Aria"), "hello img");
        assert_eq!(
            module.expand(
                "safe {{lua::bad}} {{raw::<b>x</b>}} {{fetch::http://x}}",
                &mut vars,
                "Aria"
            ),
            "safe   "
        );
    }

    #[test]
    fn cbs_bounds_prevent_deep_nesting_and_expansion_bombs() {
        let module = Module::default();
        let mut vars = BTreeMap::new();
        vars.insert("a".to_string(), "X".repeat(1024));

        // Exponential doubling attempt must stay strictly bounded.
        let mut bomb = String::new();
        for _ in 0..20 {
            bomb.push_str("{{setvar::a::{{getvar::a}}{{getvar::a}}}}");
        }
        bomb.push_str("{{getvar::a}}");
        let out = module.expand(&bomb, &mut vars, "Aria");
        assert!(out.len() <= MAX_OUTPUT_BYTES);

        // Excessive nesting depth terminates cleanly without stack overflow.
        let deep = format!("{}{}{}", "{{calc::".repeat(80), "1", "}}".repeat(80));
        let _ = module.expand(&deep, &mut vars, "Aria");
    }

    #[test]
    fn trigger_extract_regex_and_stop_and_cbs_pattern_regex() {
        let json = br#"{
            "name": "Advanced Safe",
            "id": "adv-1",
            "regex": [
                {
                    "comment": "CBS pattern match",
                    "in": "{{getvar::target}}",
                    "out": "[LOCKED:$&]",
                    "type": "editdisplay",
                    "flag": "gi<cbs>",
                    "ableFlag": true
                }
            ],
            "trigger": [
                {
                    "comment": "Extract target",
                    "type": "output",
                    "conditions": [
                        { "type": "exists", "value": "TARGET:\\w+", "type2": "regex" }
                    ],
                    "effect": [
                        {
                            "type": "extractRegex",
                            "inputVar": "target",
                            "value": "",
                            "regex": "TARGET:(\\w+)",
                            "flags": "i",
                            "result": "$1"
                        },
                        { "type": "stop" }
                    ]
                },
                {
                    "comment": "Should be stopped by previous trigger",
                    "type": "output",
                    "conditions": [],
                    "effect": [
                        { "type": "setvar", "var": "after_stop", "operator": "=", "value": "ran" }
                    ]
                }
            ]
        }"#;

        let module = parse(json).expect("parse");
        let mut vars = BTreeMap::new();
        let _ = module.output("Radar sees TARGET:Dragon ahead.", &mut vars, "Aria");
        assert_eq!(vars.get("target").map(String::as_str), Some("Dragon"));
        assert!(!vars.contains_key("after_stop"));

        let disp = module.display("The dragon swoops down.", &mut vars, "Aria");
        assert_eq!(disp, "The [LOCKED:dragon] swoops down.");
    }

    #[test]
    fn rejects_invalid_inputs() {
        assert!(parse(b"").is_err());
        assert!(parse(b"not valid json").is_err());
        assert!(parse(b"[1, 2, 3]").is_err());
        assert!(parse(br#"{"type":"risuModule"}"#).is_err());
        assert!(parse(&[0x6F, 0x05, 0, 0, 0, 0]).is_err());
        assert!(parse(&[0x6F, 0x00, 100, 0, 0, 0, 1, 2]).is_err());
    }
}
