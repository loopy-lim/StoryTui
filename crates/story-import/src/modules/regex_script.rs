use std::collections::BTreeMap;

use regex::{Captures, Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::cbs::{MAX_OUTPUT_BYTES, expand_cbs, scan_unsafe_cbs};

/// Maximum number of regex scripts kept per module.
pub const MAX_REGEX_SCRIPTS: usize = 256;
/// Maximum number of matches replaced per single script invocation.
const MAX_REGEX_MATCHES: usize = 4_096;
/// Compiled regex NFA/DFA size limit (1 MiB).
const REGEX_SIZE_LIMIT: usize = 1024 * 1024;

/// Pipeline stage where a RisuAI `customscript` / `regex` rule applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptStage {
    Input,
    Output,
    Display,
}

/// Safe parsed representation of a RisuAI `customscript` / `regex` rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegexScript {
    #[serde(default)]
    pub comment: String,
    pub stage: ScriptStage,
    pub pattern: String,
    pub replacement: String,
    #[serde(default)]
    pub flag: String,
    #[serde(default)]
    pub able_flag: bool,
    #[serde(default)]
    pub order: i32,
    #[serde(default)]
    pub cbs_in_pattern: bool,
    #[serde(default = "default_true")]
    pub global: bool,
    #[serde(default)]
    pub case_insensitive: bool,
    #[serde(default)]
    pub multi_line: bool,
    #[serde(default)]
    pub dot_all: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Default)]
struct ParsedFlags {
    order: i32,
    cbs_in_pattern: bool,
    global: bool,
    case_insensitive: bool,
    multi_line: bool,
    dot_all: bool,
    unknown_flags: String,
}

pub(crate) fn parse_scripts(raw_scripts: &[Value], warnings: &mut Vec<String>) -> Vec<RegexScript> {
    let mut parsed = Vec::new();
    for (idx, item) in raw_scripts.iter().enumerate() {
        if parsed.len() >= MAX_REGEX_SCRIPTS {
            push_unique(
                warnings,
                format!(
                    "Module exceeds maximum regex script limit ({MAX_REGEX_SCRIPTS}); remaining scripts skipped"
                ),
            );
            break;
        }
        let Some(obj) = item.as_object() else {
            push_unique(
                warnings,
                format!("Regex script #{idx} is not a JSON object; skipped"),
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

        let raw_type = obj
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("editdisplay")
            .trim()
            .to_ascii_lowercase();

        let stage = match raw_type.as_str() {
            "editinput" | "input" => ScriptStage::Input,
            "editoutput" | "output" => ScriptStage::Output,
            "editdisplay" | "display" => ScriptStage::Display,
            "disabled" => continue,
            other => {
                push_unique(
                    warnings,
                    format!("Regex script {label} uses unsupported type '{other}'; skipped"),
                );
                continue;
            }
        };

        let pattern = obj
            .get("in")
            .or_else(|| obj.get("pattern"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if pattern.is_empty() {
            push_unique(
                warnings,
                format!("Regex script {label} has an empty pattern; skipped"),
            );
            continue;
        }

        let replacement = obj
            .get("out")
            .or_else(|| obj.get("replacement"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        if let Some(reason) = contains_unsafe_html_or_js(&replacement) {
            push_unique(
                warnings,
                format!(
                    "Regex script {label} contains unsupported {reason} in replacement; disabled for safety"
                ),
            );
            continue;
        }
        for cbs_warn in scan_unsafe_cbs(&replacement) {
            push_unique(warnings, format!("Regex script {label}: {cbs_warn}"));
        }

        let raw_flag = obj
            .get("flag")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let explicit_able = obj.get("ableFlag").and_then(Value::as_bool);
        let use_flag = match explicit_able {
            Some(true) => true,
            Some(false) => false,
            None => !raw_flag.trim().is_empty(),
        };

        let flags = if use_flag {
            parse_risu_flags(&raw_flag)
        } else {
            ParsedFlags {
                global: true,
                ..ParsedFlags::default()
            }
        };

        if !flags.unknown_flags.is_empty() {
            push_unique(
                warnings,
                format!(
                    "Regex script {label} has unsupported regex flag(s) '{}'; ignored",
                    flags.unknown_flags
                ),
            );
        }

        if !flags.cbs_in_pattern
            && let Err(err) = build_bounded_regex(
                &pattern,
                flags.case_insensitive,
                flags.multi_line,
                flags.dot_all,
            )
        {
            push_unique(
                warnings,
                format!("Regex script {label} failed to compile ({err}); skipped"),
            );
            continue;
        }

        parsed.push(RegexScript {
            comment,
            stage,
            pattern,
            replacement,
            flag: raw_flag,
            able_flag: use_flag,
            order: flags.order,
            cbs_in_pattern: flags.cbs_in_pattern,
            global: flags.global,
            case_insensitive: flags.case_insensitive,
            multi_line: flags.multi_line,
            dot_all: flags.dot_all,
        });
    }

    // RisuAI executes higher `<order N>` scripts first while preserving
    // declaration order on ties.
    parsed.sort_by_key(|script| std::cmp::Reverse(script.order));
    parsed
}

fn parse_risu_flags(raw: &str) -> ParsedFlags {
    let mut parsed = ParsedFlags::default();
    let mut rest = raw.to_string();

    // Parse `<order N>` pseudo-flag (case-insensitive).
    if let Ok(order_re) = Regex::new(r"(?i)<order\s+([+-]?\d+)>")
        && let Some(caps) = order_re.captures(&rest)
    {
        if let Some(num) = caps.get(1).and_then(|m| m.as_str().parse::<i32>().ok()) {
            parsed.order = num;
        }
        rest = order_re.replace_all(&rest, "").into_owned();
    }

    // Strip recognized RisuAI pseudo-flags in angle brackets.
    if let Ok(tag_re) = Regex::new(r"(?i)<([a-z_]+)>") {
        for caps in tag_re.captures_iter(&rest) {
            let tag = caps
                .get(1)
                .map(|m| m.as_str().to_ascii_lowercase())
                .unwrap_or_default();
            if tag == "cbs" {
                parsed.cbs_in_pattern = true;
            }
        }
        rest = tag_re.replace_all(&rest, "").into_owned();
    }

    let trimmed = rest.trim();
    if trimmed.is_empty() {
        // Only pseudo-flags (e.g. `<order 5>` or `<cbs>`) were specified ->
        // keep RisuAI's default global replacement behavior.
        parsed.global = true;
        return parsed;
    }

    for ch in trimmed.chars() {
        match ch {
            'g' => parsed.global = true,
            'i' => parsed.case_insensitive = true,
            'm' => parsed.multi_line = true,
            's' => parsed.dot_all = true,
            'u' => {} // Rust regex is Unicode by default.
            c if c.is_whitespace() => {}
            other => {
                if !parsed.unknown_flags.contains(other) {
                    parsed.unknown_flags.push(other);
                }
            }
        }
    }

    parsed
}

pub(crate) fn build_bounded_regex(
    pattern: &str,
    case_insensitive: bool,
    multi_line: bool,
    dot_all: bool,
) -> Result<Regex, String> {
    RegexBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .multi_line(multi_line)
        .dot_matches_new_line(dot_all)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|e| e.to_string())
}

pub(crate) fn apply_scripts(
    scripts: &[RegexScript],
    stage: ScriptStage,
    text: &str,
    vars: &mut BTreeMap<String, String>,
    character: &str,
) -> String {
    let mut current = text.to_string();
    for script in scripts.iter().filter(|s| s.stage == stage) {
        let pattern = if script.cbs_in_pattern {
            expand_cbs(&script.pattern, vars, character)
        } else {
            script.pattern.clone()
        };
        if pattern.is_empty() {
            continue;
        }
        let Ok(re) = build_bounded_regex(
            &pattern,
            script.case_insensitive,
            script.multi_line,
            script.dot_all,
        ) else {
            continue;
        };
        current = apply_single_regex(&re, script, &current, vars, character);
    }
    current
}

fn apply_single_regex(
    re: &Regex,
    script: &RegexScript,
    text: &str,
    vars: &mut BTreeMap<String, String>,
    character: &str,
) -> String {
    if !script.global {
        let Some(caps) = re.captures(text) else {
            return text.to_string();
        };
        let Some(whole) = caps.get(0) else {
            return text.to_string();
        };
        let substituted = expand_js_replacement(&script.replacement, &caps, text);
        let expanded = expand_cbs(&substituted, vars, character);
        let mut out = String::with_capacity((text.len() + expanded.len()).min(MAX_OUTPUT_BYTES));
        push_bounded(&mut out, &text[..whole.start()]);
        push_bounded(&mut out, &expanded);
        push_bounded(&mut out, &text[whole.end()..]);
        return out;
    }

    let mut out = String::with_capacity(text.len().min(MAX_OUTPUT_BYTES));
    let mut last_end = 0_usize;
    let mut matched_any = false;

    for (count, caps) in re.captures_iter(text).enumerate() {
        if count >= MAX_REGEX_MATCHES || out.len() >= MAX_OUTPUT_BYTES {
            break;
        }
        let Some(whole) = caps.get(0) else {
            continue;
        };
        matched_any = true;
        push_bounded(&mut out, &text[last_end..whole.start()]);
        let substituted = expand_js_replacement(&script.replacement, &caps, text);
        let expanded = expand_cbs(&substituted, vars, character);
        push_bounded(&mut out, &expanded);
        last_end = whole.end();
    }

    if !matched_any {
        return text.to_string();
    }
    push_bounded(&mut out, &text[last_end..]);
    out
}

/// JavaScript-compatible `String.prototype.replace` substitution expander:
/// supports `$$`, `$&`, `` $` ``, `$'`, `$1`..`$99`, and `$<name>`.
pub(crate) fn expand_js_replacement(
    template: &str,
    caps: &Captures<'_>,
    full_text: &str,
) -> String {
    let bytes = template.as_bytes();
    let total_groups = caps.len().saturating_sub(1);
    let mut out = String::with_capacity(template.len());
    let mut i = 0_usize;

    while i < bytes.len() {
        if bytes[i] != b'$' || i + 1 >= bytes.len() {
            let ch = template[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        match bytes[i + 1] {
            b'$' => {
                out.push('$');
                i += 2;
            }
            b'&' => {
                if let Some(m) = caps.get(0) {
                    out.push_str(m.as_str());
                }
                i += 2;
            }
            b'`' => {
                if let Some(m) = caps.get(0) {
                    out.push_str(&full_text[..m.start()]);
                }
                i += 2;
            }
            b'\'' => {
                if let Some(m) = caps.get(0) {
                    out.push_str(&full_text[m.end()..]);
                }
                i += 2;
            }
            b'<' => {
                if let Some(rel_end) = template[i + 2..].find('>') {
                    let name = &template[i + 2..i + 2 + rel_end];
                    if !name.is_empty() {
                        if let Some(m) = caps.name(name) {
                            out.push_str(m.as_str());
                        }
                        i += 2 + rel_end + 1;
                        continue;
                    }
                }
                out.push('$');
                i += 1;
            }
            d if d.is_ascii_digit() => {
                let first = (d - b'0') as usize;
                // Prefer two-digit capture index if valid and in bounds.
                if i + 2 < bytes.len() && bytes[i + 2].is_ascii_digit() {
                    let two = first * 10 + (bytes[i + 2] - b'0') as usize;
                    if two >= 1 && two <= total_groups {
                        if let Some(m) = caps.get(two) {
                            out.push_str(m.as_str());
                        }
                        i += 3;
                        continue;
                    }
                }
                if first >= 1 && first <= total_groups {
                    if let Some(m) = caps.get(first) {
                        out.push_str(m.as_str());
                    }
                    i += 2;
                } else {
                    out.push('$');
                    i += 1;
                }
            }
            _ => {
                out.push('$');
                i += 1;
            }
        }
    }

    out
}

/// Detect active or executable HTML/CSS/JS constructs that must never be
/// injected or executed by the standalone module engine.
pub(crate) fn contains_unsafe_html_or_js(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("<script") || lower.contains("</script") {
        return Some("HTML <script> tag");
    }
    if lower.contains("javascript:")
        || lower.contains("vbscript:")
        || lower.contains("data:text/html")
    {
        return Some("JavaScript/HTML URI scheme");
    }
    if lower.contains("<iframe")
        || lower.contains("<object")
        || lower.contains("<embed")
        || lower.contains("<applet")
    {
        return Some("embedded HTML frame/object tag");
    }
    if lower.contains("<style") || lower.contains("</style") {
        return Some("HTML <style> block");
    }
    // Inline HTML event handler attribute inside a tag, e.g. `<img onerror=...>`.
    if let Ok(event_re) = Regex::new(r"(?i)<[^>]*\bon[a-z]{2,}\s*=")
        && event_re.is_match(text)
    {
        return Some("inline HTML event handler");
    }
    None
}

fn push_bounded(out: &mut String, piece: &str) {
    if out.len() >= MAX_OUTPUT_BYTES || piece.is_empty() {
        return;
    }
    let remaining = MAX_OUTPUT_BYTES - out.len();
    if piece.len() <= remaining {
        out.push_str(piece);
    } else {
        let mut cut = remaining;
        while cut > 0 && !piece.is_char_boundary(cut) {
            cut -= 1;
        }
        out.push_str(&piece[..cut]);
    }
}

fn push_unique(warnings: &mut Vec<String>, msg: String) {
    if !warnings.contains(&msg) {
        warnings.push(msg);
    }
}
