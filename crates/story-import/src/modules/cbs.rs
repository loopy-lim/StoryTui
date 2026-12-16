use std::collections::BTreeMap;

/// Maximum nested `{{...}}` evaluation depth.
pub const MAX_CBS_DEPTH: usize = 32;
/// Maximum macro/block evaluations per `expand` call.
pub const MAX_CBS_STEPS: usize = 2_048;
/// Maximum output byte length produced by a single expansion.
pub const MAX_OUTPUT_BYTES: usize = 512 * 1024;

const MAX_EXPR_TOKENS: usize = 256;
const MAX_EXPR_DEPTH: usize = 32;
const MAX_ROLL_DICE: u32 = 100;
const MAX_ROLL_SIDES: u32 = 10_000;

/// Unsupported or unsafe CBS macro prefixes that are never executed and are
/// reported as warnings when found statically during module parsing.
const UNSAFE_CBS_PREFIXES: &[(&str, &str)] = &[
    ("raw", "raw HTML/asset injection"),
    ("button", "interactive UI/HTML button"),
    ("img", "HTML image embedding"),
    ("image", "HTML image embedding"),
    ("inlay", "media inlay embedding"),
    ("audio", "media audio embedding"),
    ("video", "media video embedding"),
    ("bg", "background HTML/media embedding"),
    ("lua", "Lua script execution"),
    ("js", "JavaScript execution"),
    ("script", "script execution"),
    ("fetch", "network fetch"),
];

struct CbsContext<'a> {
    vars: &'a mut BTreeMap<String, String>,
    temp_vars: BTreeMap<String, String>,
    character: &'a str,
    steps: usize,
    seed: u64,
}

impl<'a> CbsContext<'a> {
    fn new(vars: &'a mut BTreeMap<String, String>, character: &'a str, input: &str) -> Self {
        let mut seed = fnv1a_64(character.as_bytes());
        seed = fnv1a_64_extend(seed, input.as_bytes());
        Self {
            vars,
            temp_vars: BTreeMap::new(),
            character,
            steps: 0,
            seed,
        }
    }

    fn consume_step(&mut self) -> bool {
        if self.steps >= MAX_CBS_STEPS {
            return false;
        }
        self.steps += 1;
        true
    }

    fn next_hash(&mut self, salt: &str) -> u64 {
        self.seed = fnv1a_64_extend(self.seed, &self.steps.to_le_bytes());
        self.seed = fnv1a_64_extend(self.seed, salt.as_bytes());
        self.seed
    }

    fn get_var(&self, name: &str) -> String {
        self.vars.get(name).cloned().unwrap_or_default()
    }

    fn get_global_var(&self, name: &str) -> String {
        self.vars
            .get(&format!("global:{name}"))
            .or_else(|| self.vars.get(name))
            .cloned()
            .unwrap_or_default()
    }
}

pub(crate) fn expand_cbs(
    text: &str,
    vars: &mut BTreeMap<String, String>,
    character: &str,
) -> String {
    let mut ctx = CbsContext::new(vars, character, text);
    let mut out = String::with_capacity(text.len().min(MAX_OUTPUT_BYTES));
    expand_into(text, &mut ctx, 0, &mut out);
    out
}

pub(super) fn assign(vars: &mut BTreeMap<String, String>, key: &str, value: String) {
    if (1..=128).contains(&key.len())
        && value.len() <= 4096
        && (vars.len() < 256 || vars.contains_key(key))
    {
        vars.insert(key.to_owned(), value);
    }
}

pub(crate) fn is_truthy(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    !matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "0" | "false" | "null" | "undefined" | "none" | "no"
    )
}

pub(crate) fn parse_number(value: &str) -> Option<f64> {
    let parsed = value.trim().parse::<f64>().ok()?;
    parsed.is_finite().then_some(parsed)
}

pub(crate) fn format_number(value: f64) -> String {
    if !value.is_finite() || value == 0.0 {
        return "0".to_string();
    }
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        return format!("{}", value as i64);
    }
    let formatted = format!("{value:.6}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Statically scan text for unsafe or unsupported CBS macro tags so `parse`
/// can report explicit warnings without executing them.
pub(crate) fn scan_unsafe_cbs(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for inner in text.split("{{").skip(1) {
        let head = inner
            .split([':', '}'])
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        for (prefix, desc) in UNSAFE_CBS_PREFIXES {
            if head == *prefix {
                let msg =
                    format!("Unsupported CBS macro '{{{{{prefix}::...}}}}' ({desc}) is disabled");
                if !found.contains(&msg) {
                    found.push(msg);
                }
            }
        }
    }
    found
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

fn expand_str(input: &str, ctx: &mut CbsContext<'_>, depth: usize) -> String {
    let mut out = String::with_capacity(input.len().min(MAX_OUTPUT_BYTES));
    expand_into(input, ctx, depth, &mut out);
    out
}

fn expand_into(input: &str, ctx: &mut CbsContext<'_>, depth: usize, out: &mut String) {
    if depth > MAX_CBS_DEPTH || out.len() >= MAX_OUTPUT_BYTES {
        push_bounded(out, input);
        return;
    }

    let mut rest = input;
    while let Some(start) = rest.find("{{") {
        push_bounded(out, &rest[..start]);
        if out.len() >= MAX_OUTPUT_BYTES {
            return;
        }
        let after = &rest[start + 2..];

        if let Some((block, consumed)) = parse_block(after) {
            if !ctx.consume_step() {
                push_bounded(out, &rest[start..]);
                return;
            }
            let cond_met = match block.kind {
                BlockKind::If => {
                    let evaluated = expand_str(block.cond, ctx, depth + 1);
                    is_truthy(&evaluated)
                }
                BlockKind::When => eval_when_condition(block.cond, ctx, depth + 1),
            };
            if cond_met {
                expand_into(block.then_body, ctx, depth + 1, out);
            } else if let Some(else_body) = block.else_body {
                expand_into(else_body, ctx, depth + 1, out);
            }
            rest = &after[consumed..];
            continue;
        }

        let Some(end) = find_matching_close(after) else {
            push_bounded(out, "{{");
            rest = after;
            continue;
        };

        if !ctx.consume_step() {
            push_bounded(out, &rest[start..]);
            return;
        }

        let inner = &after[..end];
        let evaluated = eval_macro(inner, ctx, depth + 1);
        push_bounded(out, &evaluated);
        rest = &after[end + 2..];
    }

    push_bounded(out, rest);
}

#[derive(Clone, Copy)]
enum BlockKind {
    If,
    When,
}

struct ParsedBlock<'a> {
    kind: BlockKind,
    cond: &'a str,
    then_body: &'a str,
    else_body: Option<&'a str>,
}

/// Try to parse a conditional block (`#if`, `#if_pure`, `#when`) starting right
/// after the opening `{{`. Returns `(block, bytes_consumed_from_after)`.
fn parse_block(after: &str) -> Option<(ParsedBlock<'_>, usize)> {
    let (kind, cond_start, close_tag) = if let Some(rest) = strip_prefix_ascii_ci(after, "#if_pure")
    {
        if rest.starts_with("::") {
            (BlockKind::If, "#if_pure::".len(), "/if")
        } else if rest.starts_with(char::is_whitespace) {
            (BlockKind::If, "#if_pure".len(), "/if")
        } else {
            return None;
        }
    } else if let Some(rest) = strip_prefix_ascii_ci(after, "#if") {
        if rest.starts_with("::") {
            (BlockKind::If, "#if::".len(), "/if")
        } else if rest.starts_with(char::is_whitespace) {
            (BlockKind::If, "#if".len(), "/if")
        } else {
            return None;
        }
    } else {
        let rest = strip_prefix_ascii_ci(after, "#when")?;
        if rest.starts_with("::") {
            (BlockKind::When, "#when::".len(), "/when")
        } else if rest.starts_with(char::is_whitespace) {
            (BlockKind::When, "#when".len(), "/when")
        } else {
            return None;
        }
    };

    let open_end = find_matching_close(after)?;
    let cond = after[cond_start..open_end].trim();
    let body_start = open_end + 2;

    let mut depth = 0_usize;
    let mut pos = body_start;
    let mut else_split: Option<(usize, usize)> = None;
    let bytes = after.as_bytes();

    while pos + 1 < bytes.len() {
        if bytes[pos] == b'{' && bytes[pos + 1] == b'{' {
            let tag_after = &after[pos + 2..];
            let Some(tag_end) = find_matching_close(tag_after) else {
                pos += 2;
                continue;
            };
            let tag_inner = tag_after[..tag_end].trim();
            let tag_lower = tag_inner.to_ascii_lowercase();
            let next_pos = pos + 2 + tag_end + 2;

            if is_block_opener(&tag_lower) {
                depth += 1;
            } else if is_block_closer(&tag_lower, close_tag) {
                if depth == 0 {
                    let (then_body, else_body) = match else_split {
                        Some((else_start, else_after)) => (
                            &after[body_start..else_start],
                            Some(&after[else_after..pos]),
                        ),
                        None => (&after[body_start..pos], None),
                    };
                    return Some((
                        ParsedBlock {
                            kind,
                            cond,
                            then_body,
                            else_body,
                        },
                        next_pos,
                    ));
                }
                depth -= 1;
            } else if is_any_block_closer(&tag_lower) && depth > 0 {
                depth -= 1;
            } else if depth == 0
                && else_split.is_none()
                && (tag_lower == ":else" || tag_lower == "else")
            {
                else_split = Some((pos, next_pos));
            }

            pos = next_pos;
        } else {
            pos += 1;
        }
    }

    None
}

fn is_block_opener(tag_lower: &str) -> bool {
    tag_lower.starts_with("#if ")
        || tag_lower.starts_with("#if::")
        || tag_lower.starts_with("#if_pure ")
        || tag_lower.starts_with("#if_pure::")
        || tag_lower.starts_with("#when ")
        || tag_lower.starts_with("#when::")
}

fn is_block_closer(tag_lower: &str, expected: &str) -> bool {
    tag_lower == expected || (expected == "/if" && tag_lower == "/if_pure")
}

fn is_any_block_closer(tag_lower: &str) -> bool {
    matches!(tag_lower, "/if" | "/if_pure" | "/when")
}

fn strip_prefix_ascii_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if text.len() < prefix.len() || !text.is_char_boundary(prefix.len()) {
        return None;
    }
    if text[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&text[prefix.len()..])
    } else {
        None
    }
}

/// Find the byte index of the closing `}}` matching an already-consumed `{{`,
/// accounting for nested `{{...}}` pairs.
fn find_matching_close(after_open: &str) -> Option<usize> {
    let bytes = after_open.as_bytes();
    let mut depth = 1_usize;
    let mut i = 0_usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            depth += 1;
            i += 2;
        } else if bytes[i] == b'}' && bytes[i + 1] == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    None
}

/// Split `text` on `::` only at brace nesting depth 0.
fn split_top_level_args(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut parts = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0_usize;
    let mut i = 0_usize;

    while i + 1 < bytes.len() {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            depth += 1;
            i += 2;
        } else if bytes[i] == b'}' && bytes[i + 1] == b'}' {
            depth = depth.saturating_sub(1);
            i += 2;
        } else if depth == 0 && bytes[i] == b':' && bytes[i + 1] == b':' {
            parts.push(&text[start..i]);
            i += 2;
            start = i;
        } else {
            i += 1;
        }
    }
    parts.push(&text[start..]);
    parts
}

fn eval_when_condition(cond: &str, ctx: &mut CbsContext<'_>, depth: usize) -> bool {
    let raw_parts = split_top_level_args(cond);
    let parts: Vec<&str> = raw_parts.into_iter().map(str::trim).collect();
    eval_when_parts(&parts, ctx, depth)
}

fn eval_when_parts(parts: &[&str], ctx: &mut CbsContext<'_>, depth: usize) -> bool {
    if parts.is_empty() || depth > MAX_CBS_DEPTH {
        return false;
    }

    // Handle low-precedence logical `or` / `||` first.
    if let Some(pos) = parts
        .iter()
        .position(|p| p.eq_ignore_ascii_case("or") || *p == "||")
    {
        return eval_when_parts(&parts[..pos], ctx, depth + 1)
            || eval_when_parts(&parts[pos + 1..], ctx, depth + 1);
    }

    // Handle `and` / `&&`.
    if let Some(pos) = parts
        .iter()
        .position(|p| p.eq_ignore_ascii_case("and") || *p == "&&")
    {
        return eval_when_parts(&parts[..pos], ctx, depth + 1)
            && eval_when_parts(&parts[pos + 1..], ctx, depth + 1);
    }

    // Leading `not` / `!`.
    if parts[0].eq_ignore_ascii_case("not") || parts[0] == "!" {
        return !eval_when_parts(&parts[1..], ctx, depth + 1);
    }

    // `var::name` or `var::name::op::rhs`
    if parts[0].eq_ignore_ascii_case("var") && parts.len() >= 2 {
        let name = expand_str(parts[1], ctx, depth + 1);
        let lhs = ctx.get_var(name.trim());
        if parts.len() == 2 {
            return is_truthy(&lhs);
        }
        if parts.len() >= 4 {
            let op = parts[2].to_ascii_lowercase();
            let rhs = expand_str(parts[3], ctx, depth + 1);
            return eval_when_cmp(&lhs, &op, &rhs);
        }
    }

    // `toggle::name` or `toggle::name::is::val`
    if parts[0].eq_ignore_ascii_case("toggle") && parts.len() >= 2 {
        let name = expand_str(parts[1], ctx, depth + 1);
        let trimmed = name.trim();
        let lhs = ctx
            .vars
            .get(&format!("toggle_{trimmed}"))
            .or_else(|| ctx.vars.get(trimmed))
            .cloned()
            .unwrap_or_default();
        if parts.len() == 2 {
            return is_truthy(&lhs);
        }
        if parts.len() >= 4 {
            let op = parts[2].to_ascii_lowercase();
            let rhs = expand_str(parts[3], ctx, depth + 1);
            return eval_when_cmp(&lhs, &op, &rhs);
        }
    }

    if parts.len() == 3 {
        let lhs = expand_str(parts[0], ctx, depth + 1);
        let op = parts[1].to_ascii_lowercase();
        let rhs = expand_str(parts[2], ctx, depth + 1);
        return eval_when_cmp(&lhs, &op, &rhs);
    }

    if parts.len() == 1 {
        let val = expand_str(parts[0], ctx, depth + 1);
        return is_truthy(&val);
    }

    let joined = parts.join("::");
    let val = expand_str(&joined, ctx, depth + 1);
    is_truthy(&val)
}

fn eval_when_cmp(lhs: &str, op: &str, rhs: &str) -> bool {
    match op {
        "is" | "=" | "==" => lhs.trim() == rhs.trim(),
        "isnot" | "!=" => lhs.trim() != rhs.trim(),
        ">" | "gt" => parse_number(lhs).unwrap_or(0.0) > parse_number(rhs).unwrap_or(0.0),
        "<" | "lt" => parse_number(lhs).unwrap_or(0.0) < parse_number(rhs).unwrap_or(0.0),
        ">=" | "gte" => parse_number(lhs).unwrap_or(0.0) >= parse_number(rhs).unwrap_or(0.0),
        "<=" | "lte" => parse_number(lhs).unwrap_or(0.0) <= parse_number(rhs).unwrap_or(0.0),
        "contains" => lhs.contains(rhs),
        "startswith" => lhs.starts_with(rhs),
        "endswith" => lhs.ends_with(rhs),
        _ => false,
    }
}

fn eval_macro(inner: &str, ctx: &mut CbsContext<'_>, depth: usize) -> String {
    let trimmed = inner.trim();
    if trimmed.is_empty() || trimmed.starts_with("//") {
        return String::new();
    }

    // `{{? expr}}` shorthand expression syntax.
    if let Some(expr_raw) = trimmed.strip_prefix('?')
        && (expr_raw.is_empty() || expr_raw.starts_with(char::is_whitespace))
    {
        let expanded = expand_str(expr_raw.trim(), ctx, depth);
        return eval_expr(&expanded);
    }

    let parts = split_top_level_args(inner);
    let head_raw = parts[0].trim();

    // Handle single-colon shorthand like `{{random:a,b,c}}`, `{{pick:a,b}}`, `{{roll:d20}}`.
    if parts.len() == 1
        && let Some((prefix, rest)) = head_raw.split_once(':')
    {
        let p_lower = prefix.trim().to_ascii_lowercase();
        match p_lower.as_str() {
            "random" | "pick" => {
                let expanded = expand_str(rest, ctx, depth);
                let choices: Vec<&str> = expanded.split(',').collect();
                return pick_choice(&choices, ctx, &p_lower);
            }
            "roll" => {
                let expanded = expand_str(rest.trim(), ctx, depth);
                return eval_roll(&expanded, ctx);
            }
            _ => {}
        }
    }

    let name = head_raw.to_ascii_lowercase();

    // Suppress unsafe/unsupported Risu UI/media/code macros cleanly.
    if UNSAFE_CBS_PREFIXES
        .iter()
        .any(|(prefix, _)| *prefix == name)
    {
        return String::new();
    }

    match name.as_str() {
        "char" => ctx.character.to_string(),
        "user" => ctx
            .vars
            .get("user")
            .cloned()
            .unwrap_or_else(|| "User".to_string()),
        "persona" => ctx.get_var("persona"),
        "br" | "newline" | "linebreak" => "\n".to_string(),
        "blank" | "none" | "hidden_key" | "comment" => String::new(),

        "getvar" | "var" => {
            let key = expand_arg(&parts, 1, ctx, depth);
            ctx.get_var(key.trim())
        }
        "getglobalvar" => {
            let key = expand_arg(&parts, 1, ctx, depth);
            ctx.get_global_var(key.trim())
        }
        "setvar" => {
            let key = expand_arg(&parts, 1, ctx, depth);
            let value = expand_arg(&parts, 2, ctx, depth);
            let key_trimmed = key.trim();
            assign(ctx.vars, key_trimmed, value);
            String::new()
        }
        "setdefaultvar" => {
            let key = expand_arg(&parts, 1, ctx, depth);
            let value = expand_arg(&parts, 2, ctx, depth);
            let key_trimmed = key.trim();
            if ctx.vars.get(key_trimmed).is_none_or(String::is_empty) {
                assign(ctx.vars, key_trimmed, value);
            }
            String::new()
        }
        "addvar" => {
            let key = expand_arg(&parts, 1, ctx, depth);
            let delta_str = expand_arg(&parts, 2, ctx, depth);
            let key_trimmed = key.trim();
            if (1..=128).contains(&key_trimmed.len()) {
                let current = ctx
                    .vars
                    .get(key_trimmed)
                    .and_then(|v| parse_number(v))
                    .unwrap_or(0.0);
                let delta = parse_number(&delta_str).unwrap_or(0.0);
                assign(ctx.vars, key_trimmed, format_number(current + delta));
            }
            String::new()
        }
        "settempvar" => {
            let key = expand_arg(&parts, 1, ctx, depth);
            let value = expand_arg(&parts, 2, ctx, depth);
            let key_trimmed = key.trim();
            assign(&mut ctx.temp_vars, key_trimmed, value);
            String::new()
        }
        "tempvar" | "gettempvar" => {
            let key = expand_arg(&parts, 1, ctx, depth);
            ctx.temp_vars.get(key.trim()).cloned().unwrap_or_default()
        }

        "calc" => {
            let expr = expand_arg(&parts, 1, ctx, depth);
            eval_expr(&expr)
        }
        "add" => {
            let a = parse_number(&expand_arg(&parts, 1, ctx, depth)).unwrap_or(0.0);
            let b = parse_number(&expand_arg(&parts, 2, ctx, depth)).unwrap_or(0.0);
            format_number(a + b)
        }
        "sub" => {
            let a = parse_number(&expand_arg(&parts, 1, ctx, depth)).unwrap_or(0.0);
            let b = parse_number(&expand_arg(&parts, 2, ctx, depth)).unwrap_or(0.0);
            format_number(a - b)
        }
        "mul" => {
            let a = parse_number(&expand_arg(&parts, 1, ctx, depth)).unwrap_or(0.0);
            let b = parse_number(&expand_arg(&parts, 2, ctx, depth)).unwrap_or(0.0);
            format_number(a * b)
        }
        "div" => {
            let a = parse_number(&expand_arg(&parts, 1, ctx, depth)).unwrap_or(0.0);
            let b = parse_number(&expand_arg(&parts, 2, ctx, depth)).unwrap_or(0.0);
            if b == 0.0 {
                "0".to_string()
            } else {
                format_number(a / b)
            }
        }
        "mod" => {
            let a = parse_number(&expand_arg(&parts, 1, ctx, depth)).unwrap_or(0.0);
            let b = parse_number(&expand_arg(&parts, 2, ctx, depth)).unwrap_or(0.0);
            if b == 0.0 {
                "0".to_string()
            } else {
                format_number(a % b)
            }
        }
        "round" => format_number(
            parse_number(&expand_arg(&parts, 1, ctx, depth))
                .unwrap_or(0.0)
                .round(),
        ),
        "floor" => format_number(
            parse_number(&expand_arg(&parts, 1, ctx, depth))
                .unwrap_or(0.0)
                .floor(),
        ),
        "ceil" => format_number(
            parse_number(&expand_arg(&parts, 1, ctx, depth))
                .unwrap_or(0.0)
                .ceil(),
        ),
        "abs" => format_number(
            parse_number(&expand_arg(&parts, 1, ctx, depth))
                .unwrap_or(0.0)
                .abs(),
        ),
        "min" => {
            let nums: Vec<f64> = parts
                .iter()
                .skip(1)
                .filter_map(|p| parse_number(&expand_str(p, ctx, depth)))
                .collect();
            nums.into_iter()
                .reduce(f64::min)
                .map(format_number)
                .unwrap_or_else(|| "0".to_string())
        }
        "max" => {
            let nums: Vec<f64> = parts
                .iter()
                .skip(1)
                .filter_map(|p| parse_number(&expand_str(p, ctx, depth)))
                .collect();
            nums.into_iter()
                .reduce(f64::max)
                .map(format_number)
                .unwrap_or_else(|| "0".to_string())
        }
        "clamp" => {
            let val = parse_number(&expand_arg(&parts, 1, ctx, depth)).unwrap_or(0.0);
            let lo = parse_number(&expand_arg(&parts, 2, ctx, depth)).unwrap_or(0.0);
            let hi = parse_number(&expand_arg(&parts, 3, ctx, depth)).unwrap_or(0.0);
            let (low, high) = if lo <= hi { (lo, hi) } else { (hi, lo) };
            format_number(val.clamp(low, high))
        }

        "equal" => {
            let a = expand_arg(&parts, 1, ctx, depth);
            let b = expand_arg(&parts, 2, ctx, depth);
            bool_str(a == b)
        }
        "not_equal" | "notequal" => {
            let a = expand_arg(&parts, 1, ctx, depth);
            let b = expand_arg(&parts, 2, ctx, depth);
            bool_str(a != b)
        }
        "greater" => {
            let a = parse_number(&expand_arg(&parts, 1, ctx, depth)).unwrap_or(0.0);
            let b = parse_number(&expand_arg(&parts, 2, ctx, depth)).unwrap_or(0.0);
            bool_str(a > b)
        }
        "less" => {
            let a = parse_number(&expand_arg(&parts, 1, ctx, depth)).unwrap_or(0.0);
            let b = parse_number(&expand_arg(&parts, 2, ctx, depth)).unwrap_or(0.0);
            bool_str(a < b)
        }
        "greater_equal" => {
            let a = parse_number(&expand_arg(&parts, 1, ctx, depth)).unwrap_or(0.0);
            let b = parse_number(&expand_arg(&parts, 2, ctx, depth)).unwrap_or(0.0);
            bool_str(a >= b)
        }
        "less_equal" => {
            let a = parse_number(&expand_arg(&parts, 1, ctx, depth)).unwrap_or(0.0);
            let b = parse_number(&expand_arg(&parts, 2, ctx, depth)).unwrap_or(0.0);
            bool_str(a <= b)
        }
        "and" => {
            let a = expand_arg(&parts, 1, ctx, depth);
            let b = expand_arg(&parts, 2, ctx, depth);
            bool_str(is_truthy(&a) && is_truthy(&b))
        }
        "or" => {
            let a = expand_arg(&parts, 1, ctx, depth);
            let b = expand_arg(&parts, 2, ctx, depth);
            bool_str(is_truthy(&a) || is_truthy(&b))
        }
        "not" => {
            let a = expand_arg(&parts, 1, ctx, depth);
            bool_str(!is_truthy(&a))
        }
        "all" => {
            let ok = parts.len() > 1
                && parts
                    .iter()
                    .skip(1)
                    .all(|p| is_truthy(&expand_str(p, ctx, depth)));
            bool_str(ok)
        }
        "any" => {
            let ok = parts
                .iter()
                .skip(1)
                .any(|p| is_truthy(&expand_str(p, ctx, depth)));
            bool_str(ok)
        }

        "lower" => expand_arg(&parts, 1, ctx, depth).to_lowercase(),
        "upper" => expand_arg(&parts, 1, ctx, depth).to_uppercase(),
        "trim" => expand_arg(&parts, 1, ctx, depth).trim().to_string(),
        "capitalize" => {
            let s = expand_arg(&parts, 1, ctx, depth);
            let mut chars = s.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        }
        "replace" => {
            let source = expand_arg(&parts, 1, ctx, depth);
            let from = expand_arg(&parts, 2, ctx, depth);
            let to = expand_arg(&parts, 3, ctx, depth);
            if from.is_empty() {
                source
            } else {
                source.replace(&from, &to)
            }
        }
        "length" => expand_arg(&parts, 1, ctx, depth)
            .chars()
            .count()
            .to_string(),
        "startswith" => {
            let source = expand_arg(&parts, 1, ctx, depth);
            let prefix = expand_arg(&parts, 2, ctx, depth);
            bool_str(source.starts_with(&prefix))
        }
        "endswith" => {
            let source = expand_arg(&parts, 1, ctx, depth);
            let suffix = expand_arg(&parts, 2, ctx, depth);
            bool_str(source.ends_with(&suffix))
        }
        "contains" => {
            let source = expand_arg(&parts, 1, ctx, depth);
            let needle = expand_arg(&parts, 2, ctx, depth);
            bool_str(source.contains(&needle))
        }
        "default" | "??" => {
            let primary = expand_arg(&parts, 1, ctx, depth);
            if !primary.trim().is_empty() && !primary.trim().eq_ignore_ascii_case("null") {
                primary
            } else {
                expand_arg(&parts, 2, ctx, depth)
            }
        }
        "random" | "pick" => {
            let expanded: Vec<String> = parts
                .iter()
                .skip(1)
                .map(|p| expand_str(p, ctx, depth))
                .collect();
            let refs: Vec<&str> = expanded.iter().map(String::as_str).collect();
            pick_choice(&refs, ctx, &name)
        }
        "roll" => {
            let spec = expand_arg(&parts, 1, ctx, depth);
            eval_roll(spec.trim(), ctx)
        }

        // Preserve unrecognized `{{...}}` literally so ordinary prose or
        // mustache syntax is never silently dropped.
        _ => format!("{{{{{inner}}}}}"),
    }
}

fn expand_arg(parts: &[&str], index: usize, ctx: &mut CbsContext<'_>, depth: usize) -> String {
    parts
        .get(index)
        .map(|raw| expand_str(raw, ctx, depth))
        .unwrap_or_default()
}

fn bool_str(b: bool) -> String {
    if b { "1" } else { "0" }.to_string()
}

fn pick_choice(choices: &[&str], ctx: &mut CbsContext<'_>, salt: &str) -> String {
    if choices.is_empty() {
        return String::new();
    }
    let idx = (ctx.next_hash(salt) as usize) % choices.len();
    choices[idx].to_string()
}

fn eval_roll(spec: &str, ctx: &mut CbsContext<'_>) -> String {
    let lower = spec.to_ascii_lowercase();
    let (count, sides) = if let Some((c_str, s_str)) = lower.split_once('d') {
        let count = if c_str.trim().is_empty() {
            1
        } else {
            c_str.trim().parse::<u32>().unwrap_or(1)
        };
        let sides = s_str.trim().parse::<u32>().unwrap_or(6);
        (count, sides)
    } else {
        (1, lower.trim().parse::<u32>().unwrap_or(6))
    };
    let count = count.clamp(1, MAX_ROLL_DICE);
    let sides = sides.clamp(1, MAX_ROLL_SIDES);
    let mut total: u64 = 0;
    for i in 0..count {
        let h = ctx.next_hash(&format!("roll-{i}-{sides}"));
        total += (h % (sides as u64)) + 1;
    }
    total.to_string()
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    fnv1a_64_extend(0xcbf29ce484222325, bytes)
}

fn fnv1a_64_extend(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

// ---------------------------------------------------------------------------
// Bounded recursive-descent expression evaluator for `{{calc::...}}` and `{{? ...}}`
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Token {
    Num(f64),
    Str(String),
    LParen,
    RParen,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    Eq,
    Ne,
    Gt,
    Lt,
    Ge,
    Le,
    And,
    Or,
    Bang,
}

#[derive(Clone, Debug)]
enum ExprVal {
    Num(f64),
    Str(String),
}

impl ExprVal {
    fn as_f64(&self) -> f64 {
        match self {
            ExprVal::Num(n) => {
                if n.is_finite() {
                    *n
                } else {
                    0.0
                }
            }
            ExprVal::Str(s) => parse_number(s).unwrap_or(0.0),
        }
    }

    fn as_bool(&self) -> bool {
        match self {
            ExprVal::Num(n) => n.is_finite() && *n != 0.0,
            ExprVal::Str(s) => is_truthy(s),
        }
    }

    fn as_string(&self) -> String {
        match self {
            ExprVal::Num(n) => format_number(*n),
            ExprVal::Str(s) => s.clone(),
        }
    }
}

fn eval_expr(input: &str) -> String {
    let Some(tokens) = tokenize_expr(input) else {
        return "0".to_string();
    };
    if tokens.is_empty() {
        return "0".to_string();
    }
    let mut parser = ExprParser {
        tokens: &tokens,
        pos: 0,
    };
    match parser.parse_or(0) {
        Some(val) => val.as_string(),
        None => "0".to_string(),
    }
}

fn tokenize_expr(input: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0_usize;

    while i < chars.len() {
        if tokens.len() >= MAX_EXPR_TOKENS {
            return None;
        }
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }

        if c == '"' || c == '\'' {
            let quote = c;
            i += 1;
            let mut s = String::new();
            while i < chars.len() && chars[i] != quote {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 1;
                }
                s.push(chars[i]);
                i += 1;
            }
            if i < chars.len() && chars[i] == quote {
                i += 1;
            }
            tokens.push(Token::Str(s));
            continue;
        }

        let next = chars.get(i + 1).copied();
        match (c, next) {
            ('=', Some('=')) => {
                tokens.push(Token::Eq);
                i += 2;
            }
            ('!', Some('=')) => {
                tokens.push(Token::Ne);
                i += 2;
            }
            ('>', Some('=')) => {
                tokens.push(Token::Ge);
                i += 2;
            }
            ('<', Some('=')) => {
                tokens.push(Token::Le);
                i += 2;
            }
            ('&', Some('&')) => {
                tokens.push(Token::And);
                i += 2;
            }
            ('|', Some('|')) => {
                tokens.push(Token::Or);
                i += 2;
            }
            ('(', _) => {
                tokens.push(Token::LParen);
                i += 1;
            }
            (')', _) => {
                tokens.push(Token::RParen);
                i += 1;
            }
            ('+', _) => {
                tokens.push(Token::Plus);
                i += 1;
            }
            ('-', _) => {
                tokens.push(Token::Minus);
                i += 1;
            }
            ('*', _) => {
                tokens.push(Token::Star);
                i += 1;
            }
            ('/', _) => {
                tokens.push(Token::Slash);
                i += 1;
            }
            ('%', _) => {
                tokens.push(Token::Percent);
                i += 1;
            }
            ('^', _) => {
                tokens.push(Token::Caret);
                i += 1;
            }
            ('>', _) => {
                tokens.push(Token::Gt);
                i += 1;
            }
            ('<', _) => {
                tokens.push(Token::Lt);
                i += 1;
            }
            ('!', _) => {
                tokens.push(Token::Bang);
                i += 1;
            }
            ('=', _) => {
                tokens.push(Token::Eq);
                i += 1;
            }
            (d, _)
                if d.is_ascii_digit() || (d == '.' && next.is_some_and(|n| n.is_ascii_digit())) =>
            {
                let start = i;
                let mut seen_dot = d == '.';
                i += 1;
                while i < chars.len() {
                    if chars[i].is_ascii_digit() {
                        i += 1;
                    } else if chars[i] == '.' && !seen_dot {
                        seen_dot = true;
                        i += 1;
                    } else {
                        break;
                    }
                }
                let raw: String = chars[start..i].iter().collect();
                let num = parse_number(&raw).unwrap_or(0.0);
                tokens.push(Token::Num(num));
            }
            _ => {
                // Bare word/identifier (e.g. `true`, `false`, `Alice`)
                let start = i;
                while i < chars.len()
                    && !chars[i].is_whitespace()
                    && !matches!(
                        chars[i],
                        '(' | ')'
                            | '+'
                            | '-'
                            | '*'
                            | '/'
                            | '%'
                            | '^'
                            | '='
                            | '!'
                            | '>'
                            | '<'
                            | '&'
                            | '|'
                    )
                {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                match word.to_ascii_lowercase().as_str() {
                    "true" => tokens.push(Token::Num(1.0)),
                    "false" | "null" => tokens.push(Token::Num(0.0)),
                    "and" => tokens.push(Token::And),
                    "or" => tokens.push(Token::Or),
                    "not" => tokens.push(Token::Bang),
                    _ => tokens.push(Token::Str(word)),
                }
            }
        }
    }

    Some(tokens)
}

struct ExprParser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> ExprParser<'a> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn parse_or(&mut self, depth: usize) -> Option<ExprVal> {
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        let mut left = self.parse_and(depth + 1)?;
        while matches!(self.peek(), Some(Token::Or)) {
            self.pos += 1;
            let right = self.parse_and(depth + 1)?;
            left = ExprVal::Num(if left.as_bool() || right.as_bool() {
                1.0
            } else {
                0.0
            });
        }
        Some(left)
    }

    fn parse_and(&mut self, depth: usize) -> Option<ExprVal> {
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        let mut left = self.parse_cmp(depth + 1)?;
        while matches!(self.peek(), Some(Token::And)) {
            self.pos += 1;
            let right = self.parse_cmp(depth + 1)?;
            left = ExprVal::Num(if left.as_bool() && right.as_bool() {
                1.0
            } else {
                0.0
            });
        }
        Some(left)
    }

    fn parse_cmp(&mut self, depth: usize) -> Option<ExprVal> {
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        let mut left = self.parse_add(depth + 1)?;
        loop {
            let op = match self.peek() {
                Some(Token::Eq) => 0,
                Some(Token::Ne) => 1,
                Some(Token::Gt) => 2,
                Some(Token::Lt) => 3,
                Some(Token::Ge) => 4,
                Some(Token::Le) => 5,
                _ => break,
            };
            self.pos += 1;
            let right = self.parse_add(depth + 1)?;
            let matched = match op {
                0 => expr_eq(&left, &right),
                1 => !expr_eq(&left, &right),
                2 => left.as_f64() > right.as_f64(),
                3 => left.as_f64() < right.as_f64(),
                4 => left.as_f64() >= right.as_f64(),
                5 => left.as_f64() <= right.as_f64(),
                _ => false,
            };
            left = ExprVal::Num(if matched { 1.0 } else { 0.0 });
        }
        Some(left)
    }

    fn parse_add(&mut self, depth: usize) -> Option<ExprVal> {
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        let mut left = self.parse_mul(depth + 1)?;
        loop {
            match self.peek() {
                Some(Token::Plus) => {
                    self.pos += 1;
                    let right = self.parse_mul(depth + 1)?;
                    left = ExprVal::Num(left.as_f64() + right.as_f64());
                }
                Some(Token::Minus) => {
                    self.pos += 1;
                    let right = self.parse_mul(depth + 1)?;
                    left = ExprVal::Num(left.as_f64() - right.as_f64());
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn parse_mul(&mut self, depth: usize) -> Option<ExprVal> {
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        let mut left = self.parse_pow(depth + 1)?;
        loop {
            match self.peek() {
                Some(Token::Star) => {
                    self.pos += 1;
                    let right = self.parse_pow(depth + 1)?;
                    left = ExprVal::Num(left.as_f64() * right.as_f64());
                }
                Some(Token::Slash) => {
                    self.pos += 1;
                    let right = self.parse_pow(depth + 1)?;
                    let denom = right.as_f64();
                    left = ExprVal::Num(if denom == 0.0 {
                        0.0
                    } else {
                        left.as_f64() / denom
                    });
                }
                Some(Token::Percent) => {
                    self.pos += 1;
                    let right = self.parse_pow(depth + 1)?;
                    let denom = right.as_f64();
                    left = ExprVal::Num(if denom == 0.0 {
                        0.0
                    } else {
                        left.as_f64() % denom
                    });
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn parse_pow(&mut self, depth: usize) -> Option<ExprVal> {
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        let base = self.parse_unary(depth + 1)?;
        if matches!(self.peek(), Some(Token::Caret)) {
            self.pos += 1;
            let exp = self.parse_pow(depth + 1)?;
            let res = base.as_f64().powf(exp.as_f64().clamp(-1000.0, 1000.0));
            Some(ExprVal::Num(if res.is_finite() { res } else { 0.0 }))
        } else {
            Some(base)
        }
    }

    fn parse_unary(&mut self, depth: usize) -> Option<ExprVal> {
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        match self.peek() {
            Some(Token::Minus) => {
                self.pos += 1;
                let val = self.parse_unary(depth + 1)?;
                Some(ExprVal::Num(-val.as_f64()))
            }
            Some(Token::Plus) => {
                self.pos += 1;
                let val = self.parse_unary(depth + 1)?;
                Some(ExprVal::Num(val.as_f64()))
            }
            Some(Token::Bang) => {
                self.pos += 1;
                let val = self.parse_unary(depth + 1)?;
                Some(ExprVal::Num(if val.as_bool() { 0.0 } else { 1.0 }))
            }
            _ => self.parse_primary(depth + 1),
        }
    }

    fn parse_primary(&mut self, depth: usize) -> Option<ExprVal> {
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        match self.peek()?.clone() {
            Token::Num(n) => {
                self.pos += 1;
                Some(ExprVal::Num(n))
            }
            Token::Str(s) => {
                self.pos += 1;
                Some(ExprVal::Str(s))
            }
            Token::LParen => {
                self.pos += 1;
                let inner = self.parse_or(depth + 1)?;
                if matches!(self.peek(), Some(Token::RParen)) {
                    self.pos += 1;
                }
                Some(inner)
            }
            _ => None,
        }
    }
}

fn expr_eq(left: &ExprVal, right: &ExprVal) -> bool {
    match (left, right) {
        (ExprVal::Num(a), ExprVal::Num(b)) => (a - b).abs() < 1e-9,
        _ => left.as_string() == right.as_string(),
    }
}
