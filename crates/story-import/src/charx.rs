//! RisuAI CHARX (`.charx`) parsing: a zip container whose root `card.json`
//! holds a Character Card V2/V3 JSON object while the remaining entries are
//! assets referenced from the card via `embeded://<path>` URIs (Character
//! Card V3 spec, "CHARX" section).
//!
//! Policy: the card JSON goes through the same lenient [`crate::card`]
//! pipeline as every other format — the untouched JSON still ships in
//! `sources/card.json`. The avatar and background are unpacked into the
//! pack's image slots. Every other referenced asset that verifies as an
//! image, audio or video is unpacked into [`ParsedCard::media`] for the
//! caller to store: never trusted by name or extension, never fetched over
//! the network, never decompressed past a cap, and every skip is counted.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek};
use std::path::Path;

use base64::Engine as _;

use crate::card::{
    AvatarImage, ParsedCard, data_avatar_asset_index, data_background_asset_index, parse_card_json,
};
use crate::media::{self, ExtractedMedia, MediaLimits};
use crate::risum::{decode_risum, normalize_risum_lore};

/// Decompressed-size cap for entries we unpack. The spec lets applications
/// reject oversized files, and the pack can only carry a card JSON and an
/// avatar — anything larger is pathological.
const MAX_ENTRY_BYTES: u64 = 64 * 1024 * 1024;

/// Parse a `.charx` container: extract the root `card.json`, resolve the
/// avatar and background from `embeded://` asset URIs when present, and
/// unpack the remaining referenced media (see the module docs).
pub fn parse_charx(bytes: &[u8]) -> Result<ParsedCard, String> {
    parse_charx_with_limits(bytes, MediaLimits::default())
}

fn parse_charx_with_limits(bytes: &[u8], limits: MediaLimits) -> Result<ParsedCard, String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|error| {
        format!("CHARX zip을 열지 못했습니다 (손상되었거나 zip이 아닙니다): {error}")
    })?;

    if archive.len() > 16_384 {
        return Err("CHARX 파일 항목이 너무 많습니다".into());
    }
    let card_text = read_card_json(&mut archive)?;
    let mut parsed = parse_card_json(&card_text)?;
    // Assets already consumed by the avatar/background passes, by index, so
    // the media pass reports neither an unpacked asset nor a miss twice.
    let mut taken: Vec<usize> = Vec::new();
    let mut consumed: Vec<String> = Vec::new();
    if let Some(claim) = resolve_embeded_avatar(&mut parsed, &mut archive) {
        taken.push(claim.asset);
        consumed.extend(claim.entry);
    }
    if let Some(claim) = resolve_embeded_background(&mut parsed, &mut archive) {
        taken.push(claim.asset);
        consumed.extend(claim.entry);
    }
    if let Some(path) = resolve_module_risum(&mut parsed, &mut archive) {
        consumed.push(path);
    }
    let assets = &parsed.card_data.assets;
    taken.extend(data_avatar_asset_index(assets));
    taken.extend(data_background_asset_index(assets));
    let pass = extract_additional_media(&mut parsed, &mut archive, &taken, limits);
    parsed.media = pass.media;
    consumed.extend(pass.consumed.iter().cloned());
    parsed.notes.extend(pass.notes);
    note_container_files(&mut parsed, &mut archive, &consumed);
    Ok(parsed)
}

/// An asset claimed by the avatar or background pass: its index among
/// `card_data.assets` and the container entry it consumed when the read
/// succeeded.
struct Claim {
    asset: usize,
    entry: Option<String>,
}

/// Read the root `card.json`, tolerating `./card.json`-style spellings and
/// nested copies. The spec names `card.json` at the zip root; the scan is a
/// leniency for exporters that prepend a path segment.
fn read_card_json<R: Read + Seek>(archive: &mut zip::ZipArchive<R>) -> Result<String, String> {
    if let Ok(mut file) = archive.by_name("card.json") {
        return read_zip_text(&mut file);
    }
    for index in 0..archive.len() {
        let mut file = match archive.by_index(index) {
            Ok(file) => file,
            Err(error) => return Err(entry_scan_error(&error)),
        };
        if let Ok(name) = file.name()
            && media::safe_relative_path(&name)
                .is_some_and(|path| path.rsplit('/').next() == Some("card.json"))
        {
            return read_zip_text(&mut file);
        }
    }
    Err("CHARX 안에 card.json이 없습니다. 캐릭터 카드 CHARX 파일이 맞는지 확인하세요.".to_string())
}

/// Map a failed entry read to a Korean message; encrypted archives get
/// their own guidance instead of the raw zip error.
fn entry_scan_error(error: &zip::result::ZipError) -> String {
    if error.to_string().to_ascii_lowercase().contains("password") {
        "암호화된 CHARX는 지원하지 않습니다. 암호를 제거한 zip으로 다시 내보내 주세요.".to_string()
    } else {
        format!("CHARX zip을 훑지 못했습니다: {error}")
    }
}

fn read_zip_text<R: Read>(file: &mut zip::read::ZipFile<'_, R>) -> Result<String, String> {
    if file.size() > MAX_ENTRY_BYTES {
        return Err(format!(
            "CHARX의 card.json이 너무 큽니다 (압축 해제 상한 {MAX_ENTRY_BYTES}바이트 초과)"
        ));
    }
    let mut text = String::new();
    if file.is_symlink() || file.is_dir() {
        return Err("일반 파일이 아닌 card.json입니다".into());
    }
    file.take(MAX_ENTRY_BYTES + 1).read_to_string(&mut text).map_err(|error| {
        format!(
            "CHARX의 card.json을 읽지 못했습니다 (암호화되었거나 손상되었을 수 있습니다): {error}"
        )
    })?;
    if text.len() as u64 > MAX_ENTRY_BYTES {
        return Err("card.json 압축 해제 한도 초과".into());
    }
    Ok(text)
}

/// Resolve the avatar from `embeded://` asset URIs against the container's
/// entries. A missing or unreadable path keeps the import alive — the note
/// the card parser already recorded is sharpened instead.
fn resolve_embeded_avatar<R: Read + Seek>(
    parsed: &mut ParsedCard,
    archive: &mut zip::ZipArchive<R>,
) -> Option<Claim> {
    // A data-URI avatar already extracted wins, matching the PNG-path
    // convention where the embedded data is primary.
    if parsed.canonical.avatar.is_some() {
        return None;
    }
    let candidates: Vec<usize> = parsed
        .card_data
        .assets
        .iter()
        .enumerate()
        .filter(|(_, asset)| asset.uri.starts_with("embeded://") && asset.is_avatar())
        .map(|(index, _)| index)
        .collect();
    let asset = candidates
        .iter()
        .copied()
        .find(|&index| {
            parsed.card_data.assets[index]
                .name
                .eq_ignore_ascii_case("main")
        })
        .or_else(|| candidates.first().copied())?;
    let path = parsed.card_data.assets[asset]
        .uri
        .strip_prefix("embeded://")?
        .to_string();

    // The "external URI" note parse_card_json left behind no longer applies.
    parsed
        .notes
        .retain(|(subject, _)| subject != "assets.avatar");

    let Some((bytes, entry_path)) = read_entry(archive, &path) else {
        parsed.notes.push((
            "assets.avatar".to_string(),
            format!("embeded:// 경로를 CHARX에서 찾지 못했습니다 ({path}) — 아바타 생략"),
        ));
        return Some(Claim { asset, entry: None });
    };
    parsed.canonical.avatar = Some(AvatarImage {
        bytes,
        extension: image_extension(&entry_path),
    });
    parsed.notes.push((
        "assets.avatar".to_string(),
        "CHARX embeded:// 자산에서 아바타를 복원했습니다".to_string(),
    ));
    Some(Claim {
        asset,
        entry: Some(entry_path),
    })
}

/// Resolve the background scene image from `embeded://` asset URIs: the V3
/// `background` type or Risu's `bg*`-named image assets. The scaffold writes
/// it to `images/locations/` (the host's scene-image convention).
fn resolve_embeded_background<R: Read + Seek>(
    parsed: &mut ParsedCard,
    archive: &mut zip::ZipArchive<R>,
) -> Option<Claim> {
    if parsed.canonical.background.is_some() {
        return None;
    }
    let asset = parsed
        .card_data
        .assets
        .iter()
        .enumerate()
        .find(|(_, asset)| {
            asset.uri.starts_with("embeded://")
                && (asset.asset_kind().contains("background")
                    || asset.name.to_ascii_lowercase().starts_with("bg"))
                && is_image_path(asset.uri.strip_prefix("embeded://").unwrap_or(&asset.uri))
        })
        .map(|(index, _)| index)?;
    let path = parsed.card_data.assets[asset]
        .uri
        .strip_prefix("embeded://")?
        .to_string();

    // The "external URI" note parse_card_json left behind no longer applies.
    parsed
        .notes
        .retain(|(subject, _)| subject != "assets.background");

    let Some((bytes, entry_path)) = read_entry(archive, &path) else {
        parsed.notes.push((
            "assets.background".to_string(),
            format!("embeded:// 경로를 CHARX에서 찾지 못했습니다 ({path}) — 배경 생략"),
        ));
        return Some(Claim { asset, entry: None });
    };
    parsed.canonical.background = Some(AvatarImage {
        bytes,
        extension: image_extension(&entry_path),
    });
    parsed.notes.push((
        "assets.background".to_string(),
        "CHARX embeded:// 자산에서 배경 이미지를 복원했습니다".to_string(),
    ));
    Some(Claim {
        asset,
        entry: Some(entry_path),
    })
}

/// Recover the RisuAI global lorebook from the container's `module.risum`.
/// RisuAI's exporter moves the character's global lore, regex display
/// scripts and trigger scripts out of `card.json` into this binary entry —
/// dropping it would silently lose world info. The lorebook is normalized
/// and merged by the scaffold; regex/trigger scripts are counted and left to
/// the preserved original (the pack has no runtime script stage).
fn resolve_module_risum<R: Read + Seek>(
    parsed: &mut ParsedCard,
    archive: &mut zip::ZipArchive<R>,
) -> Option<String> {
    let (bytes, entry_path) = read_entry(archive, "module.risum")?;
    let module = match decode_risum(&bytes) {
        Ok(module) => module,
        Err(error) => {
            parsed.notes.push((
                "risum".to_string(),
                format!("module.risum을 해석하지 못했습니다 — {error} (원본 보존)"),
            ));
            return Some(entry_path);
        }
    };
    parsed.bundled_module = Some(bytes);
    let regex_count = module.regex.len();
    let trigger_count = module.trigger_count.len();
    let (book, lore_notes) = normalize_risum_lore(&module);
    for (subject, reason) in lore_notes {
        parsed.notes.push((subject, reason));
    }
    if book.entries.is_empty() {
        parsed.notes.push((
            "risum".to_string(),
            format!(
                "module.risum에 가져올 로어가 없습니다 (정규식 {regex_count}개·트리거 {trigger_count}개는 미실행, 원본 보존)"
            ),
        ));
        return Some(entry_path);
    }
    let lore_count = book.entries.len();
    parsed.risum_book = Some(book);
    parsed.notes.push((
        "risum".to_string(),
        format!("module.risum에서 글로벌 로어 {lore_count}개를 복구했습니다"),
    ));
    if regex_count + trigger_count > 0 {
        parsed.notes.push((
            "risum".to_string(),
            format!(
                "정규식 스크립트 {regex_count}개·트리거 스크립트 {trigger_count}개는 실행하지 않습니다 (원본 .charx에 보존)"
            ),
        ));
    }
    Some(entry_path)
}

/// Unpack every asset the avatar/background passes did not claim, in card
/// order. Only `embeded://` paths inside the container and inline `data:`
/// URIs are read; everything else is tallied, never fetched. Each payload
/// is bounded before it is decompressed and must verify as media afterwards.
fn extract_additional_media<R: Read + Seek>(
    parsed: &mut ParsedCard,
    archive: &mut zip::ZipArchive<R>,
    taken: &[usize],
    limits: MediaLimits,
) -> MediaPass {
    let mut pass = MediaPass::default();
    let candidates: Vec<usize> = parsed
        .card_data
        .assets
        .iter()
        .enumerate()
        .filter(|(position, _)| !taken.contains(position))
        .map(|(position, _)| position)
        .collect();
    if candidates.is_empty() {
        return pass;
    }
    let index = EntryIndex::build(archive);
    let mut budget = DecompressionBudget {
        used: 0,
        cap: limits.max_total_bytes,
    };
    let mut skipped: Skipped = BTreeMap::new();
    for position in candidates {
        let asset = &parsed.card_data.assets[position];
        let loaded = if pass.media.len() >= limits.max_count {
            Err(SkipReason::CountCap)
        } else if let Some(path) = media::embeded_path(&asset.uri) {
            load_embedded(archive, &index, path, &limits, &mut budget)
        } else if asset.uri.starts_with("embeded://") {
            Err(SkipReason::InvalidPath)
        } else if let Some(rest) = asset.uri.strip_prefix("data:") {
            load_data_uri(rest, &limits, &mut budget).map(|bytes| (bytes, None))
        } else {
            Err(SkipReason::ExternalUri)
        };
        let (bytes, stored) = match loaded {
            Ok(loaded) => loaded,
            Err(reason) => {
                tally(&mut skipped, reason, &asset.uri);
                continue;
            }
        };
        let Some(info) = media::sniff_mime(&bytes) else {
            tally(&mut skipped, SkipReason::Unverified, &asset.uri);
            continue;
        };
        let fallback = stored.map(media::file_stem).unwrap_or("asset");
        pass.media.push(ExtractedMedia {
            name: media::safe_asset_name(&asset.name, fallback),
            kind: asset.asset_kind().to_string(),
            source: asset.uri.clone(),
            mime: info.mime.to_string(),
            description: media::describe(info, bytes.len() as u64),
            tags: vec![info.class.to_string(), info.format.to_string()],
            bytes,
        });
        if let Some(stored) = stored {
            pass.consumed.push(stored.to_string());
        }
    }
    pass.notes = media_notes(&pass.media, &skipped);
    pass
}

/// Read one container entry for the media pass: the path must resolve to a
/// single regular, unencrypted entry whose declared and actual sizes fit
/// the caps. Rejected reads still charge the decompression budget.
fn load_embedded<'a, R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    index: &'a EntryIndex,
    path: &str,
    limits: &MediaLimits,
    budget: &mut DecompressionBudget,
) -> Result<(Vec<u8>, Option<&'a str>), SkipReason> {
    let meta = match index.lookup(path) {
        Lookup::Found(meta) => meta,
        Lookup::NotFound => return Err(SkipReason::NotFound),
        Lookup::Ambiguous => return Err(SkipReason::Ambiguous),
    };
    if meta.encrypted {
        return Err(SkipReason::Encrypted);
    }
    if meta.is_symlink {
        return Err(SkipReason::Symlink);
    }
    if meta.is_dir || !meta.is_regular {
        return Err(SkipReason::NotRegular);
    }
    if meta.size > limits.max_item_bytes {
        return Err(SkipReason::TooLarge);
    }
    let remaining = budget.remaining();
    if meta.size > remaining {
        return Err(SkipReason::Budget);
    }
    let mut entry = archive
        .by_index(meta.position)
        .map_err(|_| SkipReason::Unreadable)?;
    match read_bounded(&mut entry, limits.max_item_bytes.min(remaining), meta.size) {
        BoundedRead::Done(bytes) => {
            budget.charge(bytes.len() as u64);
            Ok((bytes, meta.path.as_deref()))
        }
        BoundedRead::TooLarge(produced) => {
            budget.charge(produced);
            Err(SkipReason::TooLarge)
        }
        BoundedRead::Failed(produced) => {
            budget.charge(produced);
            Err(SkipReason::Unreadable)
        }
    }
}

/// Decode an inline `data:` URI (base64 only). The decoded size is bounded
/// before and after decoding and charged to the same budget.
fn load_data_uri(
    rest: &str,
    limits: &MediaLimits,
    budget: &mut DecompressionBudget,
) -> Result<Vec<u8>, SkipReason> {
    let (header, payload) = rest.split_once(',').ok_or(SkipReason::InvalidDataUri)?;
    if !header
        .split(';')
        .any(|part| part.eq_ignore_ascii_case("base64"))
    {
        return Err(SkipReason::InvalidDataUri);
    }
    // Decoded size is at least `len / 4 * 3 - 2` bytes: past a cap, do not
    // decode at all.
    let lower_bound = (payload.len() as u64 / 4) * 3;
    if lower_bound.saturating_sub(2) > limits.max_item_bytes {
        return Err(SkipReason::TooLarge);
    }
    let remaining = budget.remaining();
    if lower_bound.saturating_sub(2) > remaining {
        return Err(SkipReason::Budget);
    }
    let decoded = decode_base64(payload).map_err(|_| SkipReason::InvalidDataUri)?;
    budget.charge(decoded.len() as u64);
    if decoded.len() as u64 > limits.max_item_bytes {
        return Err(SkipReason::TooLarge);
    }
    if decoded.len() as u64 > remaining {
        return Err(SkipReason::Budget);
    }
    Ok(decoded)
}

/// Base64 payload of a media data URI: standard or URL-safe alphabet,
/// padding optional (exporters routinely omit it), whitespace ignored.
fn decode_base64(payload: &str) -> Result<Vec<u8>, base64::DecodeError> {
    use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
    const CONFIG: GeneralPurposeConfig =
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent);
    const STANDARD: GeneralPurpose = GeneralPurpose::new(&base64::alphabet::STANDARD, CONFIG);
    const URL_SAFE: GeneralPurpose = GeneralPurpose::new(&base64::alphabet::URL_SAFE, CONFIG);
    let cleaned: String = payload.chars().filter(|ch| !ch.is_whitespace()).collect();
    STANDARD
        .decode(cleaned.as_bytes())
        .or_else(|_| URL_SAFE.decode(cleaned.as_bytes()))
}

/// Report notes: what was unpacked, and every skip with its reason and a
/// sample, so the report never drops a referenced asset silently.
fn media_notes(media: &[ExtractedMedia], skipped: &Skipped) -> Vec<(String, String)> {
    let mut notes = Vec::new();
    if !media.is_empty() {
        let mut classes: BTreeMap<&str, usize> = BTreeMap::new();
        for item in media {
            if let Some(class) = media::class_of(&item.mime) {
                *classes.entry(class).or_default() += 1;
            }
        }
        let breakdown = ["image", "audio", "video"]
            .iter()
            .filter_map(|class| {
                classes
                    .get(class)
                    .map(|count| format!("{} {count}", media::class_label(class)))
            })
            .collect::<Vec<_>>()
            .join("·");
        let sample = media
            .iter()
            .take(3)
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        notes.push((
            "assets".to_string(),
            format!(
                "아바타·배경 외 CHARX 자산 {}개를 미디어로 추출했습니다 ({breakdown}; 예: {sample})",
                media.len()
            ),
        ));
    }
    let skipped_total: usize = skipped.values().map(|tally| tally.count).sum();
    if skipped_total > 0 {
        let reasons = skipped
            .iter()
            .map(|(reason, tally)| {
                format!("{} {} (예: {})", reason.label(), tally.count, tally.sample)
            })
            .collect::<Vec<_>>()
            .join(" · ");
        notes.push((
            "assets".to_string(),
            format!(
                "아바타·배경 외 CHARX 자산 {skipped_total}개는 미지원 (원본 card.json에 보존) — {reasons}"
            ),
        ));
    }
    notes
}

/// Outcome of the additional-media pass.
#[derive(Default)]
struct MediaPass {
    media: Vec<ExtractedMedia>,
    /// Container entries the pass consumed, for the container note.
    consumed: Vec<String>,
    notes: Vec<(String, String)>,
}

/// Why a referenced asset was not unpacked. The declaration order is the
/// report order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SkipReason {
    NotFound,
    Ambiguous,
    InvalidPath,
    Symlink,
    NotRegular,
    Encrypted,
    ExternalUri,
    InvalidDataUri,
    TooLarge,
    Budget,
    CountCap,
    Unreadable,
    Unverified,
}

impl SkipReason {
    fn label(self) -> &'static str {
        match self {
            Self::NotFound => "embeded:// 경로를 찾지 못함",
            Self::Ambiguous => "대소문자만 다른 항목이 여러 개",
            Self::InvalidPath => "경로 순회·절대 경로 거부",
            Self::Symlink => "심볼릭 링크",
            Self::NotRegular => "디렉터리·특수 파일",
            Self::Encrypted => "암호화된 항목",
            Self::ExternalUri => "외부 URI (내려받지 않음)",
            Self::InvalidDataUri => "data URI 해석 실패",
            Self::TooLarge => "항목 크기 상한 초과",
            Self::Budget => "총 해제 상한 초과",
            Self::CountCap => "개수 상한 초과",
            Self::Unreadable => "읽기 실패 (손상·미지원 압축)",
            Self::Unverified => "서명을 확인할 수 없는 데이터",
        }
    }
}

/// One skip reason: how many assets hit it and the first one that did.
struct Tally {
    count: usize,
    sample: String,
}

type Skipped = BTreeMap<SkipReason, Tally>;

fn tally(skipped: &mut Skipped, reason: SkipReason, sample: &str) {
    let entry = skipped.entry(reason).or_insert_with(|| Tally {
        count: 0,
        sample: shorten(sample, 80),
    });
    entry.count += 1;
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// Decompressed-byte budget for the media pass. Every byte a read produces
/// is charged, kept or not.
struct DecompressionBudget {
    used: u64,
    cap: u64,
}

impl DecompressionBudget {
    fn remaining(&self) -> u64 {
        self.cap.saturating_sub(self.used)
    }

    fn charge(&mut self, produced: u64) {
        self.used = self.used.saturating_add(produced);
    }
}

#[derive(Debug)]
enum BoundedRead {
    Done(Vec<u8>),
    TooLarge(u64),
    Failed(u64),
}

/// Read at most `limit` bytes from `reader`, reporting how many bytes were
/// actually produced so rejected reads can still be charged. `declared` is
/// only an allocation hint — a lying header cannot grow the buffer past the
/// limit.
fn read_bounded(reader: impl Read, limit: u64, declared: u64) -> BoundedRead {
    let mut bytes = Vec::with_capacity(declared.min(limit).min(1 << 20) as usize);
    let result = reader.take(limit.saturating_add(1)).read_to_end(&mut bytes);
    let produced = bytes.len() as u64;
    match result {
        Ok(_) if produced <= limit => BoundedRead::Done(bytes),
        Ok(_) => BoundedRead::TooLarge(produced),
        Err(_) => BoundedRead::Failed(produced),
    }
}

/// Central-directory snapshot for the media pass: which names resolve to
/// which entry, plus the metadata needed to refuse an entry before any byte
/// is decompressed.
struct EntryIndex {
    entries: Vec<EntryMeta>,
    by_name: HashMap<String, Vec<usize>>,
}

struct EntryMeta {
    position: usize,
    /// Matchable path; `None` when the stored name is unsafe or undecodable.
    path: Option<String>,
    is_dir: bool,
    is_symlink: bool,
    is_regular: bool,
    size: u64,
    encrypted: bool,
}

impl EntryMeta {
    fn unusable(position: usize) -> Self {
        Self {
            position,
            path: None,
            is_dir: false,
            is_symlink: false,
            is_regular: false,
            size: 0,
            encrypted: false,
        }
    }
}

enum Lookup<'a> {
    Found(&'a EntryMeta),
    NotFound,
    Ambiguous,
}

impl EntryIndex {
    fn build<R: Read + Seek>(archive: &zip::ZipArchive<R>) -> Self {
        let mut entries = Vec::with_capacity(archive.len());
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for position in 0..archive.len() {
            let meta = archive
                .by_index_data(position)
                .ok()
                .and_then(|entry| {
                    // The card references UTF-8: match on the raw bytes
                    // first, so a writer that skipped the unicode flag still
                    // resolves, then on the crate's legacy-codec decoding.
                    let raw = String::from_utf8(entry.name_raw().to_vec())
                        .ok()
                        .or_else(|| entry.name().ok().map(|name| name.into_owned()))?;
                    let file_type = entry.unix_mode().map(|mode| mode & 0o170000).unwrap_or(0);
                    Some(EntryMeta {
                        position,
                        path: media::safe_relative_path(&raw).map(str::to_string),
                        is_dir: entry.is_dir(),
                        is_symlink: entry.is_symlink(),
                        is_regular: matches!(file_type, 0 | 0o100000),
                        size: entry.size(),
                        encrypted: entry.encrypted(),
                    })
                })
                .unwrap_or_else(|| EntryMeta::unusable(position));
            if let Some(path) = &meta.path {
                by_name
                    .entry(path.to_ascii_lowercase())
                    .or_default()
                    .push(position);
            }
            entries.push(meta);
        }
        Self { entries, by_name }
    }

    /// Exact match first; a case-insensitive match only when it is unique.
    fn lookup(&self, path: &str) -> Lookup<'_> {
        let Some(candidates) = self.by_name.get(&path.to_ascii_lowercase()) else {
            return Lookup::NotFound;
        };
        let mut folded: Vec<&EntryMeta> = Vec::new();
        for &position in candidates {
            let meta = &self.entries[position];
            if meta.path.as_deref() == Some(path) {
                return Lookup::Found(meta);
            }
            folded.push(meta);
        }
        match folded.as_slice() {
            [only] => Lookup::Found(only),
            [] => Lookup::NotFound,
            _ => Lookup::Ambiguous,
        }
    }
}

/// Report container files the pack cannot carry (Risu modules, RisuAI
/// x_meta, extra assets): the policy is recorded reduction, never silent
/// loss. The untouched `.charx` itself is the preservation medium.
fn note_container_files<R: Read + Seek>(
    parsed: &mut ParsedCard,
    archive: &mut zip::ZipArchive<R>,
    consumed: &[String],
) {
    let consumed_norm: Vec<String> = consumed
        .iter()
        .map(|path| {
            path.trim_start_matches("./")
                .trim_start_matches('/')
                .to_ascii_lowercase()
        })
        .collect();
    let mut others: Vec<String> = Vec::new();
    for index in 0..archive.len() {
        let Ok(file) = archive.by_index(index) else {
            continue;
        };
        let Ok(name) = file.name() else {
            continue;
        };
        let name = name.trim_end_matches('/');
        let normalized = name
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        if name != "card.json" && !consumed_norm.contains(&normalized) {
            others.push(name.to_string());
        }
    }
    if others.is_empty() {
        return;
    }
    let count = others.len();
    let sample = match others.iter().find(|name| name.ends_with(".risum")) {
        Some(module) => format!(" (예: {module})"),
        None => {
            others.sort();
            format!(" (예: {})", others[0])
        }
    };
    parsed.notes.push((
        "container".to_string(),
        format!("CHARX 컨테이너의 기타 파일 {count}개{sample}는 미지원 — 원본 .charx에 보존"),
    ));
}

/// Tolerant entry lookup + read (`./` prefixes, path case; exact names match
/// the same scan). Returns the bytes and the stored path, which the
/// extension inference needs. Unreadable entries (damaged, encrypted, or an
/// unsupported codec) are skipped, not fatal — a later entry may still hold
/// the asset.
fn read_entry<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    path: &str,
) -> Option<(Vec<u8>, String)> {
    let index = EntryIndex::build(archive);
    let Lookup::Found(meta) = index.lookup(media::safe_relative_path(path)?) else {
        return None;
    };
    if meta.is_dir
        || meta.is_symlink
        || !meta.is_regular
        || meta.encrypted
        || meta.size > MAX_ENTRY_BYTES
    {
        return None;
    }
    let entry = archive.by_index(meta.position).ok()?;
    let mut bytes = Vec::new();
    entry
        .take(MAX_ENTRY_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 != meta.size {
        return None;
    }
    Some((bytes, meta.path.clone()?))
}

/// Recognizable image path by extension — a Risu `bg*` filter must not
/// swallow non-images (e.g. a font named `bg_font.woff2`).
fn is_image_path(path: &str) -> bool {
    matches!(
        Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "avif" | "gif")
    )
}

/// Pack-storable image extension from a stored path; unknown extensions fall
/// back to `png` (the scaffold writes `images/characters/<id>.<ext>`).
fn image_extension(path: &str) -> &'static str {
    let extension = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "jpg" | "jpeg" => "jpg",
        "webp" => "webp",
        "avif" => "avif",
        "gif" => "gif",
        _ => "png",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;

    /// Build an in-memory zip from `(name, bytes)` entries.
    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for (name, bytes) in entries {
            writer.start_file(*name, options).expect("start file");
            std::io::Write::write_all(&mut writer, bytes).expect("write entry");
        }
        writer.finish().expect("finish zip").into_inner()
    }

    const CARD_JSON: &str = r#"{
        "spec": "chara_card_v3",
        "data": {
            "name": "세라핀",
            "description": "숲의 약사",
            "first_mes": "어서 오세요.",
            "assets": [
                {"type": "icon", "uri": "embeded://assets/icon/images/avatar.png", "name": "avatar", "ext": "png"},
                {"type": "background", "uri": "embeded://assets/background/images/bg.png", "name": "bg", "ext": "png"},
                {"type": "x-risu-asset", "uri": "embeded://assets/other/fonts/font_hand.woff2", "name": "font_hand", "ext": "woff2"}
            ]
        }
    }"#;

    #[test]
    fn parses_card_json_and_restores_embeded_avatar() {
        let bytes = build_zip(&[
            ("card.json", CARD_JSON.as_bytes()),
            ("assets/icon/images/avatar.png", b"fakepng"),
            ("assets/background/images/bg.png", b"fakebg"),
            ("assets/other/fonts/font_hand.woff2", b"fakefont"),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        assert_eq!(parsed.canonical.name, "세라핀");
        assert_eq!(parsed.canonical.first_mes, "어서 오세요.");
        let avatar = parsed.canonical.avatar.expect("avatar");
        assert_eq!(avatar.bytes, b"fakepng");
        assert_eq!(avatar.extension, "png");
        let background = parsed.canonical.background.expect("background");
        assert_eq!(background.bytes, b"fakebg");
        assert_eq!(background.extension, "png");
        assert!(
            parsed
                .notes
                .iter()
                .any(|(subject, reason)| subject == "assets.avatar" && reason.contains("복원")),
            "restored note missing: {:?}",
            parsed.notes
        );
        assert!(
            parsed
                .notes
                .iter()
                .any(|(subject, reason)| subject == "assets.background" && reason.contains("복원")),
            "background note missing: {:?}",
            parsed.notes
        );
        // Only the font remains unsupported: avatar + background consumed.
        assert!(
            parsed
                .notes
                .iter()
                .any(|(subject, reason)| subject == "assets"
                    && reason.contains("1개는 미지원")
                    && reason.contains("아바타·배경 외")),
            "other-assets note missing: {:?}",
            parsed.notes
        );
        assert!(parsed.media.is_empty(), "a font is not media");
    }

    #[test]
    fn risu_bg_named_asset_resolves_as_background() {
        // Risu containers mark backgrounds as type "x-risu-asset" with a
        // `bg*` name; the font must NOT be mistaken for one.
        let card = r#"{"spec":"chara_card_v3","data":{"name":"아","assets":[
            {"type":"x-risu-asset","uri":"embeded://assets/other/image/bg_ruins.webp","name":"bg_ruins","ext":"webp"},
            {"type":"x-risu-asset","uri":"embeded://assets/other/fonts/bg_font.woff2","name":"bg_font","ext":"woff2"}
        ]}}"#;
        let bytes = build_zip(&[
            ("card.json", card.as_bytes()),
            ("assets/other/image/bg_ruins.webp", b"fakewebp"),
            ("assets/other/fonts/bg_font.woff2", b"fakefont"),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        let background = parsed.canonical.background.expect("background");
        assert_eq!(background.bytes, b"fakewebp");
        assert_eq!(background.extension, "webp");
        assert!(parsed.canonical.avatar.is_none());
        assert!(parsed.media.is_empty(), "the background is not media");
    }

    #[test]
    fn missing_embeded_path_is_reported_not_fatal() {
        let bytes = build_zip(&[("card.json", CARD_JSON.as_bytes())]);
        let parsed = parse_charx(&bytes).expect("charx");
        assert!(parsed.canonical.avatar.is_none());
        assert!(
            parsed
                .notes
                .iter()
                .any(|(_, reason)| reason.contains("찾지 못했습니다")),
            "missing-path note missing: {:?}",
            parsed.notes
        );
    }

    #[test]
    fn data_uri_avatar_wins_over_embeded() {
        let encoded = base64::engine::general_purpose::STANDARD.encode(b"datapng");
        let card = format!(
            r#"{{"spec":"chara_card_v3","data":{{"name":"아","assets":[
                {{"type":"icon","uri":"data:image/png;base64,{encoded}"}},
                {{"type":"icon","uri":"embeded://assets/icon/images/avatar.png"}}
            ]}}}}"#
        );
        let bytes = build_zip(&[
            ("card.json", card.as_bytes()),
            ("assets/icon/images/avatar.png", b"fakepng"),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        let avatar = parsed.canonical.avatar.expect("avatar");
        assert_eq!(avatar.bytes, b"datapng");
    }

    #[test]
    fn main_named_embeded_asset_is_preferred() {
        let card = r#"{"spec":"chara_card_v3","data":{"name":"아","assets":[
            {"type":"icon","uri":"embeded://assets/icon/images/alt.png"},
            {"type":"icon","uri":"embeded://assets/icon/images/main.png","name":"main"}
        ]}}"#;
        let bytes = build_zip(&[
            ("card.json", card.as_bytes()),
            ("assets/icon/images/alt.png", b"altbytes"),
            ("assets/icon/images/main.png", b"mainbytes"),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        let avatar = parsed.canonical.avatar.expect("avatar");
        assert_eq!(avatar.bytes, b"mainbytes");
    }

    #[test]
    fn container_files_beyond_card_json_are_reported() {
        let bytes = build_zip(&[
            ("card.json", CARD_JSON.as_bytes()),
            ("assets/icon/images/avatar.png", b"fakepng"),
            ("module.risum", b"risu-module"),
            ("assets/other/extra.txt", b"extra"),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        // module.risum is consumed (decode fails on junk, but it is no longer
        // "unsupported container junk") — only extra.txt remains.
        assert!(
            parsed
                .notes
                .iter()
                .any(|(subject, reason)| subject == "container"
                    && reason.contains("1개")
                    && reason.contains("extra.txt")),
            "container note missing: {:?}",
            parsed.notes
        );
    }

    /// Build a real module.risum binary (rpack-encoded JSON) for e2e tests.
    fn build_risum(json: &str) -> Vec<u8> {
        let mut encode = [0_u8; 256];
        for (original, substituted) in crate::risum::RPACK_DECODE.iter().enumerate() {
            encode[*substituted as usize] = original as u8;
        }
        let payload: Vec<u8> = json
            .as_bytes()
            .iter()
            .map(|b| encode[*b as usize])
            .collect();
        let mut bytes = vec![0x6F, 0x00];
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&payload);
        bytes.push(0x00);
        bytes
    }

    #[test]
    fn module_risum_recovers_global_lore() {
        let module = build_risum(
            r#"{"type":"risuModule","module":{"name":"세계관 모듈","lorebook":[
                {"key":"마법, 주문","insertorder":30,"comment":"마법 체계",
                 "content":"주문은 대가를 요구한다.","mode":"normal"}
            ],"regex":[{"comment":"정리"}],"trigger":[]}}"#,
        );
        let bytes = build_zip(&[
            ("card.json", CARD_JSON.as_bytes()),
            ("module.risum", &module),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        let book = parsed.risum_book.as_ref().expect("risum book");
        assert_eq!(book.entries.len(), 1);
        assert_eq!(
            book.entries[0].keys,
            vec!["마법".to_string(), "주문".to_string()]
        );
        assert_eq!(book.entries[0].content, "주문은 대가를 요구한다.");
        assert!(
            parsed
                .notes
                .iter()
                .any(|(subject, reason)| subject == "risum" && reason.contains("복구")),
            "recovery note missing: {:?}",
            parsed.notes
        );
        assert!(
            parsed
                .notes
                .iter()
                .any(|(subject, reason)| subject == "risum" && reason.contains("실행하지 않습니다")),
            "regex note missing: {:?}",
            parsed.notes
        );
        // The consumed module is not double-reported as container junk.
        assert!(
            !parsed
                .notes
                .iter()
                .any(|(subject, _)| subject == "container")
        );
    }

    #[test]
    fn undecodable_module_risum_is_reported_not_fatal() {
        let bytes = build_zip(&[
            ("card.json", CARD_JSON.as_bytes()),
            ("module.risum", b"junk-not-a-module"),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        assert!(parsed.risum_book.is_none());
        assert!(
            parsed
                .notes
                .iter()
                .any(|(subject, reason)| subject == "risum"
                    && reason.contains("해석하지 못했습니다")),
            "decode-failure note missing: {:?}",
            parsed.notes
        );
    }

    #[test]
    fn zip_without_card_json_is_rejected() {
        let bytes = build_zip(&[("assets/icon/images/avatar.png", b"x")]);
        let error = parse_charx(&bytes).unwrap_err();
        assert!(error.contains("card.json"), "{error}");
    }

    #[test]
    fn non_zip_bytes_get_a_clear_error() {
        let error = parse_charx(b"definitely not a zip").unwrap_err();
        assert!(error.contains("zip"), "{error}");
    }

    // --- additional media ------------------------------------------------------

    enum Entry {
        File(Cow<'static, str>, Vec<u8>),
        Symlink(&'static str, &'static str),
        Dir(&'static str),
    }

    impl Entry {
        fn file(name: impl Into<Cow<'static, str>>, bytes: impl Into<Vec<u8>>) -> Self {
            Self::File(name.into(), bytes.into())
        }
    }

    /// In-memory zip with control over entry kinds (stored, no compression,
    /// so sizes in the tests are exact).
    fn build_archive(entries: &[Entry]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for entry in entries {
            match entry {
                Entry::File(name, bytes) => {
                    writer
                        .start_file(name.as_ref(), options)
                        .expect("start file");
                    std::io::Write::write_all(&mut writer, bytes).expect("write entry");
                }
                Entry::Symlink(name, target) => {
                    writer
                        .add_symlink(*name, *target, options)
                        .expect("symlink");
                }
                Entry::Dir(name) => writer.add_directory(*name, options).expect("dir"),
            }
        }
        writer.finish().expect("finish zip").into_inner()
    }

    /// PNG signature + IHDR chunk type, padded to `len` bytes.
    fn png_bytes(len: usize) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0DIHDR".to_vec();
        bytes.resize(len.max(16), 0);
        bytes
    }

    const WEBP: &[u8] = b"RIFF\x24\x00\x00\x00WEBPVP8 ";
    const MP3: &[u8] = b"ID3\x03\x00\x00\x00\x00\x00\x00";
    const MP4: &[u8] = b"\0\0\0\x18ftypisom\0\0\x02\x00isomiso2mp41";
    const WOFF2: &[u8] = b"wOF2\x00\x01\x00\x00\x00";

    fn card_json(assets: impl Into<serde_json::Value>) -> Vec<u8> {
        serde_json::json!({
            "spec": "chara_card_v3",
            "data": {"name": "세라핀", "first_mes": "어서 오세요.", "assets": assets.into()}
        })
        .to_string()
        .into_bytes()
    }

    fn asset(kind: &str, uri: impl Into<String>, name: impl Into<String>) -> serde_json::Value {
        serde_json::json!({"type": kind, "uri": uri.into(), "name": name.into(), "ext": "bin"})
    }

    fn note_containing(parsed: &ParsedCard, needle: &str) -> String {
        parsed
            .notes
            .iter()
            .find(|(_, reason)| reason.contains(needle))
            .map(|(_, reason)| reason.clone())
            .unwrap_or_else(|| panic!("note containing {needle:?} missing: {:?}", parsed.notes))
    }

    fn limits(max_count: usize, max_item_bytes: u64, max_total_bytes: u64) -> MediaLimits {
        MediaLimits {
            max_count,
            max_item_bytes,
            max_total_bytes,
        }
    }

    #[test]
    fn additional_embedded_media_is_extracted_with_sniffed_types() {
        let card = card_json(serde_json::json!([
            asset("icon", "embeded://assets/icon/images/avatar.png", "main"),
            asset(
                "background",
                "embeded://assets/background/images/bg.png",
                "bg"
            ),
            asset(
                "x-risu-asset",
                "embeded://assets/other/image/extra.webp",
                "extra_image"
            ),
            asset("emotion", "embeded://assets/emotions/joy.png", "joy"),
            asset("x-risu-asset", "embeded://assets/sound/voice.mp3", "voice"),
            asset(
                "x-risu-asset",
                "embeded://assets/video/intro.mp4",
                "intro.mp4"
            ),
        ]));
        let bytes = build_archive(&[
            Entry::file("card.json", card),
            Entry::file("assets/icon/images/avatar.png", png_bytes(32)),
            Entry::file("assets/background/images/bg.png", png_bytes(32)),
            Entry::file("assets/other/image/extra.webp", WEBP.to_vec()),
            Entry::file("assets/emotions/joy.png", png_bytes(64)),
            Entry::file("assets/sound/voice.mp3", MP3.to_vec()),
            Entry::file("assets/video/intro.mp4", MP4.to_vec()),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        // Avatar and background keep their slots and are not repeated.
        assert_eq!(
            parsed
                .canonical
                .avatar
                .as_ref()
                .map(|avatar| avatar.bytes.len()),
            Some(32)
        );
        assert_eq!(
            parsed
                .canonical
                .background
                .as_ref()
                .map(|background| background.bytes.len()),
            Some(32)
        );
        let media = &parsed.media;
        assert_eq!(media.len(), 4);
        let mimes: Vec<&str> = media.iter().map(|item| item.mime.as_str()).collect();
        assert_eq!(
            mimes,
            ["image/webp", "image/png", "audio/mpeg", "video/mp4"]
        );
        assert_eq!(media[0].name, "extra_image");
        assert_eq!(media[0].kind, "x-risu-asset");
        assert_eq!(media[0].source, "embeded://assets/other/image/extra.webp");
        assert_eq!(media[0].description, "WEBP 이미지, 16바이트");
        assert_eq!(media[0].tags, ["image", "webp"]);
        assert_eq!(media[0].bytes, WEBP);
        assert_eq!(media[0].file_extension(), "webp");
        assert_eq!(media[1].name, "joy");
        assert_eq!(media[1].kind, "emotion");
        assert_eq!(media[2].file_extension(), "mp3");
        assert_eq!(media[3].file_extension(), "mp4");
        assert_eq!(media[3].name, "intro.mp4");
        // Consumed entries leave the container note; the extraction is counted.
        assert!(
            !parsed
                .notes
                .iter()
                .any(|(subject, _)| subject == "container"),
            "no junk expected: {:?}",
            parsed.notes
        );
        let note = note_containing(&parsed, "미디어로 추출했습니다");
        assert!(
            note.contains("4개") && note.contains("이미지 2·오디오 1·비디오 1"),
            "{note}"
        );
        assert!(
            !parsed
                .notes
                .iter()
                .any(|(subject, reason)| subject == "assets" && reason.contains("미지원")),
            "nothing skipped: {:?}",
            parsed.notes
        );
    }

    #[test]
    fn data_uri_avatar_wins_and_the_remaining_icons_become_media() {
        let encoded = base64::engine::general_purpose::STANDARD.encode(png_bytes(20));
        let inline_audio = base64::engine::general_purpose::STANDARD.encode(MP3);
        let inline_font = base64::engine::general_purpose::STANDARD.encode(WOFF2);
        let card = card_json(serde_json::json!([
            asset("icon", format!("data:image/png;base64,{encoded}"), "main"),
            asset("icon", "embeded://assets/icon/images/alt.png", "alt"),
            asset(
                "x-risu-asset",
                format!("data:audio/mpeg;base64,{inline_audio}"),
                "inline-voice"
            ),
            asset(
                "x-risu-asset",
                format!("data:font/woff2;base64,{inline_font}"),
                "inline-font"
            ),
            asset(
                "x-risu-asset",
                "data:text/plain;base64,aGVsbG8",
                "inline-text"
            ),
            asset("x-risu-asset", "data:image/png,not-base64", "not-base64"),
        ]));
        let bytes = build_archive(&[
            Entry::file("card.json", card),
            Entry::file("assets/icon/images/alt.png", png_bytes(24)),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        assert_eq!(
            parsed
                .canonical
                .avatar
                .as_ref()
                .map(|avatar| avatar.bytes.len()),
            Some(20),
            "the data-URI avatar still wins"
        );
        let media = &parsed.media;
        assert_eq!(media.len(), 2);
        assert_eq!(media[0].name, "alt");
        assert_eq!(media[0].kind, "icon");
        assert_eq!(media[0].source, "embeded://assets/icon/images/alt.png");
        assert_eq!(media[1].name, "inline-voice");
        assert_eq!(media[1].mime, "audio/mpeg");
        assert_eq!(media[1].file_extension(), "mp3");
        assert_eq!(media[1].bytes, MP3);
        assert!(media[1].source.starts_with("data:audio/mpeg;base64,"));
        let note = note_containing(&parsed, "개는 미지원");
        assert!(
            note.contains("3개는 미지원")
                && note.contains("서명을 확인할 수 없는 데이터 2")
                && note.contains("data URI 해석 실패 1 (예: data:image/png,not-base64)"),
            "{note}"
        );
    }

    #[test]
    fn declared_extensions_are_not_trusted() {
        let card = card_json(serde_json::json!([
            asset("x-risu-asset", "embeded://a/fake.png", "fake-png"),
            asset("x-risu-asset", "embeded://a/fake.mp3", "fake-mp3"),
            asset("x-risu-asset", "embeded://a/font.woff2", "font"),
        ]));
        let bytes = build_archive(&[
            Entry::file("card.json", card),
            Entry::file("a/fake.png", WEBP.to_vec()),
            Entry::file("a/fake.mp3", b"not audio at all".to_vec()),
            Entry::file("a/font.woff2", WOFF2.to_vec()),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        assert_eq!(parsed.media.len(), 1);
        assert_eq!(parsed.media[0].mime, "image/webp");
        assert_eq!(parsed.media[0].file_extension(), "webp");
        let note = note_containing(&parsed, "개는 미지원");
        assert!(
            note.contains("2개는 미지원")
                && note.contains("서명을 확인할 수 없는 데이터 2 (예: embeded://a/fake.mp3)"),
            "{note}"
        );
    }

    #[test]
    fn traversal_absolute_and_unsafe_paths_are_rejected() {
        let uris = [
            "embeded://../evil.png",
            "embeded:///etc/passwd",
            "embeded://a/../../evil.png",
            "embeded://C:\\evil.png",
            "embeded://a\\b.png",
            "embeded://",
            "embeded://assets/",
        ];
        let assets: Vec<serde_json::Value> = uris
            .iter()
            .map(|uri| asset("x-risu-asset", *uri, "x"))
            .collect();
        let bytes = build_archive(&[
            Entry::file("card.json", card_json(assets)),
            // A hostile writer may store the traversal entry; it must not be
            // reachable through a reference either.
            Entry::file("../evil.png", png_bytes(16)),
            Entry::file("evil.png", png_bytes(16)),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        assert!(parsed.media.is_empty(), "{:?}", parsed.media);
        let note = note_containing(&parsed, "개는 미지원");
        assert!(
            note.contains("7개는 미지원") && note.contains("경로 순회·절대 경로 거부 7"),
            "{note}"
        );
        let container = note_containing(&parsed, "컨테이너의 기타 파일");
        assert!(container.contains("2개"), "{container}");
    }

    #[test]
    fn non_ascii_entry_names_resolve_through_raw_utf8() {
        // Exporters do not always set the zip unicode flag; the card still
        // references the UTF-8 spelling, so names match on the raw bytes.
        let card = card_json(serde_json::json!([asset(
            "emotion",
            "embeded://assets/emotions/기쁨.png",
            "기쁨"
        )]));
        let bytes = build_archive(&[
            Entry::file("card.json", card),
            Entry::file("assets/emotions/기쁨.png", png_bytes(16)),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        assert_eq!(parsed.media.len(), 1);
        assert_eq!(parsed.media[0].name, "기쁨");
        assert!(
            !parsed
                .notes
                .iter()
                .any(|(subject, _)| subject == "container")
        );
    }

    #[test]
    fn symlink_entries_are_rejected() {
        let card = card_json(serde_json::json!([
            asset("x-risu-asset", "embeded://assets/link.png", "link"),
            asset("x-risu-asset", "embeded://assets/real.png", "real"),
        ]));
        let bytes = build_archive(&[
            Entry::file("card.json", card),
            Entry::Symlink("assets/link.png", "../../../../etc/passwd"),
            Entry::file("assets/real.png", png_bytes(16)),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        assert_eq!(parsed.media.len(), 1);
        assert_eq!(parsed.media[0].name, "real");
        let note = note_containing(&parsed, "개는 미지원");
        assert!(
            note.contains("1개는 미지원")
                && note.contains("심볼릭 링크 1 (예: embeded://assets/link.png)"),
            "{note}"
        );
        let container = note_containing(&parsed, "컨테이너의 기타 파일");
        assert!(
            container.contains("1개") && container.contains("link.png"),
            "{container}"
        );
    }

    #[test]
    fn directory_references_are_rejected() {
        let card = card_json(serde_json::json!([
            asset("x-risu-asset", "embeded://assets/dir", "dir-ref"),
            asset("x-risu-asset", "embeded://assets/dir/", "dir-slash"),
        ]));
        let bytes = build_archive(&[Entry::file("card.json", card), Entry::Dir("assets/dir/")]);
        let parsed = parse_charx(&bytes).expect("charx");
        assert!(parsed.media.is_empty());
        let note = note_containing(&parsed, "개는 미지원");
        assert!(
            note.contains("2개는 미지원")
                && note.contains("embeded:// 경로를 찾지 못함 1 (예: embeded://assets/dir)")
                && note.contains("경로 순회·절대 경로 거부 1 (예: embeded://assets/dir/)"),
            "{note}"
        );
    }

    #[test]
    fn non_regular_files_are_refused_before_reading() {
        let fifo = EntryMeta {
            position: 0,
            path: Some("assets/pipe.png".to_string()),
            is_dir: false,
            is_symlink: false,
            is_regular: false,
            size: 16,
            encrypted: false,
        };
        let mut index = EntryIndex {
            entries: vec![fifo],
            by_name: HashMap::new(),
        };
        index
            .by_name
            .entry("assets/pipe.png".to_string())
            .or_default()
            .push(0);
        let mut budget = DecompressionBudget {
            used: 0,
            cap: 1 << 20,
        };
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(build_archive(&[]))).unwrap();
        let limits = MediaLimits::default();
        let result = load_embedded(
            &mut archive,
            &index,
            "assets/pipe.png",
            &limits,
            &mut budget,
        );
        assert_eq!(result.err(), Some(SkipReason::NotRegular));
        assert_eq!(budget.used, 0, "nothing was decompressed");
    }

    #[test]
    fn external_urls_are_never_fetched() {
        let uris = [
            "https://example.com/a.png",
            "http://example.com/b.mp3",
            "file:///etc/passwd",
            "cc3:some-asset",
            "",
        ];
        let assets: Vec<serde_json::Value> = uris
            .iter()
            .map(|uri| asset("x-risu-asset", *uri, "x"))
            .collect();
        let bytes = build_archive(&[Entry::file("card.json", card_json(assets))]);
        let parsed = parse_charx(&bytes).expect("charx");
        assert!(parsed.media.is_empty());
        let note = note_containing(&parsed, "개는 미지원");
        assert!(
            note.contains("5개는 미지원")
                && note.contains("외부 URI (내려받지 않음) 5 (예: https://example.com/a.png)"),
            "{note}"
        );
    }

    #[test]
    fn missing_and_ambiguous_entries_are_reported() {
        let card = card_json(serde_json::json!([
            asset("x-risu-asset", "embeded://assets/missing.png", "missing"),
            asset("x-risu-asset", "embeded://assets/IMG.png", "folded"),
            asset("x-risu-asset", "embeded://assets/Pic.png", "ambiguous"),
        ]));
        let bytes = build_archive(&[
            Entry::file("card.json", card),
            Entry::file("assets/img.png", png_bytes(16)),
            Entry::file("assets/pic.png", png_bytes(16)),
            Entry::file("assets/PIC.png", png_bytes(16)),
        ]);
        let parsed = parse_charx(&bytes).expect("charx");
        assert_eq!(
            parsed.media.len(),
            1,
            "a unique case-insensitive match resolves"
        );
        assert_eq!(parsed.media[0].name, "folded");
        assert_eq!(parsed.media[0].source, "embeded://assets/IMG.png");
        let note = note_containing(&parsed, "개는 미지원");
        assert!(
            note.contains("2개는 미지원")
                && note
                    .contains("embeded:// 경로를 찾지 못함 1 (예: embeded://assets/missing.png)")
                && note.contains("대소문자만 다른 항목이 여러 개 1 (예: embeded://assets/Pic.png)"),
            "{note}"
        );
    }

    #[test]
    fn avatar_and_background_misses_are_not_reported_twice() {
        let bytes = build_zip(&[("card.json", CARD_JSON.as_bytes())]);
        let parsed = parse_charx(&bytes).expect("charx");
        assert_eq!(
            parsed
                .notes
                .iter()
                .filter(|(_, reason)| reason.contains("찾지 못했습니다"))
                .count(),
            2,
            "avatar + background notes only: {:?}",
            parsed.notes
        );
        let note = note_containing(&parsed, "개는 미지원");
        assert!(
            note.contains("1개는 미지원")
                && note.contains("embeded:// 경로를 찾지 못함 1 (예: embeded://assets/other/fonts/font_hand.woff2)"),
            "{note}"
        );
    }

    #[test]
    fn count_cap_reports_the_rest() {
        let assets: Vec<serde_json::Value> = (1..=5)
            .map(|n| {
                asset(
                    "emotion",
                    format!("embeded://assets/e{n}.png"),
                    format!("e{n}"),
                )
            })
            .collect();
        let mut entries = vec![Entry::file("card.json", card_json(assets))];
        for n in 1..=5 {
            entries.push(Entry::file(format!("assets/e{n}.png"), png_bytes(16)));
        }
        let bytes = build_archive(&entries);
        let parsed = parse_charx_with_limits(&bytes, limits(2, 1 << 20, 1 << 20)).expect("charx");
        assert_eq!(parsed.media.len(), 2);
        assert_eq!(parsed.media[0].name, "e1");
        assert_eq!(parsed.media[1].name, "e2");
        let note = note_containing(&parsed, "개는 미지원");
        assert!(
            note.contains("3개는 미지원") && note.contains("개수 상한 초과 3"),
            "{note}"
        );
    }

    #[test]
    fn item_cap_rejects_oversized_assets_without_reading() {
        let card = card_json(serde_json::json!([
            asset("x-risu-asset", "embeded://assets/big.png", "big"),
            asset("x-risu-asset", "embeded://assets/small.png", "small"),
        ]));
        let bytes = build_archive(&[
            Entry::file("card.json", card),
            Entry::file("assets/big.png", png_bytes(64)),
            Entry::file("assets/small.png", png_bytes(16)),
        ]);
        let parsed = parse_charx_with_limits(&bytes, limits(8, 32, 1 << 20)).expect("charx");
        assert_eq!(parsed.media.len(), 1);
        assert_eq!(parsed.media[0].name, "small");
        let note = note_containing(&parsed, "개는 미지원");
        assert!(
            note.contains("1개는 미지원")
                && note.contains("항목 크기 상한 초과 1 (예: embeded://assets/big.png)"),
            "{note}"
        );
    }

    #[test]
    fn total_budget_counts_every_decompressed_byte_including_duplicates() {
        let card = card_json(serde_json::json!([
            asset("emotion", "embeded://assets/e1.png", "e1"),
            asset("emotion", "embeded://assets/e1.png", "e1-again"),
            asset("x-risu-asset", "embeded://assets/junk.bin", "junk"),
            asset("emotion", "embeded://assets/e2.png", "e2"),
        ]));
        let bytes = build_archive(&[
            Entry::file("card.json", card),
            Entry::file("assets/e1.png", png_bytes(16)),
            Entry::file("assets/junk.bin", b"junk-junk-junk-j".to_vec()),
            Entry::file("assets/e2.png", png_bytes(16)),
        ]);
        // 16 (e1) + 16 (duplicate) + 16 (unverified, still charged) = 48 →
        // e2 no longer fits.
        let parsed = parse_charx_with_limits(&bytes, limits(8, 64, 48)).expect("charx");
        let names: Vec<&str> = parsed.media.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["e1", "e1-again"]);
        let note = note_containing(&parsed, "개는 미지원");
        assert!(
            note.contains("2개는 미지원")
                && note.contains("서명을 확인할 수 없는 데이터 1 (예: embeded://assets/junk.bin)")
                && note.contains("총 해제 상한 초과 1 (예: embeded://assets/e2.png)"),
            "{note}"
        );
    }

    #[test]
    fn data_uri_payloads_are_capped_too() {
        let big = base64::engine::general_purpose::STANDARD.encode(png_bytes(64));
        let card = card_json(serde_json::json!([asset(
            "x-risu-asset",
            format!("data:image/png;base64,{big}"),
            "big"
        ),]));
        let bytes = build_archive(&[Entry::file("card.json", card)]);
        let parsed = parse_charx_with_limits(&bytes, limits(8, 32, 1 << 20)).expect("charx");
        assert!(parsed.media.is_empty());
        let note = note_containing(&parsed, "개는 미지원");
        assert!(note.contains("항목 크기 상한 초과 1"), "{note}");
    }

    #[test]
    fn bounded_read_never_exceeds_its_limit() {
        match read_bounded(std::io::Cursor::new(vec![0_u8; 1000]), 100, 1000) {
            BoundedRead::TooLarge(101) => {}
            other => panic!("expected TooLarge(101), got {other:?}"),
        }
        match read_bounded(std::io::Cursor::new(vec![7_u8; 50]), 100, 50) {
            BoundedRead::Done(bytes) => assert_eq!(bytes, vec![7_u8; 50]),
            other => panic!("expected Done, got {other:?}"),
        }
        // A stream that fails midway reports what it produced so far.
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if buf.is_empty() {
                    return Ok(0);
                }
                buf[0] = 1;
                Err(std::io::Error::other("boom"))
            }
        }
        match read_bounded(Broken, 100, 10) {
            BoundedRead::Failed(produced) => assert!(produced <= 1, "{produced}"),
            other => panic!("expected Failed, got {other:?}"),
        }
    }
}
