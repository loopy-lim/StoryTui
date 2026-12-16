use super::*;
use crate::settings::ApiKey;
use std::io::{Cursor, Write};
use tempfile::tempdir;

const SPLIT: &[u8] = include_bytes!("../../tests/fixtures/risu-split.risudat");

fn local_backup() -> Vec<u8> {
    let mut data = Vec::new();
    let image = include_bytes!("../../../../stories/rainy-reunion/images/characters/yuna.png");
    for item in [
        b"portrait.png".as_slice(),
        image,
        b"database.risudat",
        SPLIT,
    ] {
        data.extend((item.len() as u32).to_le_bytes());
        data.extend(item);
    }
    data
}

#[test]
fn risu_split_rooms_assets_and_presets_round_trip_without_keys() {
    let source = tempdir().unwrap();
    let root = source.path();
    let data = local_backup();
    let plan = prepare(root, &data).unwrap();
    assert!(!root.join("stories").exists());
    assert!(plan.preview.details.contains("에셋 1개"));
    let mut current = Settings {
        main_key: ApiKey("private-key-test".into()),
        ..Settings::default()
    };
    current.save_profile("내 설정").unwrap();
    let settings = plan.commit(root, true, current).unwrap().unwrap();
    assert_eq!(settings.profiles.len(), 3);
    assert_eq!(settings.main_key.0, "private-key-test");
    let saves = SaveStore::open(&root.join("saves")).unwrap();
    let slots = saves.list_slots();
    assert_eq!(slots.len(), 3);
    let auto = slots
        .iter()
        .find(|s| s.slot_id.starts_with("autosave-"))
        .unwrap();
    assert!(auto.description.as_ref().unwrap().contains("우산"));
    let folder = &auto.story_id;
    let lore = fs::read_to_string(root.join("stories").join(folder).join("lorebook.toml")).unwrap();
    assert!(lore.contains("휴관일"));
    saves.save(saves.load(&auto.slot_id).unwrap()).unwrap();
    let zip = root.join("full.zip");
    export(root, &settings, None, &zip).unwrap();
    assert!(export(root, &settings, None, &zip).is_err());
    let bytes = fs::read(zip).unwrap();
    let target = tempdir().unwrap();
    let plan = prepare(target.path(), &bytes).unwrap();
    for path in &plan.files {
        let data = fs::read(plan.stage.path().join(path)).unwrap();
        for secret in ["sensitive-test-only", "private-key-test"] {
            assert!(!data.windows(secret.len()).any(|w| w == secret.as_bytes()));
        }
    }
    let restored = plan
        .commit(target.path(), true, Settings::default())
        .unwrap()
        .unwrap();
    assert_eq!(restored.main_key.0, "");
    assert_eq!(restored.profiles, settings.profiles);
    for dir in ["stories", "saves"] {
        for path in files_under(root, dir).unwrap() {
            assert_eq!(
                fs::read(root.join(&path)).unwrap(),
                fs::read(target.path().join(&path)).unwrap(),
                "{path}"
            );
        }
    }
    assert_eq!(prepare(target.path(), &bytes).unwrap().preview.additions, 0);
    let one = root.join("one.zip");
    export(root, &settings, Some(folder), &one).unwrap();
    assert!(
        !prepare(target.path(), &fs::read(one).unwrap())
            .unwrap()
            .preview
            .has_settings
    );
}

#[test]
#[cfg(target_os = "linux")]
fn seek_past_four_gib_for_risu_media_and_reject_oversized_archives() {
    let root = tempdir().unwrap();
    let path = root.path().join("large.bin");
    let mut file = fs::File::create(&path).unwrap();
    let field = |file: &mut fs::File, data: &[u8]| {
        file.write_all(&(data.len() as u32).to_le_bytes()).unwrap();
        file.write_all(data).unwrap();
    };
    field(&mut file, b"unused.bin");
    file.write_all(&u32::MAX.to_le_bytes()).unwrap();
    file.seek(io::SeekFrom::Current(i64::from(u32::MAX)))
        .unwrap();
    field(&mut file, b"scene.png");
    field(
        &mut file,
        include_bytes!("../../../../stories/rainy-reunion/images/characters/yuna.png"),
    );
    field(&mut file, b"database.risudat");
    field(&mut file, br#"{"characters":[{"name":"Sample","firstMessage":"Hi","image":"assets/scene.png","additionalAssets":[["scene","assets/scene.png","png"]],"ccAssets":[{"type":"background","uri":"assets/scene.png","name":"room"},{"uri":"assets/missing.png"}]}]}"#);
    let plan = prepare_path(root.path(), &path).unwrap();
    assert!(plan.preview.details.contains("에셋 3개"));
    assert!(plan.preview.warnings.iter().any(|w| w.contains("에셋 1개")));
    assert!(
        plan.files
            .iter()
            .any(|p| p.ends_with("/assets/index.json.bak"))
    );
    let object = plan
        .files
        .iter()
        .find(|p| p.contains("/assets/objects/"))
        .unwrap();
    assert_eq!(
        fs::read(plan.stage.path().join(object)).unwrap(),
        include_bytes!("../../../../stories/rainy-reunion/images/characters/yuna.png")
    );
    file.set_len(MAX_BYTES + 1).unwrap();
    assert!(
        prepare_path(root.path(), &path)
            .err()
            .unwrap()
            .to_string()
            .contains("32 GiB")
    );
}

#[test]
fn risu_modules_and_card_rules_remain_opt_in_after_transfer() {
    let root = tempdir().unwrap();
    let data = serde_json::json!({"characters":[{"chaId":"c","name":"수현","firstMessage":"안녕", "customscript":[{"in":"하늘","out":"노을","type":"editinput"}]}],"modules":[{"name":"계절","id":"season","prompt":"겨울에 시작한다.","apiKey":"not-a-real-key"}]});
    let plan = prepare(root.path(), &serde_json::to_vec(&data).unwrap()).unwrap();
    assert!(plan.preview.details.contains("모듈 1개"));
    let path = plan
        .files
        .iter()
        .find(|p| p.ends_with("/sources/module.risum"))
        .unwrap();
    let bundled =
        crate::extensions::Package::parse(fs::read(plan.stage.path().join(path)).unwrap()).unwrap();
    assert_eq!(
        bundled
            .module
            .input("하늘", &mut Default::default(), "수현"),
        "노을"
    );
    let mut settings = plan
        .commit(root.path(), true, Settings::default())
        .unwrap()
        .unwrap();
    let installed = &mut settings.extensions.items[0];
    assert!(!installed.enabled);
    assert!(!String::from_utf8_lossy(&installed.package.bytes).contains("not-a-real-key"));
    installed.enabled = true;
    let path = root.path().join("portable.zip");
    export(root.path(), &settings, None, &path).unwrap();
    let fresh = tempdir().unwrap();
    let plan = prepare_path(fresh.path(), &path).unwrap();
    let restored = plan
        .commit(fresh.path(), true, Settings::default())
        .unwrap()
        .unwrap();
    assert!(!restored.extensions.items[0].enabled);
}

#[test]
fn rollback_preserves_concurrent_file_and_conflicts() {
    let root = tempdir().unwrap();
    let path = root.path();
    let plan = prepare(path, SPLIT).unwrap();
    let first = path.join(&plan.files[0]);
    let last = path.join(plan.files.last().unwrap());
    fs::create_dir_all(last.parent().unwrap()).unwrap();
    fs::write(&last, "existing").unwrap();
    assert!(plan.commit(path, true, Settings::default()).is_err());
    assert!(!first.exists());
    assert_eq!(fs::read_to_string(&last).unwrap(), "existing");
    assert!(!path.join("settings.json").exists());
    let plan = prepare(path, SPLIT).unwrap();
    assert!(!plan.files.iter().any(|name| path.join(name) == last));
    plan.commit(path, false, Settings::default()).unwrap();
    assert_eq!(fs::read_to_string(last).unwrap(), "existing");
}

#[test]
fn cold_character_and_chat_resolve_only_with_the_matching_payloads() {
    let root = tempdir().unwrap();
    let owner = "2b693f92-b5be-4738-b0e3-3b6bc751a898";
    let room = "84eac46b-c49b-48ba-832f-52efeff90dcd";
    let db = serde_json::json!({"characters":[{"chaId":"sample", "coldstorage":owner}]});
    let character = serde_json::json!({"character":{"chaId":"sample","name":"나래", "firstMessage":"안녕", "chats":[{"name":"숲", "message":[{"data":format!("\u{ef01}COLDSTORAGE\u{ef01}{room}")}]}]}});
    let messages = serde_json::json!({"message":[{"role":"char", "data":"나무가 보인다."}]});
    let mut bytes = Vec::new();
    for (name, value) in [
        ("database.risudat".into(), db),
        (format!("coldstorage_{owner}.json"), character),
        (format!("coldstorage_{room}.json"), messages),
    ] {
        assert!(prepare(root.path(), &bytes).is_err());
        for part in [name, value.to_string()] {
            bytes.extend((part.len() as u32).to_le_bytes());
            bytes.extend(part.as_bytes());
        }
    }
    let plan = prepare(root.path(), &bytes).unwrap();
    assert!(plan.preview.details.contains("나래"));
    assert!(plan.preview.details.contains("저장 2개"));
}

#[test]
fn old_generation_does_not_block_current_saves_and_hidden_pack_files_do_not_vanish() {
    let source = tempdir().unwrap();
    let root = source.path();
    prepare(root, SPLIT)
        .unwrap()
        .commit(root, false, Settings::default())
        .unwrap();
    let saves = SaveStore::open(&root.join("saves")).unwrap();
    let slot = &saves.list_slots()[0];
    let original = saves.load(&slot.slot_id).unwrap();
    let mut old = original.clone();
    old.story_version.major += 1;
    saves.save(old).unwrap();
    saves.save(original).unwrap();
    let zip = root.join("test.zip");
    let hidden = root.join("stories").join(&slot.story_id).join(".prompts");
    fs::create_dir(&hidden).unwrap();
    assert!(export(root, &Settings::default(), None, &zip).is_err());
    assert!(!zip.exists());
    fs::remove_dir(hidden).unwrap();
    export(root, &Settings::default(), None, &zip).unwrap();
    let target = tempdir().unwrap();
    let plan = prepare(target.path(), &fs::read(zip).unwrap()).unwrap();
    assert!(
        plan.preview
            .warnings
            .iter()
            .any(|w| w.contains(".bak") && w.contains("버전"))
    );
    plan.commit(target.path(), false, Settings::default())
        .unwrap();
    assert_eq!(
        SaveStore::open(&target.path().join("saves"))
            .unwrap()
            .list_slots()
            .len(),
        3
    );
}

#[test]
fn rejects_damaged_or_unsupported_data_before_installing() {
    let root = tempdir().unwrap();
    for bad in [
        &SPLIT[..SPLIT.len() - 1],
        b"RISUSAVE\0\x06\0\0\0\0\0\0",
        b"\0RISUSAVE\0\x09",
        b"\x12\0\0\0encryption.risudat",
        b"{}",
    ] {
        assert!(prepare(root.path(), bad).is_err());
    }
    for name in [
        "stories/../../outside.json",
        "stories/a/..\\outside.json",
        "settings.json",
    ] {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        archive.start_file("storytui-backup.json", options).unwrap();
        let manifest = serde_json::json!({"version":1,"files":{(name):hex_sha256(b"original")}});
        archive.write_all(manifest.to_string().as_bytes()).unwrap();
        archive.start_file(name, options).unwrap();
        archive.write_all(b"altered").unwrap();
        let bytes = archive.finish().unwrap().into_inner();
        assert!(prepare(root.path(), &bytes).is_err());
    }
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}
