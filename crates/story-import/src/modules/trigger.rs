use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::cbs::{assign, expand_cbs, format_number, is_truthy, parse_number, scan_unsafe_cbs};
use super::regex_script::{build_bounded_regex, expand_js_replacement};

/// Maximum number of triggers kept per module.
pub const MAX_TRIGGERS: usize = 256;
/// Maximum number of effects kept per trigger.
const MAX_EFFECTS_PER_TRIGGER: usize = 256;

/// Lifecycle stage when a RisuAI trigger runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerStage {
    Start,
    Input,
    Output,
    Display,
    Manual,
}

/// Comparison operator for trigger conditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareOperator {
    Eq,
    Ne,
    Gt,
    Lt,
    Ge,
    Le,
    Null,
    True,
}

/// Match mode for `exists` trigger conditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExistsMode {
    Strict,
    Loose,
    Regex,
}

/// Safe parsed condition on a RisuAI trigger.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerCondition {
    Var {
        var: String,
        value: String,
        operator: CompareOperator,
    },
    Value {
        left: String,
        value: String,
        operator: CompareOperator,
    },
    Exists {
        value: String,
        mode: ExistsMode,
        #[serde(default)]
        depth: usize,
    },
    ChatIndex {
        value: String,
        operator: CompareOperator,
    },
}

/// Mutation operator for `setvar` trigger effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VarOperator {
    Set,
    Add,
    Sub,
    Mul,
    Div,
}

/// Safe pure effect executed by a RisuAI trigger.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerEffect {
    SetVar {
        var: String,
        operator: VarOperator,
        value: String,
    },
    ExtractRegex {
        input_var: String,
        value: String,
        regex: String,
        flags: String,
        result: String,
    },
    Stop,
}

/// Safe parsed representation of a conditional RisuAI trigger.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trigger {
    #[serde(default)]
    pub comment: String,
    pub stage: TriggerStage,
    #[serde(default)]
    pub conditions: Vec<TriggerCondition>,
    #[serde(default)]
    pub effects: Vec<TriggerEffect>,
}

pub(crate) fn parse_triggers(raw_triggers: &[Value], warnings: &mut Vec<String>) -> Vec<Trigger> {
    let mut parsed = Vec::new();
    for (idx, item) in raw_triggers.iter().enumerate() {
        if parsed.len() >= MAX_TRIGGERS {
            push_unique(
                warnings,
                format!(
                    "Module exceeds maximum trigger limit ({MAX_TRIGGERS}); remaining triggers skipped"
                ),
            );
            break;
        }

        let Some(obj) = item.as_object() else {
            push_unique(
                warnings,
                format!("Trigger #{idx} is not a JSON object; skipped"),
            );
            continue;
        };

        let comment = obj
            .get("comment")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let label = if comment.trim().is_empty() {
            format!("#{idx}")
        } else {
            format!("'{}'", comment.trim())
        };

        if obj
            .get("lowLevelAccess")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            push_unique(
                warnings,
                format!("Trigger {label} requests lowLevelAccess; ignored for safety"),
            );
        }

        let raw_type = obj
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("start")
            .trim()
            .to_ascii_lowercase();

        let stage = match raw_type.as_str() {
            "start" => TriggerStage::Start,
            "input" => TriggerStage::Input,
            "output" => TriggerStage::Output,
            "display" => TriggerStage::Display,
            "manual" => TriggerStage::Manual,
            other => {
                push_unique(
                    warnings,
                    format!("Trigger {label} uses unsupported stage '{other}'; skipped"),
                );
                // Still inspect effects to surface explicit Lua/JS/network warnings.
                if let Some(raw_effects) = obj
                    .get("effect")
                    .or_else(|| obj.get("effects"))
                    .and_then(Value::as_array)
                {
                    let _ = parse_effects(raw_effects, &label, warnings);
                }
                continue;
            }
        };

        let mut conditions = Vec::new();
        let mut unsupported_condition = false;
        if let Some(raw_conds) = obj.get("conditions").and_then(Value::as_array) {
            for cond in raw_conds {
                match parse_condition(cond, &label, warnings) {
                    Some(parsed_cond) => conditions.push(parsed_cond),
                    None => {
                        unsupported_condition = true;
                    }
                }
            }
        }

        let raw_effects = obj
            .get("effect")
            .or_else(|| obj.get("effects"))
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let effects = parse_effects(raw_effects, &label, warnings);

        // Fail closed when a condition could not be understood so the trigger
        // never fires without its intended gate.
        if unsupported_condition {
            push_unique(
                warnings,
                format!("Trigger {label} skipped due to unsupported condition (fail-closed)"),
            );
            continue;
        }

        if effects.is_empty() {
            continue;
        }

        parsed.push(Trigger {
            comment,
            stage,
            conditions,
            effects,
        });
    }

    parsed
}

fn parse_condition(
    raw: &Value,
    label: &str,
    warnings: &mut Vec<String>,
) -> Option<TriggerCondition> {
    let obj = raw.as_object()?;
    let ty = obj
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    match ty.as_str() {
        "var" | "value" => {
            let var = obj
                .get("var")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let value = json_scalar_to_string(obj.get("value"));
            let op_str = obj.get("operator").and_then(Value::as_str).unwrap_or("=");
            let Some(operator) = parse_compare_operator(op_str) else {
                push_unique(
                    warnings,
                    format!("Trigger {label} has unsupported condition operator '{op_str}'"),
                );
                return None;
            };
            if ty == "var" {
                Some(TriggerCondition::Var {
                    var,
                    value,
                    operator,
                })
            } else {
                Some(TriggerCondition::Value {
                    left: var,
                    value,
                    operator,
                })
            }
        }
        "exists" => {
            let value = obj
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let mode_str = obj
                .get("type2")
                .and_then(Value::as_str)
                .unwrap_or("loose")
                .trim()
                .to_ascii_lowercase();
            let mode = match mode_str.as_str() {
                "strict" => ExistsMode::Strict,
                "loose" | "" => ExistsMode::Loose,
                "regex" => {
                    if let Err(err) = build_bounded_regex(&value, false, false, false) {
                        push_unique(
                            warnings,
                            format!("Trigger {label} has invalid exists regex '{value}' ({err})"),
                        );
                        return None;
                    }
                    ExistsMode::Regex
                }
                other => {
                    push_unique(
                        warnings,
                        format!("Trigger {label} has unsupported exists mode '{other}'"),
                    );
                    return None;
                }
            };
            let depth = obj.get("depth").and_then(Value::as_u64).unwrap_or(1) as usize;
            Some(TriggerCondition::Exists { value, mode, depth })
        }
        "chatindex" => {
            let value = json_scalar_to_string(obj.get("value"));
            let op_str = obj.get("operator").and_then(Value::as_str).unwrap_or("=");
            let Some(operator) = parse_compare_operator(op_str) else {
                push_unique(
                    warnings,
                    format!("Trigger {label} has unsupported chatindex operator '{op_str}'"),
                );
                return None;
            };
            Some(TriggerCondition::ChatIndex { value, operator })
        }
        other => {
            push_unique(
                warnings,
                format!("Trigger {label} uses unsupported condition type '{other}'"),
            );
            None
        }
    }
}

fn parse_effects(
    raw_effects: &[Value],
    label: &str,
    warnings: &mut Vec<String>,
) -> Vec<TriggerEffect> {
    let mut effects = Vec::new();
    for raw in raw_effects {
        if effects.len() >= MAX_EFFECTS_PER_TRIGGER {
            push_unique(
                warnings,
                format!(
                    "Trigger {label} exceeds maximum effect limit ({MAX_EFFECTS_PER_TRIGGER}); remaining effects skipped"
                ),
            );
            break;
        }
        let Some(obj) = raw.as_object() else {
            push_unique(
                warnings,
                format!("Trigger {label} contains a non-object effect; skipped"),
            );
            continue;
        };
        let ty = obj.get("type").and_then(Value::as_str).unwrap_or("").trim();
        let ty_lower = ty.to_ascii_lowercase();

        match ty_lower.as_str() {
            "setvar" => {
                let var = obj
                    .get("var")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let value = json_scalar_to_string(obj.get("value"));
                for cbs_warn in scan_unsafe_cbs(&value) {
                    push_unique(warnings, format!("Trigger {label}: {cbs_warn}"));
                }
                let op_str = obj.get("operator").and_then(Value::as_str).unwrap_or("=");
                let Some(operator) = parse_var_operator(op_str) else {
                    push_unique(
                        warnings,
                        format!(
                            "Trigger {label} uses unsupported setvar operator '{op_str}'; skipped"
                        ),
                    );
                    continue;
                };
                if var.trim().is_empty() {
                    push_unique(
                        warnings,
                        format!(
                            "Trigger {label} has setvar effect with empty variable name; skipped"
                        ),
                    );
                    continue;
                }
                effects.push(TriggerEffect::SetVar {
                    var,
                    operator,
                    value,
                });
            }
            "extractregex" => {
                let input_var = obj
                    .get("inputVar")
                    .or_else(|| obj.get("var"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let value = json_scalar_to_string(obj.get("value"));
                let regex = obj
                    .get("regex")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let flags = obj
                    .get("flags")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let result = obj
                    .get("result")
                    .and_then(Value::as_str)
                    .unwrap_or("$&")
                    .to_string();

                if input_var.trim().is_empty() || regex.is_empty() {
                    push_unique(
                        warnings,
                        format!("Trigger {label} has incomplete extractRegex effect; skipped"),
                    );
                    continue;
                }
                let (ci, ml, ds) = parse_simple_flags(&flags);
                if let Err(err) = build_bounded_regex(&regex, ci, ml, ds) {
                    push_unique(
                        warnings,
                        format!("Trigger {label} extractRegex failed to compile ({err}); skipped"),
                    );
                    continue;
                }
                effects.push(TriggerEffect::ExtractRegex {
                    input_var,
                    value,
                    regex,
                    flags,
                    result,
                });
            }
            "stop" => {
                effects.push(TriggerEffect::Stop);
            }
            "triggerlua" | "lua" => {
                push_unique(
                    warnings,
                    format!(
                        "Trigger {label} uses unsupported Lua script ('{ty}'); Lua execution is disabled"
                    ),
                );
            }
            "triggercode" | "js" | "javascript" | "script" => {
                push_unique(
                    warnings,
                    format!(
                        "Trigger {label} uses unsupported JS/code script ('{ty}'); script execution is disabled"
                    ),
                );
            }
            "runllm" | "runaxllm" | "checksimilarity" | "runimggen" | "fetch" | "http" => {
                push_unique(
                    warnings,
                    format!(
                        "Trigger {label} uses unsupported network/LLM effect ('{ty}'); external calls are disabled"
                    ),
                );
            }
            other if other.starts_with("v2") => {
                push_unique(
                    warnings,
                    format!("Trigger {label} uses unsupported Trigger V2 effect ('{ty}'); skipped"),
                );
            }
            other => {
                let shown = if other.is_empty() { "<missing>" } else { ty };
                push_unique(
                    warnings,
                    format!("Trigger {label} uses unsupported effect '{shown}'; skipped"),
                );
            }
        }
    }
    effects
}

pub(crate) fn execute_triggers(
    triggers: &[Trigger],
    stage: TriggerStage,
    text: &str,
    vars: &mut BTreeMap<String, String>,
    character: &str,
) {
    for trigger in triggers.iter().filter(|t| t.stage == stage) {
        if !conditions_match(&trigger.conditions, text, vars, character) {
            continue;
        }
        for effect in &trigger.effects {
            match effect {
                TriggerEffect::SetVar {
                    var,
                    operator,
                    value,
                } => {
                    let var_name = expand_cbs(var, vars, character);
                    let var_key = var_name.trim();
                    if var_key.is_empty() {
                        continue;
                    }
                    let rhs = expand_cbs(value, vars, character);
                    let next_value = match operator {
                        VarOperator::Set => rhs,
                        VarOperator::Add => {
                            let existing = vars.get(var_key).map(String::as_str).unwrap_or("");
                            if let (Some(a), Some(b)) = (
                                if existing.trim().is_empty() {
                                    Some(0.0)
                                } else {
                                    parse_number(existing)
                                },
                                parse_number(&rhs),
                            ) {
                                format_number(a + b)
                            } else {
                                format!("{existing}{rhs}")
                            }
                        }
                        VarOperator::Sub => {
                            let a = vars
                                .get(var_key)
                                .and_then(|s| parse_number(s))
                                .unwrap_or(0.0);
                            let b = parse_number(&rhs).unwrap_or(0.0);
                            format_number(a - b)
                        }
                        VarOperator::Mul => {
                            let a = vars
                                .get(var_key)
                                .and_then(|s| parse_number(s))
                                .unwrap_or(0.0);
                            let b = parse_number(&rhs).unwrap_or(0.0);
                            format_number(a * b)
                        }
                        VarOperator::Div => {
                            let a = vars
                                .get(var_key)
                                .and_then(|s| parse_number(s))
                                .unwrap_or(0.0);
                            let b = parse_number(&rhs).unwrap_or(0.0);
                            if b == 0.0 {
                                "0".to_string()
                            } else {
                                format_number(a / b)
                            }
                        }
                    };
                    assign(vars, var_key, next_value);
                }
                TriggerEffect::ExtractRegex {
                    input_var,
                    value,
                    regex,
                    flags,
                    result,
                } => {
                    let source = if value.is_empty() {
                        text.to_string()
                    } else {
                        expand_cbs(value, vars, character)
                    };
                    let (ci, ml, ds) = parse_simple_flags(flags);
                    if let Ok(re) = build_bounded_regex(regex, ci, ml, ds)
                        && let Some(caps) = re.captures(&source)
                    {
                        let extracted = expand_js_replacement(result, &caps, &source);
                        let target_var = expand_cbs(input_var, vars, character);
                        let target_key = target_var.trim();
                        assign(vars, target_key, extracted);
                    }
                }
                TriggerEffect::Stop => return,
            }
        }
    }
}

fn conditions_match(
    conditions: &[TriggerCondition],
    text: &str,
    vars: &mut BTreeMap<String, String>,
    character: &str,
) -> bool {
    for cond in conditions {
        let passed = match cond {
            TriggerCondition::Var {
                var,
                value,
                operator,
            } => {
                let var_name = expand_cbs(var, vars, character);
                let lhs = vars.get(var_name.trim()).cloned().unwrap_or_default();
                let rhs = expand_cbs(value, vars, character);
                compare_values(&lhs, &rhs, *operator)
            }
            TriggerCondition::Value {
                left,
                value,
                operator,
            } => {
                let lhs = expand_cbs(left, vars, character);
                let rhs = expand_cbs(value, vars, character);
                compare_values(&lhs, &rhs, *operator)
            }
            TriggerCondition::Exists {
                value,
                mode,
                depth: _,
            } => {
                let needle = expand_cbs(value, vars, character);
                if needle.is_empty() {
                    false
                } else {
                    match mode {
                        ExistsMode::Strict => text.contains(&needle),
                        ExistsMode::Loose => text.to_lowercase().contains(&needle.to_lowercase()),
                        ExistsMode::Regex => build_bounded_regex(&needle, false, false, false)
                            .map(|re| re.is_match(text))
                            .unwrap_or(false),
                    }
                }
            }
            TriggerCondition::ChatIndex { value, operator } => {
                let lhs = vars
                    .get("chat_index")
                    .or_else(|| vars.get("chatindex"))
                    .cloned()
                    .unwrap_or_else(|| "0".to_string());
                let rhs = expand_cbs(value, vars, character);
                compare_values(&lhs, &rhs, *operator)
            }
        };
        if !passed {
            return false;
        }
    }
    true
}

fn compare_values(lhs: &str, rhs: &str, operator: CompareOperator) -> bool {
    match operator {
        CompareOperator::Eq => lhs == rhs,
        CompareOperator::Ne => lhs != rhs,
        CompareOperator::Gt => parse_number(lhs).unwrap_or(0.0) > parse_number(rhs).unwrap_or(0.0),
        CompareOperator::Lt => parse_number(lhs).unwrap_or(0.0) < parse_number(rhs).unwrap_or(0.0),
        CompareOperator::Ge => parse_number(lhs).unwrap_or(0.0) >= parse_number(rhs).unwrap_or(0.0),
        CompareOperator::Le => parse_number(lhs).unwrap_or(0.0) <= parse_number(rhs).unwrap_or(0.0),
        CompareOperator::Null => {
            let trimmed = lhs.trim();
            trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null")
        }
        CompareOperator::True => is_truthy(lhs),
    }
}

fn parse_compare_operator(op: &str) -> Option<CompareOperator> {
    match op.trim().to_ascii_lowercase().as_str() {
        "=" | "==" => Some(CompareOperator::Eq),
        "!=" => Some(CompareOperator::Ne),
        ">" => Some(CompareOperator::Gt),
        "<" => Some(CompareOperator::Lt),
        ">=" => Some(CompareOperator::Ge),
        "<=" => Some(CompareOperator::Le),
        "null" => Some(CompareOperator::Null),
        "true" => Some(CompareOperator::True),
        _ => None,
    }
}

fn parse_var_operator(op: &str) -> Option<VarOperator> {
    match op.trim() {
        "=" | "" => Some(VarOperator::Set),
        "+=" => Some(VarOperator::Add),
        "-=" => Some(VarOperator::Sub),
        "*=" => Some(VarOperator::Mul),
        "/=" => Some(VarOperator::Div),
        _ => None,
    }
}

fn parse_simple_flags(flags: &str) -> (bool, bool, bool) {
    let mut ci = false;
    let mut ml = false;
    let mut ds = false;
    for ch in flags.chars() {
        match ch {
            'i' => ci = true,
            'm' => ml = true,
            's' => ds = true,
            _ => {}
        }
    }
    (ci, ml, ds)
}

fn json_scalar_to_string(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn push_unique(warnings: &mut Vec<String>, msg: String) {
    if !warnings.contains(&msg) {
        warnings.push(msg);
    }
}
