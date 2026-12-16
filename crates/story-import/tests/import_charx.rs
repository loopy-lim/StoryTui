//! End-to-end: a synthetic RisuAI `.charx` compiles into a pack the real
//! PackLoader accepts, with the avatar restored from `embeded://`.

use story_import::{ImportOptions, import_card};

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

#[test]
fn charx_imports_to_a_loader_verified_pack() {
    let temp = tempfile::tempdir().expect("tempdir");
    let card_json = r#"{
        "spec": "chara_card_v3",
        "data": {
            "name": "세라핀",
            "description": "숲의 약사",
            "first_mes": "어서 오세요.",
            "character_book": {
                "name": "숲의 기록",
                "entries": [
                    {"keys": ["약초"], "content": "약초는 숲 북쪽에서 난다.", "enabled": true}
                ]
            },
            "assets": [
                {"type": "icon", "uri": "embeded://assets/icon/images/avatar.png", "name": "avatar", "ext": "png"},
                {"type": "background", "uri": "embeded://assets/background/images/bg.png", "name": "bg", "ext": "png"}
            ]
        }
    }"#;
    let zip_bytes = build_zip(&[
        ("card.json", card_json.as_bytes()),
        ("assets/icon/images/avatar.png", b"fakepng"),
        ("assets/background/images/bg.png", b"fakebg"),
    ]);
    let card_path = temp.path().join("seraphine.charx");
    std::fs::write(&card_path, &zip_bytes).expect("write charx");
    let out_dir = temp.path().join("pack");

    let output =
        import_card(&card_path, Some(&out_dir), &ImportOptions::default()).expect("import");
    assert!(output.report.loader_verified, "PackLoader self-check");
    // The Hangul name slugs to the `card` fallback.
    assert!(out_dir.join("images/characters/card.png").exists());
    // The background lands on the scene-image convention path.
    assert_eq!(
        std::fs::read(out_dir.join("images/locations/default-location.png")).expect("bg"),
        b"fakebg",
    );
    assert_eq!(output.report.lorebook_entries, 1);
    // The raw card JSON (with its embeded:// URIs) ships untouched.
    let raw = std::fs::read_to_string(out_dir.join("sources/card.json")).expect("raw card");
    assert!(raw.contains("embeded://"), "{raw}");
    let report = std::fs::read_to_string(out_dir.join("import-report.md")).expect("report");
    assert!(report.contains("embeded://"), "{report}");
    assert!(report.contains("배경 자산"), "{report}");
}

/// rpack substitution inverse (encode side) so tests can forge RisuAI's
/// `module.risum` binary exactly the way the app writes it.
fn rpack_encode_table() -> [u8; 256] {
    let mut encode = [0_u8; 256];
    for (original, substituted) in story_import::risum::RPACK_DECODE.iter().enumerate() {
        encode[*substituted as usize] = original as u8;
    }
    encode
}

fn build_risum(json: &str) -> Vec<u8> {
    let encode = rpack_encode_table();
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
fn module_risum_global_lore_merges_into_the_pack_lorebook() {
    let temp = tempfile::tempdir().expect("tempdir");
    let card_json = r#"{
        "spec": "chara_card_v3",
        "data": {
            "name": "세라핀",
            "description": "숲의 약사",
            "first_mes": "어서 오세요.",
            "character_book": {
                "name": "숲의 기록",
                "entries": [
                    {"keys": ["약초"], "content": "약초는 숲 북쪽에서 난다.", "enabled": true}
                ]
            }
        }
    }"#;
    let module = build_risum(
        r#"{"type":"risuModule","module":{"name":"세라핀 Module","lorebook":[
            {"key":"마법","insertorder":20,"comment":"마법",
             "content":"이 숲의 마법은 대가를 요구한다.","mode":"normal"},
            {"key":"상시","insertorder":1,"content":"계절은 항상 가을이다.","mode":"constant"}
        ],"regex":[],"trigger":[]}}"#,
    );
    let zip_bytes = build_zip(&[
        ("card.json", card_json.as_bytes()),
        ("module.risum", &module),
    ]);
    let card_path = temp.path().join("seraphine.charx");
    std::fs::write(&card_path, &zip_bytes).expect("write charx");
    let out_dir = temp.path().join("pack");

    let output =
        import_card(&card_path, Some(&out_dir), &ImportOptions::default()).expect("import");
    assert!(output.report.loader_verified, "PackLoader self-check");
    // 1 embedded + 2 recovered global entries.
    assert_eq!(output.report.lorebook_entries, 3);
    let lorebook = std::fs::read_to_string(out_dir.join("lorebook.toml")).expect("lorebook");
    assert!(lorebook.contains("약초"), "{lorebook}");
    assert!(lorebook.contains("이 숲의 마법은"), "{lorebook}");
    assert!(lorebook.contains("risum-0"), "{lorebook}");
    // The constant entry carries its flag through serialization.
    assert!(lorebook.contains("상시"), "{lorebook}");
    let report = std::fs::read_to_string(out_dir.join("import-report.md")).expect("report");
    assert!(report.contains("글로벌 로어 2개"), "{report}");
    assert!(report.contains("병합했습니다"), "{report}");
}

/// The real RisuRealm sample's background is a WEBP; prove the written file
/// decodes with the same `image` decoder the host's scene-image path uses.
#[test]
fn real_webp_background_imports_and_decodes() {
    let temp = tempfile::tempdir().expect("tempdir");
    let webp: &[u8] = include_bytes!("fixtures/bg_ruins.webp");
    let card_json = r#"{
        "spec": "chara_card_v3",
        "data": {
            "name": "세라핀",
            "first_mes": "어서 오세요.",
            "assets": [
                {"type": "x-risu-asset", "uri": "embeded://assets/other/image/bg_ruins.webp", "name": "bg_ruins", "ext": "webp"}
            ]
        }
    }"#;
    let zip_bytes = build_zip(&[
        ("card.json", card_json.as_bytes()),
        ("assets/other/image/bg_ruins.webp", webp),
    ]);
    let card_path = temp.path().join("seraphine.charx");
    std::fs::write(&card_path, &zip_bytes).expect("write charx");
    let out_dir = temp.path().join("pack");

    import_card(&card_path, Some(&out_dir), &ImportOptions::default()).expect("import");
    let written =
        std::fs::read(out_dir.join("images/locations/default-location.webp")).expect("bg");
    assert_eq!(written, webp, "background bytes preserved verbatim");
    let decoded = image::ImageReader::new(std::io::Cursor::new(&written))
        .with_guessed_format()
        .expect("reader")
        .decode()
        .expect("webp decodes with the host's decoder");
    assert!(decoded.width() > 0 && decoded.height() > 0);
}

#[test]
fn additional_media_is_extracted_reported_and_indexed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let webp: &[u8] = include_bytes!("fixtures/bg_ruins.webp");
    let card_json = r#"{
        "spec": "chara_card_v3",
        "data": {
            "name": "세라핀",
            "first_mes": "어서 오세요.",
            "assets": [
                {"type": "icon", "uri": "embeded://assets/icon/images/avatar.png", "name": "main", "ext": "png"},
                {"type": "x-risu-asset", "uri": "embeded://assets/other/image/extra.webp", "name": "extra", "ext": "webp"},
                {"type": "x-risu-asset", "uri": "embeded://assets/other/fonts/font_hand.woff2", "name": "font_hand", "ext": "woff2"},
                {"type": "x-risu-asset", "uri": "https://example.com/remote.png", "name": "remote", "ext": "png"}
            ]
        }
    }"#;
    let zip_bytes = build_zip(&[
        ("card.json", card_json.as_bytes()),
        ("assets/icon/images/avatar.png", b"fakepng"),
        ("assets/other/image/extra.webp", webp),
        ("assets/other/fonts/font_hand.woff2", b"fakefont"),
    ]);

    let parsed = story_import::charx::parse_charx(&zip_bytes).expect("charx");
    let media: &story_import::ExtractedMedia = &parsed.media[0];
    assert_eq!(parsed.media.len(), 1, "font and remote URL are not media");
    assert_eq!(media.mime, "image/webp");
    assert_eq!(media.file_extension(), "webp");
    assert_eq!(media.name, "extra");
    assert_eq!(media.kind, "x-risu-asset");
    assert_eq!(media.source, "embeded://assets/other/image/extra.webp");
    assert_eq!(media.bytes, webp);

    let card_path = temp.path().join("seraphine.charx");
    std::fs::write(&card_path, &zip_bytes).expect("write charx");
    let out_dir = temp.path().join("pack");
    let output =
        import_card(&card_path, Some(&out_dir), &ImportOptions::default()).expect("import");
    assert!(output.report.loader_verified, "PackLoader self-check");
    assert!(out_dir.join("images/characters/card.png").exists());
    let report = std::fs::read_to_string(out_dir.join("import-report.md")).expect("report");
    assert!(report.contains("1개를 미디어로 추출했습니다"), "{report}");
    assert!(report.contains("이미지 1"), "{report}");
    assert!(
        report.contains("2개는 미지원")
            && report.contains("서명을 확인할 수 없는 데이터 1")
            && report.contains("외부 URI (내려받지 않음) 1"),
        "{report}"
    );
    let store = story_assets::AssetStore::new(&out_dir).unwrap();
    let catalog = store.load().unwrap();
    assert_eq!(catalog.assets.len(), 1);
    assert_eq!(catalog.assets[0].name, "extra");
    assert_eq!(catalog.assets[0].alt(), "extra");
    assert!(catalog.assets[0].metadata.description.is_empty());
    assert_eq!(store.read(&catalog.assets[0].content_hash).unwrap(), webp);
    assert!(!out_dir.join("images").join("extra.webp").exists());
}
