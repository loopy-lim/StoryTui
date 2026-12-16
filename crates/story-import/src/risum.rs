//! RisuAI module (`.risum`) decoding.
//!
//! When RisuAI exports a `.charx` it moves three things *out* of `card.json`
//! and into a sibling `module.risum` entry: the character's global lorebook,
//! its regex display scripts, and its trigger scripts (see RisuAI
//! `characterCards.ts` `exportCharacterCard`). Dropping the module therefore
//! silently loses world-info — this decoder recovers the lorebook half.
//!
//! Container layout (`process/modules.ts` `exportModuleLegacy`):
//! `0x6F` magic, `0x00` version, u32-LE payload length, then the payload
//! byte-substituted through the fixed rpack table, then asset entries
//! (`0x01` marker + u32-LE length + rpack-encoded image), `0x00` = EOF.
//! The payload is JSON `{"type":"risuModule","module":{...}}`.
//!
//! The rpack substitution table is reproduced from RisuAI's MIT/AGPL
//! dual-licensed `rpack_map.bin` for format interoperability; the decoder
//! itself is an independent implementation.

use serde::Deserialize;
use story_model::{LorebookEntry, LorebookLogic, LorebookPosition};

use crate::worldinfo::NormalizedBook;

/// rpack decode table: encoded byte → original byte (RisuAI `rpack_map.bin`,
/// second half). `RPACK_DECODE[encoded] == original`.
#[rustfmt::skip]
pub const RPACK_DECODE: [u8; 256] = [
    0x2C, 0xF7, 0x84, 0x8B, 0xC9, 0x65, 0xFB, 0xB6, 0x9F, 0xAE, 0xB3, 0x03, 0x2D, 0x01, 0x69, 0x74,
    0x1F, 0xE4, 0xA3, 0xEC, 0xEE, 0x5C, 0x34, 0x21, 0x93, 0x4A, 0x0F, 0x6A, 0xE2, 0x62, 0x02, 0x9E,
    0x22, 0x9C, 0xFD, 0x3C, 0xFC, 0x71, 0xC7, 0xC6, 0xAD, 0x59, 0x67, 0x05, 0x70, 0x6D, 0x8A, 0x44,
    0x12, 0xFA, 0x24, 0x86, 0x5F, 0xAF, 0xD1, 0x7A, 0x47, 0xCE, 0xFE, 0x50, 0x63, 0xDD, 0x51, 0x06,
    0x6F, 0x18, 0xE0, 0x52, 0xA8, 0x09, 0x9D, 0x56, 0x73, 0x4C, 0xB8, 0x53, 0x6C, 0xC3, 0xA0, 0x0E,
    0x19, 0xCF, 0x3E, 0x0D, 0x7E, 0x07, 0x32, 0x68, 0x46, 0xEA, 0x48, 0xF9, 0x99, 0x2E, 0xAB, 0xA4,
    0x49, 0x20, 0x5E, 0x55, 0x35, 0x38, 0x0C, 0xBC, 0xD3, 0xB1, 0x58, 0x16, 0x79, 0x28, 0x0A, 0x1A,
    0xE1, 0xF2, 0xCD, 0xC4, 0x39, 0xDB, 0xA2, 0xBA, 0x60, 0x72, 0x76, 0x7D, 0x95, 0xEF, 0x7F, 0xC8,
    0xC0, 0xDE, 0x37, 0x94, 0xBF, 0xB5, 0x14, 0x81, 0x92, 0x25, 0x45, 0xAC, 0xE7, 0xF5, 0x66, 0xA7,
    0x2B, 0x36, 0x5A, 0xC1, 0x13, 0xE3, 0x4B, 0x3A, 0xE8, 0x8D, 0x83, 0x1B, 0x7C, 0x27, 0xB0, 0x9A,
    0x42, 0xEB, 0x87, 0xAA, 0xDC, 0x54, 0x8E, 0x78, 0x26, 0xD2, 0x57, 0x29, 0xD4, 0xB7, 0xF8, 0x2F,
    0x8F, 0x89, 0x75, 0xF0, 0x41, 0x77, 0xC2, 0x1E, 0xFF, 0xD8, 0x15, 0x11, 0xE5, 0x04, 0x97, 0x17,
    0xF3, 0x31, 0xD0, 0x9B, 0x00, 0xD7, 0xCA, 0xB4, 0x4F, 0x2A, 0x3B, 0xD9, 0xB2, 0x6B, 0xDA, 0x5D,
    0xA1, 0x3F, 0x30, 0x61, 0xBD, 0x91, 0x3D, 0x4E, 0xE6, 0xDF, 0xBE, 0x4D, 0x82, 0x8C, 0x1D, 0x23,
    0x10, 0x98, 0x64, 0xF4, 0x85, 0x33, 0x7B, 0x90, 0x43, 0xBB, 0xA9, 0x88, 0xF1, 0xD6, 0xA5, 0x1C,
    0xF6, 0xCC, 0x6E, 0xB9, 0x5B, 0x0B, 0x96, 0xED, 0xD5, 0xE9, 0xC5, 0xCB, 0x08, 0xA6, 0x80, 0x40,
];

/// Decoded `module.risum`: the fields the importer can act on. Unknown
/// fields (assets, cjs, backgroundEmbedding) stay in the raw JSON which the
/// caller reports as preserved-but-unexecuted.
#[derive(Debug, Deserialize)]
pub struct RisuModule {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub lorebook: Vec<RisuLoreEntry>,
    #[serde(default)]
    pub regex: Vec<RisuRegexScript>,
    #[serde(default, rename = "trigger")]
    pub trigger_count: TriggerVec,
}

/// A trigger list — opaque to us, only its length is reported.
#[derive(Debug, Default, Deserialize)]
pub struct TriggerVec(Vec<serde_json::Value>);

impl TriggerVec {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Risu regex display script (`customscript`): find/replace pairs applied to
/// rendered text. The pack has no runtime regex stage, so these are counted
/// and preserved, never executed.
#[derive(Debug, Deserialize)]
pub struct RisuRegexScript {
    #[serde(default)]
    pub comment: String,
}

/// Risu lorebook entry (`loreBook` in `database.svelte.ts`). Keys are
/// comma-joined strings; `secondkey` gates `selective`; `mode` marks
/// constants and folder containers.
#[derive(Debug, Deserialize)]
pub struct RisuLoreEntry {
    #[serde(default)]
    pub key: String,
    #[serde(default, rename = "secondkey")]
    pub second_key: String,
    #[serde(default = "default_order")]
    pub insertorder: i64,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub content: String,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default, rename = "alwaysActive")]
    pub always_active: bool,
    #[serde(default)]
    pub selective: bool,
    #[serde(default)]
    pub extentions: Option<RisuLoreExtensions>,
    #[serde(default, rename = "activationPercent")]
    pub activation_percent: Option<f64>,
    #[serde(default, rename = "useRegex")]
    pub use_regex: bool,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct RisuLoreExtensions {
    #[serde(default, rename = "risu_case_sensitive")]
    pub risu_case_sensitive: bool,
}

fn default_order() -> i64 {
    100
}

fn default_mode() -> String {
    "normal".to_string()
}

/// Maximum decoded JSON payload accepted from a `.risum` container (32 MiB).
const MAX_RISUM_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;

/// Extract the raw rpack-decoded JSON payload and embedded binary asset count
/// from a `.risum` legacy binary container.
pub fn extract_risum_payload(bytes: &[u8]) -> Result<(Vec<u8>, usize), String> {
    let mut cursor = 0_usize;
    let read_byte = |cursor: &mut usize| -> Result<u8, String> {
        let byte = *bytes
            .get(*cursor)
            .ok_or_else(|| "module.risum이 예기치 않게 끝났습니다".to_string())?;
        *cursor += 1;
        Ok(byte)
    };
    if read_byte(&mut cursor)? != 0x6F {
        return Err("module.risum의 매직 넘버가 올바르지 않습니다".to_string());
    }
    let version = read_byte(&mut cursor)?;
    if version != 0 {
        return Err(format!(
            "지원하지 않는 module.risum 버전입니다 ({version}) — RisuAI 최신 버전으로 내보내 주세요"
        ));
    }
    let length = bytes
        .get(cursor..cursor + 4)
        .and_then(|slice| slice.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| "module.risum의 길이 필드가 잘렸습니다".to_string())?
        as usize;
    cursor += 4;
    if length > MAX_RISUM_PAYLOAD_BYTES {
        return Err(format!(
            "module.risum 페이로드가 너무 큽니다 ({length} bytes)"
        ));
    }
    let end = cursor
        .checked_add(length)
        .ok_or_else(|| "module.risum의 길이 필드가 오버플로우되었습니다".to_string())?;
    let encoded = bytes
        .get(cursor..end)
        .ok_or_else(|| "module.risum의 페이로드가 잘렸습니다".to_string())?;
    cursor = end;
    let json_bytes: Vec<u8> = encoded.iter().map(|b| RPACK_DECODE[*b as usize]).collect();

    let mut asset_count = 0_usize;
    while cursor < bytes.len() {
        let marker = bytes[cursor];
        cursor += 1;
        match marker {
            0x00 => break,
            0x01 => {
                let asset_len = bytes
                    .get(cursor..cursor + 4)
                    .and_then(|slice| slice.try_into().ok())
                    .map(u32::from_le_bytes)
                    .ok_or_else(|| "module.risum의 에셋 길이 필드가 잘렸습니다".to_string())?
                    as usize;
                cursor += 4;
                let asset_end = cursor
                    .checked_add(asset_len)
                    .ok_or_else(|| "module.risum의 에셋 길이가 오버플로우되었습니다".to_string())?;
                if asset_end > bytes.len() {
                    return Err("module.risum의 에셋 데이터가 잘렸습니다".to_string());
                }
                cursor = asset_end;
                asset_count += 1;
            }
            other => {
                return Err(format!(
                    "module.risum에 알 수 없는 에셋 마커가 있습니다 (0x{other:02X})"
                ));
            }
        }
    }

    Ok((json_bytes, asset_count))
}

/// Extract only the raw rpack-decoded JSON bytes from a `.risum` container.
pub fn extract_risum_json(bytes: &[u8]) -> Result<Vec<u8>, String> {
    extract_risum_payload(bytes).map(|(json, _)| json)
}

/// Decode a `.risum` binary into its module JSON.
pub fn decode_risum(bytes: &[u8]) -> Result<RisuModule, String> {
    let json_bytes = extract_risum_json(bytes)?;
    let wrapper: RisumWrapper = serde_json::from_slice(&json_bytes)
        .map_err(|e| format!("module.risum을 해석하지 못했습니다: {e}"))?;
    Ok(wrapper.module)
}

#[derive(Debug, Deserialize)]
struct RisumWrapper {
    module: RisuModule,
}

/// Normalize the module's global lorebook into the pack vocabulary.
/// `(book, notes)` — notes use the parse-note `(subject, reason)` shape.
pub fn normalize_risum_lore(module: &RisuModule) -> (NormalizedBook, Vec<(String, String)>) {
    let mut notes = Vec::new();
    let mut entries = Vec::new();
    let mut folders = 0_usize;
    let mut disabled = 0_usize;
    let mut index = 0_usize;
    for entry in &module.lorebook {
        // Folder entries are grouping containers with no content.
        if entry.mode == "folder" {
            folders += 1;
            continue;
        }
        if entry.enabled == Some(false) {
            disabled += 1;
            continue;
        }
        if entry.use_regex {
            notes.push((
                "risum.lore".to_string(),
                format!(
                    "엔트리 #{index}의 키는 Risu 정규식 모드(useRegex)입니다 — 리터럴 키로 취급합니다"
                ),
            ));
        }
        let constant = entry.always_active || entry.mode == "constant";
        let keys = split_risu_keys(&entry.key);
        let secondary_keys = if entry.selective {
            split_risu_keys(&entry.second_key)
        } else {
            Vec::new()
        };
        // Risu `selective` = the secondary key must ALSO match, which is
        // `and_any` — and the default when there is nothing to gate.
        let logic = LorebookLogic::AndAny;
        entries.push(LorebookEntry {
            id: format!("risum-{index}"),
            keys,
            secondary_keys,
            logic,
            content: entry.content.clone(),
            constant,
            enabled: true,
            insertion_order: entry.insertorder,
            position: LorebookPosition::BeforeChar,
            case_sensitive: entry
                .extentions
                .as_ref()
                .map(|ext| ext.risu_case_sensitive)
                .unwrap_or(false),
            probability: entry
                .activation_percent
                .map(|percent| percent.clamp(0.0, 100.0).round() as u32)
                .unwrap_or(100),
            priority: None,
            comment: Some(entry.comment.clone()).filter(|c| !c.trim().is_empty()),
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
        notes.push((
            "risum.lore".to_string(),
            format!("폴더 컨테이너 {folders}개는 항목 없이 건너뛰었습니다"),
        ));
    }
    if disabled > 0 {
        notes.push((
            "risum.lore".to_string(),
            format!("비활성 엔트리 {disabled}개는 가져오지 않았습니다"),
        ));
    }
    (
        NormalizedBook {
            name: module.name.clone(),
            scan_depth: None,
            token_budget: None,
            recursive_scanning: false,
            entries,
        },
        notes,
    )
}

/// Risu joins trigger keys with commas in one string; `a, b` is two keys.
fn split_risu_keys(joined: &str) -> Vec<String> {
    joined
        .split(',')
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inverse of `RPACK_DECODE` so tests can build encoded payloads.
    fn rpack_encode(original: u8) -> u8 {
        let mut encode = [0_u8; 256];
        for (original, substituted) in RPACK_DECODE.iter().enumerate() {
            encode[*substituted as usize] = original as u8;
        }
        encode[original as usize]
    }

    fn build_risum(json: &str) -> Vec<u8> {
        let mut bytes = vec![0x6F, 0x00];
        let payload: Vec<u8> = json.as_bytes().iter().map(|b| rpack_encode(*b)).collect();
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&payload);
        bytes.push(0x00);
        bytes
    }

    #[test]
    fn decode_round_trips_module_json() {
        let bytes = build_risum(
            r#"{"type":"risuModule","module":{"name":"세계관","lorebook":[],"regex":[],"trigger":[]}}"#,
        );
        let module = decode_risum(&bytes).expect("decode");
        assert_eq!(module.name, "세계관");
        assert!(module.lorebook.is_empty());
        assert!(module.regex.is_empty());
    }

    #[test]
    fn rejects_bad_magic_and_version() {
        assert!(decode_risum(&[0x00, 0x00, 0, 0, 0, 0]).is_err());
        let bytes = build_risum(r#"{"type":"risuModule","module":{}}"#);
        let mut bad_version = bytes.clone();
        bad_version[1] = 3;
        let error = decode_risum(&bad_version).unwrap_err();
        assert!(error.contains("버전"), "{error}");
    }

    #[test]
    fn lore_maps_keys_selective_constant_and_probability() {
        let json = r#"{"type":"risuModule","module":{"name":"M","lorebook":[
            {"key":"塔, 타워","secondkey":"붕괴","insertorder":40,"comment":"타워 설정",
             "content":"탑은 붕괴 후에도...","mode":"normal","selective":true,
             "alwaysActive":false,"extentions":{"risu_case_sensitive":true},
             "activationPercent":25},
            {"key":"항상","insertorder":10,"content":"상시 설정","mode":"constant"},
            {"key":"","insertorder":5,"content":"폴더","mode":"folder"}
        ],"regex":[{"comment":"표시 정리"}],"trigger":[{},{}]}}"#;
        let module = decode_risum(&build_risum(json)).expect("decode");
        let (book, notes) = normalize_risum_lore(&module);
        assert_eq!(book.entries.len(), 2);
        let tower = &book.entries[0];
        assert_eq!(tower.id, "risum-0");
        assert_eq!(tower.keys, vec!["塔".to_string(), "타워".to_string()]);
        assert_eq!(tower.secondary_keys, vec!["붕괴".to_string()]);
        assert_eq!(tower.logic, LorebookLogic::AndAny);
        assert!(tower.case_sensitive);
        assert_eq!(tower.probability, 25);
        assert_eq!(tower.insertion_order, 40);
        assert_eq!(tower.comment.as_deref(), Some("타워 설정"));
        assert!(!tower.constant);
        let always = &book.entries[1];
        assert!(always.constant);
        assert_eq!(always.keys, vec!["항상".to_string()]);
        assert_eq!(always.probability, 100);
        assert!(
            notes
                .iter()
                .any(|(subject, _)| subject == "risum.lore" && notes_about(&notes, "폴더")),
            "folder note missing: {notes:?}"
        );
        assert_eq!(module.regex.len(), 1);
        assert_eq!(module.trigger_count.len(), 2);
    }

    fn notes_about(_notes: &[(String, String)], needle: &str) -> bool {
        _notes.iter().any(|(_, reason)| reason.contains(needle))
    }
}
