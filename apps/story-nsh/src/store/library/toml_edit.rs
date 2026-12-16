//! Rewrite one string key of a TOML document the library edits, without a
//! TOML crate: the title in `story.toml`, and the first character's name and
//! description in `characters.toml`. Only the edited key's span changes; the
//! rest of the file stays as the importer wrote it.

/// The document with `key`'s value replaced in the first `[[table]]` row
/// (`None`: among the top-level keys, before the first header). A key the
/// row lacks is added at the row's end. A table the document lacks leaves it
/// unchanged.
pub fn set_string(text: &str, table: Option<&str>, key: &str, value: &str) -> String {
    let Some((start, end)) = row_span(text, table) else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len() + value.len());
    out.push_str(&text[..start]);
    let mut cursor = start;
    let mut replaced = false;
    while cursor < end {
        let line_end = line_end(text, cursor).min(end);
        if !replaced && let Some(eq) = assignment(&text[cursor..line_end], key) {
            out.push_str(&text[cursor..cursor + eq]);
            out.push(' ');
            out.push_str(&string_value(value));
            cursor = scan_value(text, cursor + eq).min(end);
            replaced = true;
            continue;
        }
        if let Some(eq) = assignment(&text[cursor..line_end], "") {
            // Another key: step over its value, which may span lines.
            let past = scan_value(text, cursor + eq).min(end);
            out.push_str(&text[cursor..past]);
            cursor = past;
            continue;
        }
        out.push_str(&text[cursor..line_end]);
        cursor = line_end;
    }
    if replaced {
        out.push_str(&text[end..]);
        return out;
    }
    // Added after the row's last line, before any blank line ahead of the
    // next header.
    let mut insert = end;
    for line in text[start..end].split_inclusive('\n').rev() {
        if line.trim().is_empty() {
            insert -= line.len();
        } else {
            break;
        }
    }
    let mut out = String::with_capacity(text.len() + value.len() + 32);
    out.push_str(&text[..insert]);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(key);
    out.push_str(" = ");
    out.push_str(&string_value(value));
    out.push('\n');
    out.push_str(&text[insert..]);
    out
}

/// The string `key` holds in the first `[[table]]` row (`None`: among the
/// top-level keys), as TOML decodes it; `None` when the key, the table or a
/// string value is missing.
pub fn get_string(text: &str, table: Option<&str>, key: &str) -> Option<String> {
    let (start, end) = row_span(text, table)?;
    let mut cursor = start;
    while cursor < end {
        let line_end = line_end(text, cursor).min(end);
        if let Some(eq) = assignment(&text[cursor..line_end], key) {
            let value_start = cursor + eq;
            let value_end = scan_value(text, value_start).min(text.len());
            let value = text[value_start..value_end].trim_start();
            return decode_string(value);
        }
        cursor = match assignment(&text[cursor..line_end], "") {
            Some(eq) => scan_value(text, cursor + eq).min(end),
            None => line_end,
        };
    }
    None
}

/// A TOML string token (basic, literal, or their multi-line forms) as text.
fn decode_string(token: &str) -> Option<String> {
    let (quote, multi) = if token.starts_with("'''") {
        ('\'', true)
    } else if token.starts_with("\"\"\"") {
        ('"', true)
    } else if token.starts_with('\'') {
        ('\'', false)
    } else if token.starts_with('"') {
        ('"', false)
    } else {
        return None;
    };
    let fence = std::iter::repeat_n(quote, if multi { 3 } else { 1 }).collect::<String>();
    let body = token.strip_prefix(&fence)?.strip_suffix(&fence)?;
    let body = if multi {
        body.strip_prefix('\n').unwrap_or(body)
    } else {
        body
    };
    if quote == '\'' {
        return Some(body.to_owned());
    }
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next()? {
            'b' => out.push('\u{8}'),
            't' => out.push('\t'),
            'n' => out.push('\n'),
            'f' => out.push('\u{c}'),
            'r' => out.push('\r'),
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            'u' => {
                let hex = chars.by_ref().take(4).collect::<String>();
                out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            }
            'U' => {
                let hex = chars.by_ref().take(8).collect::<String>();
                out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            }
            // A backslash at a line end continues the line: the whitespace
            // up to the next non-space is dropped, and that char is kept.
            c if c.is_whitespace() => {
                for next in chars.by_ref() {
                    if !next.is_whitespace() {
                        out.push(next);
                        break;
                    }
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Where the table's row starts and ends: after its header line up to the
/// next line that opens a header, stepping over values that span lines so a
/// `[` inside a string or an array is not taken for one.
fn row_span(text: &str, table: Option<&str>) -> Option<(usize, usize)> {
    let start = match table {
        None => 0,
        Some(name) => {
            let header = format!("[[{name}]]");
            let mut cursor = 0;
            let mut found = None;
            while cursor < text.len() {
                let end = line_end(text, cursor);
                if text[cursor..end].trim() == header {
                    found = Some(end);
                    break;
                }
                cursor = end;
            }
            found?
        }
    };
    let mut cursor = start;
    while cursor < text.len() {
        let end = line_end(text, cursor);
        if let Some(eq) = assignment(&text[cursor..end], "") {
            cursor = scan_value(text, cursor + eq);
            continue;
        }
        if text[cursor..end].trim_start().starts_with('[') {
            return Some((start, cursor));
        }
        cursor = end;
    }
    Some((start, text.len()))
}

/// The offset just past the line ending at or after `from` (the newline
/// included), or the text's end.
fn line_end(text: &str, from: usize) -> usize {
    text[from..]
        .find('\n')
        .map_or(text.len(), |offset| from + offset + 1)
}

/// Where the line's `=` ends, when the line assigns a bare key (`key`:
/// that key; `""`: any). A `=` inside a quoted key or a comment is none.
fn assignment(line: &str, key: &str) -> Option<usize> {
    let mut quote = None;
    for (index, ch) in line.char_indices() {
        match (quote, ch) {
            (Some(open), _) if ch == open => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(ch),
            (None, '#') => return None,
            (None, '=') => {
                let name = line[..index].trim();
                let bare = name.trim_matches(['"', '\'']);
                let bare = !bare.is_empty()
                    && bare
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
                let wanted = key.is_empty() || name.trim_matches(['"', '\'']) == key;
                return (bare && wanted).then(|| index + 1);
            }
            _ => {}
        }
    }
    None
}

/// The offset just past the TOML value that starts at or after `from`: a
/// string (single- or multi-line, basic or literal), an array or inline
/// table, or a bare scalar up to its line's end.
fn scan_value(text: &str, from: usize) -> usize {
    let mut cursor = from;
    let mut depth = 0usize;
    while let Some(ch) = text[cursor..].chars().next() {
        if ch.is_whitespace() {
            cursor += ch.len_utf8();
            continue;
        }
        if ch == '\'' || ch == '"' {
            cursor = skip_string(text, cursor);
        } else if ch == '[' || ch == '{' {
            depth += 1;
            cursor += 1;
        } else if (ch == ']' || ch == '}') && depth > 0 {
            depth -= 1;
            cursor += 1;
        } else if depth == 0 {
            let end = line_end(text, cursor);
            return cursor + text[cursor..end].trim_end().len();
        } else {
            cursor += ch.len_utf8();
        }
        if depth == 0 {
            return cursor;
        }
    }
    cursor
}

/// The offset just past the string opening at `from`.
fn skip_string(text: &str, from: usize) -> usize {
    let quote = text[from..].chars().next().unwrap();
    let triple = std::iter::repeat_n(quote, 3).collect::<String>();
    let multi = text[from..].starts_with(&triple);
    let close = if multi { triple } else { quote.to_string() };
    let mut cursor = from + close.len();
    let mut escaped = false;
    while let Some(ch) = text[cursor..].chars().next() {
        if escaped {
            escaped = false;
        } else if ch == '\\' && quote == '"' {
            escaped = true;
        } else if text[cursor..].starts_with(&close) {
            return cursor + close.len();
        }
        cursor += ch.len_utf8();
    }
    text.len()
}

/// `value` as a TOML string: a basic string, or a multi-line basic string
/// once it holds a newline (the one after the opening delimiter is trimmed).
fn string_value(value: &str) -> String {
    let escaped = escape_basic(value);
    if value.contains('\n') {
        format!("\"\"\"\n{escaped}\"\"\"")
    } else {
        format!("\"{escaped}\"")
    }
}

fn escape_basic(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\t' => out.push(ch),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::set_string;

    #[test]
    fn replaces_top_level_and_nested_strings_in_place() {
        let story = "schema_version = \"1.0.0\"\ntitle = \"비가 그친 뒤\"\nlanguage = \"ko-KR\"\n\n[initial_state]\nchapter = \"chapter-1\"\n";
        let edited = set_string(story, None, "title", "새 \"제목\"");
        assert!(
            edited.starts_with("schema_version = \"1.0.0\"\ntitle = \"새 \\\"제목\\\"\"\nlanguage")
        );
        assert!(edited.ends_with("[initial_state]\nchapter = \"chapter-1\"\n"));
        let characters = "schema_version = \"1.0.0\"\n\n[[characters]]\nid = \"yuna\"\nname = \"한유나\"\ndescription_md = '''첫 줄\n[Settings: 하루 3끼]\nname = \"속임수\"'''\nage = 29\n\n[[characters]]\nid = \"other\"\nname = \"다른 이\"\n";
        let edited = set_string(characters, Some("characters"), "name", "유나");
        assert!(edited.contains("name = \"유나\"\ndescription_md = '''첫"));
        assert!(edited.contains("[Settings: 하루 3끼]\nname = \"속임수\"'''"));
        assert!(edited.contains("id = \"other\"\nname = \"다른 이\""));
        let edited = set_string(
            characters,
            Some("characters"),
            "description_md",
            "a \"b\"\nc\\d",
        );
        assert!(edited.contains("description_md = \"\"\"\na \\\"b\\\"\nc\\\\d\"\"\"\nage = 29"));
        assert_eq!(
            set_string(characters, Some("cast"), "name", "x"),
            characters
        );
    }

    #[test]
    fn reads_the_string_a_row_holds() {
        use super::get_string;
        let characters = "[[characters]]\nid = \"yuna\"\nname = \"한유나\"\ndescription_md = '''첫 줄\n둘째 \"줄\"'''\nage = 29\n\n[[characters]]\nname = \"다른 이\"\n";
        assert_eq!(
            get_string(characters, Some("characters"), "description_md").as_deref(),
            Some("첫 줄\n둘째 \"줄\"")
        );
        assert_eq!(
            get_string(characters, Some("characters"), "name").as_deref(),
            Some("한유나")
        );
        assert_eq!(get_string(characters, Some("characters"), "age"), None);
        let edited = set_string(
            characters,
            Some("characters"),
            "description_md",
            "a \"b\"\n\u{1}c\\d",
        );
        assert_eq!(
            get_string(&edited, Some("characters"), "description_md").as_deref(),
            Some("a \"b\"\n\u{1}c\\d")
        );
        assert_eq!(
            get_string("title = \"x\"\n", None, "title").as_deref(),
            Some("x")
        );
    }

    #[test]
    fn adds_a_missing_key_at_the_row_end() {
        let characters =
            "[[characters]]\nid = \"yuna\"\nname = \"한유나\"\n\n[[characters]]\nid = \"other\"\n";
        let edited = set_string(characters, Some("characters"), "description_md", "설명");
        assert!(edited.contains(
            "name = \"한유나\"\ndescription_md = \"설명\"\n\n[[characters]]\nid = \"other\""
        ));
        assert_eq!(
            set_string(&edited, Some("characters"), "description_md", "설명"),
            edited
        );
        let story = "title = \"t\"\n";
        assert_eq!(
            set_string(story, None, "story_id", "x"),
            "title = \"t\"\nstory_id = \"x\"\n"
        );
        let arrays = "[[characters]]\nlikes = [\n  \"[괄호]\",\n  \"b\",\n]\nname = \"x\"\n";
        assert!(set_string(arrays, Some("characters"), "name", "y").ends_with("name = \"y\"\n"));
    }
}
