use image::{DynamicImage, ImageFormat};
use std::io::Cursor;
use story_assets::{
    AssetKind, AssetStore, Catalog, Metadata, NewAsset, Placement, Provenance, Scene, rank,
};
use story_model::CharacterId;

#[test]
fn mp3_scan_skips_large_cover_art_and_rejects_invalid_tags() {
    let root = tempfile::tempdir().unwrap();
    let store = AssetStore::new(root.path()).unwrap();
    let mut catalog = Catalog::default();
    let size = 70_000usize;
    let mut data = b"ID3\x04\0\0".to_vec();
    for shift in [21, 14, 7, 0] {
        data.push(((size >> shift) & 127) as u8);
    }
    data.resize(10 + size, 0);
    data[20..24].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
    assert!(
        store
            .import_local(&mut catalog, "cover.mp3", &data)
            .is_err()
    );
    data.extend_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
    data.resize(10 + size + 417, 0);
    store
        .import_local(&mut catalog, "music.mp3", &data)
        .unwrap();
    assert_eq!(catalog.assets[0].mime, "audio/mpeg");
    data[6] |= 0x80;
    assert!(
        store
            .import_local(&mut catalog, "broken.mp3", &data)
            .is_err()
    );
}

fn png() -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::new_rgb8(3, 2)
        .write_to(&mut bytes, ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

fn cg<'a>(name: &'a str, bytes: &'a [u8]) -> NewAsset<'a> {
    NewAsset {
        name,
        source: "embeded://cg/scene.png",
        kind: AssetKind::Illustration,
        placement: Placement::Inline,
        provenance: Provenance::Card,
        metadata: Metadata {
            tags: vec!["우산".into()],
            characters: vec![CharacterId("yuna".into())],
            location: Some("cafe".into()),
            ..Default::default()
        },
        bytes,
    }
}

#[test]
fn content_addressing_pins_bytes_and_does_not_accept_paths() {
    let root = tempfile::tempdir().unwrap();
    let store = AssetStore::new(root.path()).unwrap();
    let mut catalog = store.load().unwrap();
    let bytes = png();
    store.register(&mut catalog, cg("one", &bytes)).unwrap();
    store.register(&mut catalog, cg("two", &bytes)).unwrap();
    assert_eq!(
        std::fs::read_dir(root.path().join("assets/objects"))
            .unwrap()
            .count(),
        1
    );
    assert_eq!(catalog.assets.len(), 2);
    store.save(&catalog).unwrap();
    assert_eq!(store.load().unwrap(), catalog);
    let hash = &catalog.assets[0].content_hash;
    assert_eq!(store.read(hash).unwrap(), bytes);
    assert!(store.read("../story.toml").is_err());
    std::fs::write(root.path().join("assets/objects").join(hash), b"changed").unwrap();
    assert!(store.read(hash).is_err());
    assert!(
        store
            .register(&mut catalog, cg("fake.png", b"\x89PNG\r\n\x1a\n"))
            .is_err()
    );
}

#[cfg(unix)]
#[test]
fn linked_storage_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(other.path(), root.path().join("assets")).unwrap();
    assert!(AssetStore::new(root.path()).is_err());
    assert_eq!(std::fs::read_dir(other.path()).unwrap().count(), 0);
}

#[test]
fn actual_paragraph_must_match_and_constraints_cannot_be_bought() {
    let root = tempfile::tempdir().unwrap();
    let store = AssetStore::new(root.path()).unwrap();
    let mut catalog = Catalog::default();
    let id = store.register(&mut catalog, cg("우산", &png())).unwrap();
    catalog.assets[0].preference = 3;
    let mut scene = Scene {
        paragraph: "유나가 노란 우산을 펼쳤다.",
        location: "cafe",
        ..Default::default()
    };
    assert!(rank(&catalog, &scene, 1).is_empty());
    scene.characters.insert(CharacterId("yuna".into()));
    assert_eq!(rank(&catalog, &scene, 1)[0].asset.id, id);
    scene.location = "park";
    assert!(rank(&catalog, &scene, 1).is_empty());
    scene.location = "cafe";
    scene.paragraph = "유나는 잠시 눈을 감았다.";
    assert!(rank(&catalog, &scene, 1).is_empty());
    scene.paragraph = "유나가 우산을 펼쳤다.";
    catalog.assets[0]
        .metadata
        .required_flags
        .insert("met".into(), true);
    assert!(rank(&catalog, &scene, 1).is_empty());
    scene.flags.insert("met".into(), true);
    assert_eq!(rank(&catalog, &scene, 1).len(), 1);
    scene
        .recent_hashes
        .insert(catalog.assets[0].content_hash.clone());
    assert!(rank(&catalog, &scene, 1).is_empty());
}
