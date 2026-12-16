pub use crate::index_media::append as append_media;
use crate::{ImportOptions, ImportOutput, card, charx, report::ImportReport, scaffold};
use std::path::Path;
use story_persistence::checksum::hex_sha256;

pub fn import_bytes(root: &Path, filename: &str, bytes: &[u8]) -> Result<ImportOutput, String> {
    if bytes.is_empty() || bytes.len() > 64 * 1024 * 1024 {
        return Err("카드 파일 크기를 확인해 주세요.".into());
    }
    let ext = Path::new(filename)
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let parsed = match ext.as_str() {
        "json" => card::parse_card_json(
            std::str::from_utf8(bytes).map_err(|_| "카드 JSON이 UTF-8이 아닙니다")?,
        )?,
        "png" => card::parse_card_png(bytes)?,
        "charx" => charx::parse_charx(bytes)?,
        _ => return Err("PNG, JSON 또는 CHARX 카드를 선택해 주세요.".into()),
    };
    import_parsed(root, &parsed, bytes)
}

pub fn import_parsed(
    root: &Path,
    parsed: &card::ParsedCard,
    identity: &[u8],
) -> Result<ImportOutput, String> {
    let id = format!("card-{}", &hex_sha256(identity)[..24]);
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let pack_dir = root.join(&id);
    if pack_dir.try_exists().map_err(|e| e.to_string())? {
        return Err("이미 서재에 있는 카드입니다.".into());
    }
    let staging = tempfile::tempdir_in(root).map_err(|e| e.to_string())?;
    let staged = staging.path().join("pack");
    let mut report = ImportReport::new(&parsed.canonical.name, &parsed.spec_label);
    report.pack_dir = pack_dir.clone();
    scaffold::emit_named(
        parsed,
        None,
        &staged,
        &ImportOptions::default(),
        &mut report,
        &id,
    )?;
    report.write(&staged.join("import-report.md"))?;
    std::fs::rename(staged, &pack_dir).map_err(|e| e.to_string())?;
    Ok(ImportOutput { pack_dir, report })
}
