//! Media verification for assets unpacked from card containers.
//!
//! Policy: a payload is admitted only when its leading bytes match a
//! signature this module can check. The card's declared `ext` and a data
//! URI's MIME type are attacker-controlled labels and never decide the type
//! — [`sniff_mime`] does, and its result is what [`ExtractedMedia::mime`]
//! carries.

use std::path::Path;

/// One media asset unpacked from a card container, ready for the caller to
/// store as a content-addressed blob. The importer never writes it anywhere
/// itself.
#[derive(Debug, Clone)]
pub struct ExtractedMedia {
    /// Display label: the card asset's `name` reduced to a safe basename
    /// (no separators, no `..`), falling back to the file stem of the
    /// referenced path. Carries no extension — use [`Self::file_extension`].
    pub name: String,
    /// Card asset type verbatim (`icon`, `x-risu-asset`, `emotion`, ...).
    pub kind: String,
    /// The URI the card referenced: `embeded://<path>` or a `data:` URI.
    pub source: String,
    /// MIME type verified against the payload signature by [`sniff_mime`].
    pub mime: String,
    /// Generated one-line summary: format, class and payload size.
    pub description: String,
    /// Derived labels — the media class (`image` / `audio` / `video`) and
    /// the format (`png`, `mpeg`, ...). The V3 asset schema carries no tags
    /// of its own.
    pub tags: Vec<String>,
    /// The verified payload.
    pub bytes: Vec<u8>,
}

/// A verified media format: how to label it and how to name a blob of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaInfo {
    pub mime: &'static str,
    /// `image`, `audio` or `video`.
    pub class: &'static str,
    /// Short format label (`png`, `mpeg`, `mp4`, ...).
    pub format: &'static str,
    /// File extension for a blob of this format.
    pub extension: &'static str,
}

impl ExtractedMedia {
    /// File extension for a blob holding this payload, from the sniffed
    /// type (`bin` for a MIME type this crate does not know).
    pub fn file_extension(&self) -> &'static str {
        SUPPORTED_MEDIA
            .iter()
            .find(|info| info.mime == self.mime)
            .map(|info| info.extension)
            .unwrap_or("bin")
    }
}

/// Media class (`image` / `audio` / `video`) of a MIME type this crate
/// verified; `None` for anything else.
pub(crate) fn class_of(mime: &str) -> Option<&'static str> {
    SUPPORTED_MEDIA
        .iter()
        .find(|info| info.mime == mime)
        .map(|info| info.class)
}

/// Caps on the media unpacked from one container. `max_total_bytes` counts
/// every byte actually decompressed for media — kept, rejected and re-read
/// duplicates alike — so a small archive cannot multiply its cost through
/// repeated references or a lying size header.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MediaLimits {
    /// Assets kept per card.
    pub max_count: usize,
    /// Decompressed bytes allowed for one asset.
    pub max_item_bytes: u64,
    /// Decompressed bytes allowed across the whole media pass.
    pub max_total_bytes: u64,
}

impl Default for MediaLimits {
    fn default() -> Self {
        Self {
            max_count: 128,
            max_item_bytes: 32 * 1024 * 1024,
            max_total_bytes: 128 * 1024 * 1024,
        }
    }
}

const PNG: MediaInfo = MediaInfo {
    mime: "image/png",
    class: "image",
    format: "png",
    extension: "png",
};
const JPEG: MediaInfo = MediaInfo {
    mime: "image/jpeg",
    class: "image",
    format: "jpeg",
    extension: "jpg",
};
const GIF: MediaInfo = MediaInfo {
    mime: "image/gif",
    class: "image",
    format: "gif",
    extension: "gif",
};
const WEBP: MediaInfo = MediaInfo {
    mime: "image/webp",
    class: "image",
    format: "webp",
    extension: "webp",
};
const BMP: MediaInfo = MediaInfo {
    mime: "image/bmp",
    class: "image",
    format: "bmp",
    extension: "bmp",
};
const AVIF: MediaInfo = MediaInfo {
    mime: "image/avif",
    class: "image",
    format: "avif",
    extension: "avif",
};
const HEIC: MediaInfo = MediaInfo {
    mime: "image/heic",
    class: "image",
    format: "heic",
    extension: "heic",
};
const MP3: MediaInfo = MediaInfo {
    mime: "audio/mpeg",
    class: "audio",
    format: "mp3",
    extension: "mp3",
};
const WAV: MediaInfo = MediaInfo {
    mime: "audio/wav",
    class: "audio",
    format: "wav",
    extension: "wav",
};
const OGG: MediaInfo = MediaInfo {
    mime: "audio/ogg",
    class: "audio",
    format: "ogg",
    extension: "ogg",
};
const FLAC: MediaInfo = MediaInfo {
    mime: "audio/flac",
    class: "audio",
    format: "flac",
    extension: "flac",
};
const M4A: MediaInfo = MediaInfo {
    mime: "audio/mp4",
    class: "audio",
    format: "m4a",
    extension: "m4a",
};
const MP4: MediaInfo = MediaInfo {
    mime: "video/mp4",
    class: "video",
    format: "mp4",
    extension: "mp4",
};
const MOV: MediaInfo = MediaInfo {
    mime: "video/quicktime",
    class: "video",
    format: "mov",
    extension: "mov",
};
const WEBM: MediaInfo = MediaInfo {
    mime: "video/webm",
    class: "video",
    format: "webm",
    extension: "webm",
};
const MKV: MediaInfo = MediaInfo {
    mime: "video/x-matroska",
    class: "video",
    format: "mkv",
    extension: "mkv",
};
const AVI: MediaInfo = MediaInfo {
    mime: "video/x-msvideo",
    class: "video",
    format: "avi",
    extension: "avi",
};
const OGV: MediaInfo = MediaInfo {
    mime: "video/ogg",
    class: "video",
    format: "ogv",
    extension: "ogv",
};

#[rustfmt::skip]
const SUPPORTED_MEDIA: &[MediaInfo] = &[
    PNG, JPEG, GIF, WEBP, BMP, AVIF, HEIC,
    MP3, WAV, OGG, FLAC, M4A,
    MP4, MOV, WEBM, MKV, AVI, OGV,
];

/// ISO Base Media File Format brands accepted as video containers.
const MP4_BRANDS: &[&[u8]] = &[
    b"isom", b"iso2", b"iso4", b"iso5", b"iso6", b"mp41", b"mp42", b"mp71", b"avc1", b"dash",
    b"M4V ", b"msdh", b"XAVC", b"HEVC",
];

/// Verify the payload's leading bytes against the signatures this crate
/// knows and return the format it proves. `None` means the payload is not a
/// supported media type (or is too short to tell) — never fall back to a
/// declared extension or MIME type in that case.
pub fn sniff_mime(bytes: &[u8]) -> Option<&'static MediaInfo> {
    if bytes.len() >= 16 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") && &bytes[12..16] == b"IHDR" {
        return Some(&PNG);
    }
    if bytes.len() >= 4 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(&JPEG);
    }
    if bytes.len() >= 13 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Some(&GIF);
    }
    if bytes.len() >= 16 && bytes.starts_with(b"RIFF") {
        return match &bytes[8..12] {
            b"WEBP" if matches!(&bytes[12..16], b"VP8 " | b"VP8L" | b"VP8X") => Some(&WEBP),
            b"WAVE" => Some(&WAV),
            b"AVI " => Some(&AVI),
            _ => None,
        };
    }
    // Bitmap: "BM" alone is too common to trust; the DIB header size
    // discriminates.
    if bytes.len() >= 26 && bytes.starts_with(b"BM") {
        let header = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
        if matches!(header, 12 | 40 | 52 | 56 | 64 | 108 | 124) {
            return Some(&BMP);
        }
    }
    if let Some(info) = sniff_iso_bmff(bytes) {
        return Some(info);
    }
    if bytes.len() >= 8 && bytes.starts_with(b"fLaC") {
        return Some(&FLAC);
    }
    if bytes.len() >= 28 && bytes.starts_with(b"OggS") && bytes[4] == 0 {
        return sniff_ogg(bytes);
    }
    if bytes.len() >= 10 && bytes.starts_with(b"ID3") {
        let syncsafe = bytes[6..10].iter().all(|&byte| byte & 0x80 == 0);
        if bytes[3] != 0xFF && bytes[4] != 0xFF && syncsafe {
            return Some(&MP3);
        }
    }
    // MPEG audio frame header: sync + a real layer, a legal bitrate index
    // and a legal sample-rate index.
    if bytes.len() >= 4 && bytes[0] == 0xFF {
        let (layer, rate) = (bytes[1], bytes[2]);
        if layer & 0xE0 == 0xE0
            && (layer >> 1) & 0x3 != 0
            && rate >> 4 != 0
            && rate >> 4 != 0xF
            && (rate >> 2) & 0x3 != 3
        {
            return Some(&MP3);
        }
    }
    if bytes.len() >= 12 && bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return sniff_ebml(bytes);
    }
    None
}

/// `ftyp` box: the major and compatible brands decide image / audio / video.
/// Brands that do not settle the class (plain HEIF, unknown) stay unverified.
fn sniff_iso_bmff(bytes: &[u8]) -> Option<&'static MediaInfo> {
    if bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
        return None;
    }
    let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    // Size 0 runs to the end of the file; size 1 is the 64-bit form, whose
    // compatible brands start past what we read — the major brand still counts.
    let brands_end = match box_size {
        0 => bytes.len(),
        1 => 16,
        size => size.min(bytes.len()),
    };
    let mut brands: Vec<&[u8]> = vec![&bytes[8..12]];
    let mut at = 16;
    while at + 4 <= brands_end {
        brands.push(&bytes[at..at + 4]);
        at += 4;
    }
    let has = |brand: &[u8]| brands.contains(&brand);
    if has(b"avif") || has(b"avis") {
        return Some(&AVIF);
    }
    if has(b"heic") || has(b"heix") {
        return Some(&HEIC);
    }
    if has(b"M4A ") || has(b"M4B ") || has(b"M4P ") {
        return Some(&M4A);
    }
    if has(b"qt  ") {
        return Some(&MOV);
    }
    if MP4_BRANDS.iter().any(|brand| has(brand)) {
        return Some(&MP4);
    }
    None
}

/// Ogg skeleton: the first page's initial packet names the codec.
fn sniff_ogg(bytes: &[u8]) -> Option<&'static MediaInfo> {
    let body = 27 + bytes[26] as usize;
    let packet = bytes.get(body..)?;
    if ["\x01vorbis", "OpusHead", "\x7fFLAC"]
        .iter()
        .any(|codec| packet.starts_with(codec.as_bytes()))
    {
        return Some(&OGG);
    }
    if packet.starts_with(b"\x80theora") {
        return Some(&OGV);
    }
    None
}

/// EBML header: the DocType element sits in the first few dozen bytes and
/// names the Matroska profile.
fn sniff_ebml(bytes: &[u8]) -> Option<&'static MediaInfo> {
    let head = &bytes[..bytes.len().min(64)];
    if head.windows(4).any(|window| window == b"webm") {
        return Some(&WEBM);
    }
    if head.windows(8).any(|window| window == b"matroska") {
        return Some(&MKV);
    }
    None
}

/// Reduce a container path — from an `embeded://` URI or a zip entry name —
/// to the form the media pass matches on, or `None` when the path is unsafe:
/// empty, absolute, a directory, containing `..`, a backslash, a drive
/// letter or a control character. A leading `./` is tolerated.
pub(crate) fn safe_relative_path(raw: &str) -> Option<&str> {
    let mut path = raw;
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    let bytes = path.as_bytes();
    let driven = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let safe = !path.is_empty()
        && !path.starts_with('/')
        && !path.ends_with('/')
        && !driven
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && !path.split('/').any(|component| component == "..");
    safe.then_some(path)
}

/// Path of an `embeded://` URI, or `None` when the URI is not embedded or
/// its path fails [`safe_relative_path`].
pub(crate) fn embeded_path(uri: &str) -> Option<&str> {
    safe_relative_path(uri.strip_prefix("embeded://")?)
}

/// File stem of a container path (`bg_ruins` for `assets/x/bg_ruins.webp`).
pub(crate) fn file_stem(path: &str) -> &str {
    Path::new(path)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(path)
}

/// Basename-only display label from the card's asset name, falling back to
/// the referenced file's stem: separators, `..` and control characters are
/// replaced so the label can never act as a path, and its length is bounded.
pub(crate) fn safe_asset_name(name: &str, fallback_stem: &str) -> String {
    fn clean(raw: &str) -> String {
        raw.chars()
            .map(|ch| {
                if ch.is_control()
                    || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                {
                    '_'
                } else {
                    ch
                }
            })
            .collect::<String>()
            .trim()
            .trim_matches('.')
            .to_string()
    }
    let mut label = clean(name);
    if label.is_empty() {
        label = clean(fallback_stem);
    }
    if label.is_empty() {
        label = "asset".to_string();
    }
    if label.chars().count() > 100 {
        label = label.chars().take(100).collect();
    }
    label
}

/// One-line summary for [`ExtractedMedia::description`], e.g.
/// `PNG 이미지, 24.5 KB`.
pub(crate) fn describe(info: &MediaInfo, bytes: u64) -> String {
    format!(
        "{} {}, {}",
        info.format.to_uppercase(),
        class_label(info.class),
        human_size(bytes)
    )
}

pub(crate) fn class_label(class: &str) -> &'static str {
    match class {
        "audio" => "오디오",
        "video" => "비디오",
        _ => "이미지",
    }
}

fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let bytes = bytes as f64;
    let size = if bytes < KB {
        return format!("{bytes:.0}바이트");
    } else if bytes < KB * KB {
        (bytes / KB, "KB")
    } else if bytes < KB * KB * KB {
        (bytes / (KB * KB), "MB")
    } else {
        (bytes / (KB * KB * KB), "GB")
    };
    format!("{:.1} {}", size.0, size.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mp4(brand: &str, compatible: &[&str]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let size = 8 + 4 + 4 + 4 * compatible.len();
        bytes.extend_from_slice(&(size as u32).to_be_bytes());
        bytes.extend_from_slice(b"ftyp");
        bytes.extend_from_slice(brand.as_bytes());
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        for brand in compatible {
            bytes.extend_from_slice(brand.as_bytes());
        }
        bytes
    }

    fn bmp(dib_header: u32) -> Vec<u8> {
        let mut bytes = b"BM\x9a\x00\x00\x00\x00\x00\x00\x00\x36\x00\x00\x00".to_vec();
        bytes.extend_from_slice(&dib_header.to_le_bytes());
        bytes.extend_from_slice(&[0; 8]);
        bytes
    }

    fn ogg(codec: &[u8]) -> Vec<u8> {
        let mut bytes = b"OggS\0\x02".to_vec();
        bytes.extend_from_slice(&[0; 20]);
        bytes.push(1);
        bytes.push(codec.len() as u8);
        bytes.extend_from_slice(codec);
        bytes
    }

    #[test]
    fn image_signatures_are_recognized() {
        assert_eq!(
            sniff_mime(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0DIHDR")
                .unwrap()
                .mime,
            "image/png"
        );
        assert_eq!(sniff_mime(b"\xFF\xD8\xFF\xE0").unwrap().mime, "image/jpeg");
        assert_eq!(
            sniff_mime(b"GIF89a\x00\x00\x00\x00\x00\x00\x00")
                .unwrap()
                .mime,
            "image/gif"
        );
        assert_eq!(
            sniff_mime(b"RIFF\x24\x00\x00\x00WEBPVP8 ").unwrap().mime,
            "image/webp"
        );
        assert_eq!(
            sniff_mime(b"RIFF\x24\x00\x00\x00WEBPVP8X").unwrap().mime,
            "image/webp"
        );
        assert_eq!(
            sniff_mime(b"GIF87a\x00\x00\x00\x00\x00\x00\x00")
                .unwrap()
                .mime,
            "image/gif"
        );
        assert_eq!(sniff_mime(&bmp(40)).unwrap().mime, "image/bmp");
        assert_eq!(sniff_mime(&bmp(124)).unwrap().mime, "image/bmp");
        assert_eq!(
            sniff_mime(&mp4("avif", &["avif", "mif1"])).unwrap().mime,
            "image/avif"
        );
        assert_eq!(
            sniff_mime(&mp4("mif1", &["mif1", "heic"])).unwrap().mime,
            "image/heic"
        );
    }

    #[test]
    fn audio_signatures_are_recognized() {
        assert_eq!(
            sniff_mime(b"ID3\x03\x00\x00\x00\x00\x00\x00").unwrap().mime,
            "audio/mpeg"
        );
        // Raw MPEG frame: sync, layer III, 128 kbps, 44.1 kHz.
        assert_eq!(sniff_mime(b"\xFF\xFB\x90\x44").unwrap().mime, "audio/mpeg");
        assert_eq!(
            sniff_mime(b"RIFF\x24\x00\x00\x00WAVEfmt ").unwrap().mime,
            "audio/wav"
        );
        assert_eq!(
            sniff_mime(b"fLaC\x00\x00\x00\x22").unwrap().mime,
            "audio/flac"
        );
        assert_eq!(sniff_mime(&ogg(b"\x01vorbis")).unwrap().mime, "audio/ogg");
        assert_eq!(sniff_mime(&ogg(b"OpusHead")).unwrap().mime, "audio/ogg");
        assert_eq!(
            sniff_mime(&mp4("M4A ", &["isom", "iso2"])).unwrap().mime,
            "audio/mp4"
        );
    }

    #[test]
    fn video_signatures_are_recognized() {
        assert_eq!(
            sniff_mime(&mp4("isom", &["isom", "iso2", "mp41"]))
                .unwrap()
                .mime,
            "video/mp4"
        );
        assert_eq!(
            sniff_mime(&mp4("mp42", &["mp42"])).unwrap().mime,
            "video/mp4"
        );
        assert_eq!(
            sniff_mime(&mp4("qt  ", &[])).unwrap().mime,
            "video/quicktime"
        );
        assert_eq!(
            sniff_mime(b"RIFF\x24\x00\x00\x00AVI LIST").unwrap().mime,
            "video/x-msvideo"
        );
        assert_eq!(sniff_mime(&ogg(b"\x80theora")).unwrap().mime, "video/ogg");
        let mut webm = vec![
            0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x01, 0x42, 0x82, 0x84, b'w', b'e', b'b', b'm',
        ];
        webm.extend_from_slice(&[0; 20]);
        assert_eq!(sniff_mime(&webm).unwrap().mime, "video/webm");
        let mut mkv = vec![
            0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x01, 0x42, 0x82, 0x88, b'm', b'a', b't', b'r',
        ];
        mkv.extend_from_slice(b"oska");
        mkv.extend_from_slice(&[0; 20]);
        assert_eq!(sniff_mime(&mkv).unwrap().mime, "video/x-matroska");
    }

    #[test]
    fn unsupported_and_ambiguous_payloads_stay_unverified() {
        assert!(sniff_mime(b"").is_none());
        assert!(
            sniff_mime(b"\x89PNG\r\n\x1a\n").is_none(),
            "PNG without IHDR"
        );
        assert!(sniff_mime(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0DXXXX").is_none());
        assert!(sniff_mime(b"wOF2\x00\x01\x00\x00\x00").is_none(), "font");
        assert!(
            sniff_mime(b"GIF89a\x00\x00\x00\x00\x00\x00").is_none(),
            "GIF shorter than its screen descriptor"
        );
        assert!(sniff_mime(b"{\"name\":\"a\"}").is_none(), "text");
        assert!(
            sniff_mime(b"RIFF\x24\x00\x00\x00XXXXVP8 ").is_none(),
            "unknown RIFF form"
        );
        assert!(
            sniff_mime(b"RIFF\x24\x00\x00\x00WEBPABCD").is_none(),
            "WEBP without a known chunk"
        );
        assert!(sniff_mime(&bmp(7)).is_none(), "BM with a bogus DIB size");
        assert!(
            sniff_mime(b"BM\x00\x00").is_none(),
            "BM too short to be a bitmap"
        );
        assert!(
            sniff_mime(&mp4("mif1", &["mif1"])).is_none(),
            "plain HEIF does not settle a class"
        );
        assert!(sniff_mime(&mp4("abcd", &[])).is_none(), "unknown brand");
        assert!(
            sniff_mime(&ogg(b"\x05unknown")).is_none(),
            "unknown Ogg codec"
        );
        assert!(sniff_mime(b"\xFF\xE0\x90\x44").is_none(), "reserved layer");
        assert!(
            sniff_mime(b"\xFF\xFB\xF0\x44").is_none(),
            "forbidden bitrate index"
        );
        assert!(
            sniff_mime(&[0x1A, 0x45, 0xDF, 0xA3, 0, 0, 0, 0, 0, 0, 0, 0]).is_none(),
            "EBML without a DocType"
        );
        assert!(
            sniff_mime(b"ID3\xFF\x00\x00\x00\x00\x00\x00").is_none(),
            "ID3 with an invalid version"
        );
    }

    #[test]
    fn sniffed_info_drives_labels_and_extensions() {
        let info = sniff_mime(b"\xFF\xD8\xFF\xE0").unwrap();
        let media = ExtractedMedia {
            name: "x".to_string(),
            kind: "icon".to_string(),
            source: "embeded://x.jpg".to_string(),
            mime: info.mime.to_string(),
            description: describe(info, 2048),
            tags: vec![info.class.to_string(), info.format.to_string()],
            bytes: Vec::new(),
        };
        assert_eq!(media.file_extension(), "jpg");
        assert_eq!(media.description, "JPEG 이미지, 2.0 KB");
        assert_eq!(media.tags, ["image", "jpeg"]);
        assert_eq!(
            ExtractedMedia {
                mime: "application/x-unknown".to_string(),
                ..media
            }
            .file_extension(),
            "bin"
        );
        assert_eq!(describe(&PNG, 512), "PNG 이미지, 512바이트");
        assert_eq!(describe(&MP4, 3 * 1024 * 1024), "MP4 비디오, 3.0 MB");
    }

    #[test]
    fn unsafe_paths_are_rejected() {
        assert_eq!(safe_relative_path("assets/a/b.png"), Some("assets/a/b.png"));
        assert_eq!(
            safe_relative_path("./assets/a/b.png"),
            Some("assets/a/b.png")
        );
        assert_eq!(safe_relative_path("././a.png"), Some("a.png"));
        for unsafe_path in [
            "",
            "/etc/passwd",
            "../card.json",
            "assets/../card.json",
            "a/..",
            "..",
            "assets/",
            "a\\..\\b.png",
            "C:\\x.png",
            "c:/x.png",
            "a\u{0}b.png",
            "a\nb.png",
        ] {
            assert_eq!(safe_relative_path(unsafe_path), None, "{unsafe_path:?}");
        }
        assert_eq!(embeded_path("embeded://assets/a.png"), Some("assets/a.png"));
        assert_eq!(embeded_path("embeded:///etc/passwd"), None);
        assert_eq!(embeded_path("https://x/a.png"), None);
    }

    #[test]
    fn asset_names_reduce_to_safe_basenames() {
        assert_eq!(safe_asset_name("joy", "unused"), "joy");
        assert_eq!(
            safe_asset_name("../../etc/passwd", "fallback"),
            "_.._etc_passwd"
        );
        assert_eq!(safe_asset_name("a/b\\c", "fallback"), "a_b_c");
        assert_eq!(safe_asset_name("..", "bg_ruins"), "bg_ruins");
        assert_eq!(safe_asset_name("  ", "bg_ruins"), "bg_ruins");
        assert_eq!(
            safe_asset_name("", file_stem("assets/x/bg_ruins.webp")),
            "bg_ruins"
        );
        assert_eq!(safe_asset_name("", ""), "asset");
        assert_eq!(safe_asset_name("a\u{1}b:c", ""), "a_b_c");
        assert_eq!(safe_asset_name(&"x".repeat(300), "").chars().count(), 100);
        assert_eq!(file_stem("assets/x/bg_ruins.webp"), "bg_ruins");
        assert_eq!(file_stem("noext"), "noext");
    }

    #[test]
    fn default_limits_are_nonzero() {
        let limits = MediaLimits::default();
        assert!(
            limits.max_count > 0
                && limits.max_item_bytes > 0
                && limits.max_total_bytes >= limits.max_item_bytes
        );
    }
}
