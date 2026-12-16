//! Deterministic timeline domain: paragraph projection and media cues.
//!
//! A committed turn's [`HistoryEntry::narration`] is prose the model wrote;
//! the reading UI lays it out as a sequence of **paragraph blocks** split on
//! blank lines ([`paragraphs`]). [`MediaCue`] attaches at most one picture to
//! a paragraph by 0-based index, so a cue stays meaningful only while the
//! prose it was selected for is unchanged — which is why the engine
//! invalidates cues (to `Some(empty)`, never to `None`) whenever it replaces
//! a turn's text.
//!
//! The three states of [`HistoryEntry::media`] are distinct on purpose:
//!
//! - `None` — no selection has been recorded (every entry written before the
//!   field existed, and every freshly accepted turn). The host may run its
//!   automatic selection for such an entry.
//! - `Some([])` — a selection ran and found nothing, or the prose changed
//!   under cues that had been recorded. Recorded as a deliberate result so a
//!   restart or a republish does not trigger another search.
//! - `Some(cues)` — one cue per paragraph, stored in paragraph order.
//!
//! Pure data and projection functions only: no UI, HTTP, or filesystem
//! (ADR-003). The asset catalog, the selection search, and rendering all live
//! in the host.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::HistoryEntry;
use crate::uuid::Uuid;

/// Most cues one turn may carry.
pub const MAX_MEDIA_CUES: usize = 8;
/// Character cap on [`MediaCue::asset_id`].
pub const MAX_ASSET_ID_CHARS: usize = 128;
/// Character cap on [`MediaCue::alt`].
pub const MAX_ALT_CHARS: usize = 240;
/// Length of [`MediaCue::content_hash`]: a SHA-256 digest in lowercase hex.
pub const CONTENT_HASH_CHARS: usize = 64;

/// One picture attached to one paragraph of a turn's narration.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MediaCue {
    /// 0-based index into [`paragraphs`] of the owning entry's `narration`.
    pub paragraph: u32,
    /// Catalog key of the asset to show (the host resolves it to a path).
    pub asset_id: String,
    /// Lowercase hex SHA-256 of the asset's bytes, pinning the exact picture
    /// the selection was made for (a re-rendered asset with the same id no
    /// longer matches).
    pub content_hash: String,
    /// Accessibility text for the picture.
    #[serde(default)]
    pub alt: String,
    /// The player hid this cue; it stays recorded so it can be shown again.
    #[serde(default)]
    pub hidden: bool,
}

/// Why [`validate_media`] rejected a cue list. Cue-level variants carry
/// `index`: the position of the offending cue in the submitted list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MediaCueViolation {
    /// The list holds more than [`MAX_MEDIA_CUES`] cues.
    TooMany {
        /// Number of cues submitted.
        count: usize,
    },
    /// `paragraph` is not an index into the narration's paragraphs.
    ParagraphOutOfRange {
        /// Position of the cue in the submitted list.
        index: usize,
        /// The rejected index.
        paragraph: u32,
        /// How many paragraphs the narration has.
        paragraph_count: usize,
    },
    /// Two cues point at the same paragraph.
    DuplicateParagraph {
        /// Position of the second cue in the submitted list.
        index: usize,
        /// The repeated index.
        paragraph: u32,
    },
    /// Two cues carry the same `asset_id`.
    DuplicateAsset {
        /// Position of the second cue in the submitted list.
        index: usize,
        /// The repeated asset id.
        asset_id: String,
    },
    /// `asset_id` is empty or whitespace.
    BlankAssetId {
        /// Position of the offending cue in the submitted list.
        index: usize,
    },
    /// `asset_id` exceeds [`MAX_ASSET_ID_CHARS`].
    AssetIdTooLong {
        /// Position of the offending cue in the submitted list.
        index: usize,
        /// Character count of the submitted id.
        chars: usize,
    },
    /// `content_hash` is not [`CONTENT_HASH_CHARS`] lowercase hex characters.
    MalformedContentHash {
        /// Position of the offending cue in the submitted list.
        index: usize,
    },
    /// `alt` exceeds [`MAX_ALT_CHARS`].
    AltTooLong {
        /// Position of the offending cue in the submitted list.
        index: usize,
        /// Character count of the submitted alt text.
        chars: usize,
    },
}

impl fmt::Display for MediaCueViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany { count } => write!(
                f,
                "media holds {count} cues; at most {MAX_MEDIA_CUES} are allowed"
            ),
            Self::ParagraphOutOfRange {
                index,
                paragraph,
                paragraph_count,
            } => write!(
                f,
                "media[{index}] targets paragraph {paragraph}, but the narration has \
                 {paragraph_count} paragraphs"
            ),
            Self::DuplicateParagraph { index, paragraph } => {
                write!(f, "media[{index}] repeats paragraph {paragraph}")
            }
            Self::DuplicateAsset { index, asset_id } => {
                write!(f, "media[{index}] repeats asset id {asset_id:?}")
            }
            Self::BlankAssetId { index } => write!(f, "media[{index}] has a blank asset id"),
            Self::AssetIdTooLong { index, chars } => write!(
                f,
                "media[{index}] asset id is {chars} characters; at most \
                 {MAX_ASSET_ID_CHARS} are allowed"
            ),
            Self::MalformedContentHash { index } => write!(
                f,
                "media[{index}] content hash must be {CONTENT_HASH_CHARS} lowercase hex \
                 characters"
            ),
            Self::AltTooLong { index, chars } => write!(
                f,
                "media[{index}] alt text is {chars} characters; at most {MAX_ALT_CHARS} \
                 are allowed"
            ),
        }
    }
}

impl std::error::Error for MediaCueViolation {}

/// One paragraph of a committed turn, joined with the cue (if any) that
/// targets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParagraphBlock<'a> {
    /// Stable key for this block: see [`paragraph_block_id`].
    pub id: String,
    /// [`HistoryEntry::id`] of the owning turn.
    pub entry_id: Uuid,
    /// [`HistoryEntry::turn`] of the owning turn.
    pub turn: u32,
    /// [`HistoryEntry::scene_id`] of the owning turn.
    pub scene_id: &'a str,
    /// [`HistoryEntry::generation_id`] of the owning turn.
    pub generation_id: Uuid,
    /// 0-based position of this paragraph in the entry's narration.
    pub paragraph: u32,
    /// The paragraph's text, trimmed.
    pub text: &'a str,
    /// The cue targeting this paragraph.
    pub media: Option<&'a MediaCue>,
}

/// The stable key of a paragraph block: `"{turn}:{scene_id}:{generation_id}:p{paragraph}"`.
///
/// It changes exactly when the prose it names is a different turn's: an edit
/// keeps the entry's generation id, while an undone and regenerated turn
/// commits under a new one.
pub fn paragraph_block_id(
    turn: u32,
    scene_id: &str,
    generation_id: Uuid,
    paragraph: u32,
) -> String {
    format!("{turn}:{scene_id}:{generation_id}:p{paragraph}")
}

/// Split `text` into paragraphs on blank lines (lines that are empty or
/// whitespace-only). Leading and trailing blank lines are dropped and each
/// paragraph is trimmed; the line breaks inside a paragraph are kept. A
/// blank-only `text` yields no paragraphs.
pub fn paragraphs(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let end = offset + line.len();
        if line.trim().is_empty() {
            if let Some(from) = start.take() {
                out.push(text[from..offset].trim());
            }
        } else if start.is_none() {
            start = Some(offset);
        }
        offset = end;
    }
    if let Some(from) = start {
        out.push(text[from..].trim());
    }
    out
}

/// `true` when `hash` is exactly [`CONTENT_HASH_CHARS`] lowercase hexadecimal
/// characters (a SHA-256 digest as [`MediaCue::content_hash`] carries it).
pub fn is_content_hash(hash: &str) -> bool {
    hash.len() == CONTENT_HASH_CHARS
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Check `cues` against the limits every recorded list obeys: at most
/// [`MAX_MEDIA_CUES`] cues, each targeting a paragraph below
/// `paragraph_count`, at most one cue per paragraph and per asset id, and
/// bounded `asset_id` / `content_hash` / `alt` fields. Returns the first
/// violation in list order.
pub fn validate_media(cues: &[MediaCue], paragraph_count: usize) -> Result<(), MediaCueViolation> {
    if cues.len() > MAX_MEDIA_CUES {
        return Err(MediaCueViolation::TooMany { count: cues.len() });
    }
    for (index, cue) in cues.iter().enumerate() {
        let paragraph = cue.paragraph;
        if usize::try_from(paragraph).map_or(true, |paragraph| paragraph >= paragraph_count) {
            return Err(MediaCueViolation::ParagraphOutOfRange {
                index,
                paragraph,
                paragraph_count,
            });
        }
        if cue.asset_id.trim().is_empty() {
            return Err(MediaCueViolation::BlankAssetId { index });
        }
        let asset_chars = cue.asset_id.chars().count();
        if asset_chars > MAX_ASSET_ID_CHARS {
            return Err(MediaCueViolation::AssetIdTooLong {
                index,
                chars: asset_chars,
            });
        }
        if !is_content_hash(&cue.content_hash) {
            return Err(MediaCueViolation::MalformedContentHash { index });
        }
        let alt_chars = cue.alt.chars().count();
        if alt_chars > MAX_ALT_CHARS {
            return Err(MediaCueViolation::AltTooLong {
                index,
                chars: alt_chars,
            });
        }
        let repeats_paragraph = cues[..index]
            .iter()
            .any(|earlier| earlier.paragraph == paragraph);
        let repeats_asset = cues[..index]
            .iter()
            .any(|earlier| earlier.asset_id == cue.asset_id);
        if repeats_paragraph {
            return Err(MediaCueViolation::DuplicateParagraph { index, paragraph });
        }
        if repeats_asset {
            return Err(MediaCueViolation::DuplicateAsset {
                index,
                asset_id: cue.asset_id.clone(),
            });
        }
    }
    Ok(())
}

/// Project `entry` into its paragraph blocks, in paragraph order.
///
/// Every entry projects the same way whether or not it carries cues: an
/// entry written before media existed (`media == None`) yields blocks with
/// `media == None`, so legacy narration renders as text and nothing else.
/// A cue whose paragraph index no longer exists in the narration (only
/// possible in a hand-edited save) is skipped rather than guessed at.
pub fn paragraph_blocks(entry: &HistoryEntry) -> Vec<ParagraphBlock<'_>> {
    let cues = entry.media.as_deref().unwrap_or(&[]);
    paragraphs(&entry.narration)
        .into_iter()
        .enumerate()
        .map(|(paragraph, text)| {
            let paragraph = u32::try_from(paragraph).unwrap_or(u32::MAX);
            ParagraphBlock {
                id: paragraph_block_id(entry.turn, &entry.scene_id, entry.generation_id, paragraph),
                entry_id: entry.id,
                turn: entry.turn,
                scene_id: entry.scene_id.as_str(),
                generation_id: entry.generation_id,
                paragraph,
                text,
                media: cues.iter().find(|cue| cue.paragraph == paragraph),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(byte: u8) -> String {
        std::iter::repeat_n(char::from(byte), CONTENT_HASH_CHARS).collect()
    }

    fn cue(paragraph: u32, asset_id: &str) -> MediaCue {
        MediaCue {
            paragraph,
            asset_id: asset_id.to_string(),
            content_hash: hash(b'a'),
            alt: String::new(),
            hidden: false,
        }
    }

    #[test]
    fn paragraphs_split_on_blank_lines_only() {
        assert_eq!(
            paragraphs("비가 그쳤다.\n유나가 찻잔을 내려놓는다.\n\n창밖은 아직 흐렸다."),
            vec![
                "비가 그쳤다.\n유나가 찻잔을 내려놓는다.",
                "창밖은 아직 흐렸다."
            ]
        );
    }

    #[test]
    fn paragraphs_trim_blank_and_whitespace_lines_and_keep_inner_breaks() {
        assert_eq!(
            paragraphs("\n\n  비가 그쳤다.  \n   \n\t\n유나가 웃는다.\n\n"),
            vec!["비가 그쳤다.", "유나가 웃는다."]
        );
        assert_eq!(paragraphs("한 문단, 줄 없음"), vec!["한 문단, 줄 없음"]);
        assert!(paragraphs("").is_empty());
        assert!(paragraphs(" \n\r\n\t").is_empty());
    }

    #[test]
    fn paragraphs_handle_crlf_and_bare_lf_identically() {
        assert_eq!(
            paragraphs("첫째\r\n둘째\r\n\r\n셋째"),
            vec!["첫째\r\n둘째", "셋째"]
        );
        assert_eq!(paragraphs("한\r\n\r\n두"), vec!["한", "두"]);
    }

    #[test]
    fn content_hash_requires_lowercase_hex_of_the_right_length() {
        assert!(is_content_hash(&hash(b'0')));
        assert!(is_content_hash(&hash(b'f')));
        assert!(!is_content_hash(&hash(b'A')), "uppercase is rejected");
        assert!(!is_content_hash(&hash(b'g')));
        assert!(!is_content_hash(&hash(b'a')[..63]));
        assert!(!is_content_hash(""), "empty is not a digest");
        let mut long = hash(b'a');
        long.push('a');
        assert!(!is_content_hash(&long));
    }

    #[test]
    fn validate_accepts_a_bounded_list_and_rejects_each_violation() {
        validate_media(&[cue(0, "cafe-rain"), cue(2, "cafe-cup")], 3).unwrap();
        validate_media(&[], 0).unwrap();

        assert_eq!(
            validate_media(&[cue(3, "x")], 3),
            Err(MediaCueViolation::ParagraphOutOfRange {
                index: 0,
                paragraph: 3,
                paragraph_count: 3
            })
        );
        assert_eq!(
            validate_media(&[cue(0, "x"), cue(0, "y")], 3),
            Err(MediaCueViolation::DuplicateParagraph {
                index: 1,
                paragraph: 0
            })
        );
        assert_eq!(
            validate_media(&[cue(0, "x"), cue(1, "x")], 3),
            Err(MediaCueViolation::DuplicateAsset {
                index: 1,
                asset_id: "x".to_string()
            })
        );
        assert_eq!(
            validate_media(&[cue(0, "  ")], 3),
            Err(MediaCueViolation::BlankAssetId { index: 0 })
        );
        let mut long_id = cue(0, "");
        long_id.asset_id = "a".repeat(MAX_ASSET_ID_CHARS + 1);
        assert_eq!(
            validate_media(std::slice::from_ref(&long_id), 3),
            Err(MediaCueViolation::AssetIdTooLong {
                index: 0,
                chars: MAX_ASSET_ID_CHARS + 1
            })
        );
        let mut bad_hash = cue(0, "x");
        bad_hash.content_hash = hash(b'A');
        assert_eq!(
            validate_media(std::slice::from_ref(&bad_hash), 3),
            Err(MediaCueViolation::MalformedContentHash { index: 0 })
        );
        let mut long_alt = cue(0, "x");
        long_alt.alt = "설명".repeat(MAX_ALT_CHARS / 2 + 1);
        assert_eq!(
            validate_media(std::slice::from_ref(&long_alt), 3),
            Err(MediaCueViolation::AltTooLong {
                index: 0,
                chars: long_alt.alt.chars().count()
            })
        );
        let too_many: Vec<MediaCue> = (0..=MAX_MEDIA_CUES)
            .map(|paragraph| cue(paragraph as u32, &format!("asset-{paragraph}")))
            .collect();
        assert_eq!(
            validate_media(&too_many, 64),
            Err(MediaCueViolation::TooMany {
                count: MAX_MEDIA_CUES + 1
            })
        );
    }

    #[test]
    fn validate_reports_a_repeated_paragraph_before_a_repeated_asset() {
        let repeated = [cue(0, "x"), cue(0, "x")];
        assert_eq!(
            validate_media(&repeated, 3),
            Err(MediaCueViolation::DuplicateParagraph {
                index: 1,
                paragraph: 0
            }),
            "one violation per cue is reported, paragraph before asset"
        );
    }

    #[test]
    fn media_cue_serde_defaults_alt_and_hidden_and_round_trips() {
        let minimal: MediaCue = serde_json::from_str(&format!(
            r#"{{"paragraph":1,"asset_id":"cafe-rain","content_hash":"{}"}}"#,
            hash(b'b')
        ))
        .unwrap();
        assert_eq!(minimal.alt, "");
        assert!(!minimal.hidden);

        let full = MediaCue {
            paragraph: 1,
            asset_id: "cafe-rain".to_string(),
            content_hash: hash(b'b'),
            alt: "빗물이 흐르는 카페 창문".to_string(),
            hidden: true,
        };
        let json = serde_json::to_string(&full).unwrap();
        let back: MediaCue = serde_json::from_str(&json).unwrap();
        assert_eq!(back, full);
        assert_eq!(back.alt, "빗물이 흐르는 카페 창문");
        assert!(back.hidden);
    }

    #[test]
    fn paragraph_blocks_join_cues_by_index_and_keep_legacy_entries_as_text() {
        let mut entry = crate::history::HistoryEntry {
            id: Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap(),
            turn: 7,
            scene_id: "cafe-namu".to_string(),
            created_at: crate::chrono::DateTime::from_timestamp(0, 0).unwrap(),
            narration: "비가 그쳤다.\n\n유나가 웃는다.\n\n\n찻잔이 식는다.".to_string(),
            narration_source_en: None,
            player_action: None,
            choices: Vec::new(),
            applied_patch: crate::StatePatch::default(),
            generation_id: Uuid::parse_str("22222222-2222-2222-2222-222222222222").unwrap(),
            media: Some(vec![cue(2, "tea-cold")]),
        };
        let generation = entry.generation_id;
        let blocks = paragraph_blocks(&entry);
        assert_eq!(
            blocks
                .iter()
                .map(|block| (block.paragraph, block.text))
                .collect::<Vec<_>>(),
            vec![
                (0, "비가 그쳤다."),
                (1, "유나가 웃는다."),
                (2, "찻잔이 식는다.")
            ]
        );
        assert_eq!(blocks[0].media, None);
        assert_eq!(blocks[2].media, Some(&entry.media.as_deref().unwrap()[0]));
        assert_eq!(
            blocks[2].id,
            format!("7:cafe-namu:{generation}:p2"),
            "the block id names turn, scene, generation, and paragraph"
        );
        assert_ne!(blocks[0].id, blocks[2].id);
        assert_eq!(blocks[0].entry_id, entry.id);
        assert_eq!(blocks[0].scene_id, "cafe-namu");
        assert_eq!(blocks[0].generation_id, generation);

        entry.media = None;
        let legacy = paragraph_blocks(&entry);
        assert_eq!(legacy.len(), 3);
        assert!(
            legacy.iter().all(|block| block.media.is_none()),
            "legacy narration projects to text blocks without cues"
        );

        entry.media = Some(vec![cue(9, "gone")]);
        assert!(
            paragraph_blocks(&entry)
                .iter()
                .all(|block| block.media.is_none()),
            "a cue past the end of the narration is skipped"
        );
    }

    #[test]
    fn violation_messages_name_the_cause() {
        assert_eq!(
            MediaCueViolation::ParagraphOutOfRange {
                index: 1,
                paragraph: 5,
                paragraph_count: 2
            }
            .to_string(),
            "media[1] targets paragraph 5, but the narration has 2 paragraphs"
        );
        assert_eq!(
            MediaCueViolation::MalformedContentHash { index: 0 }.to_string(),
            "media[0] content hash must be 64 lowercase hex characters"
        );
    }
}
