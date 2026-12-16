use crate::{card::ParsedCard, report::ImportReport};
use std::path::Path;
use story_assets::{AssetKind, AssetStore, Catalog, Metadata, NewAsset, Placement, Provenance};
use story_model::CharacterId;

pub(crate) fn index(
    parsed: &ParsedCard,
    out: &Path,
    character_id: &str,
    report: &mut ImportReport,
) -> Result<(), String> {
    let store = AssetStore::new(out).map_err(|e| e.to_string())?;
    let mut catalog = Catalog::default();
    let card = &parsed.canonical;
    for (image, name, kind, placement) in [
        (
            &card.avatar,
            "대표 이미지",
            AssetKind::Portrait,
            Placement::CharacterLayer,
        ),
        (
            &card.background,
            "기본 배경",
            AssetKind::Background,
            Placement::SceneBackground,
        ),
    ] {
        let Some(image) = image else {
            continue;
        };
        let mut metadata = Metadata::default();
        if kind == AssetKind::Portrait {
            metadata.characters.push(CharacterId(character_id.into()));
        }
        if let Err(error) = store.register(
            &mut catalog,
            NewAsset {
                name,
                source: "card:canonical",
                kind,
                placement,
                provenance: Provenance::Card,
                metadata,
                bytes: &image.bytes,
            },
        ) {
            report.warn(format!("{name} 갤러리 등록 제외: {error}"));
        }
    }
    append(
        &store,
        &mut catalog,
        character_id,
        report,
        parsed.media.iter().map(Ok),
    )
}

pub fn append<T: std::borrow::Borrow<crate::media::ExtractedMedia>>(
    store: &AssetStore,
    catalog: &mut Catalog,
    character_id: &str,
    report: &mut ImportReport,
    items: impl IntoIterator<Item = Result<T, String>>,
) -> Result<(), String> {
    for (index, item) in items.into_iter().enumerate() {
        let item = item?;
        let item = item.borrow();
        let role = item.kind.to_ascii_lowercase();
        let (kind, placement) = if item.mime.starts_with("video/") {
            (AssetKind::Video, Placement::Inline)
        } else if item.mime.starts_with("audio/") {
            let kind = match role.as_str() {
                "bgm" | "music" => AssetKind::Bgm,
                "voice" => AssetKind::Voice,
                _ => AssetKind::Sfx,
            };
            (kind, Placement::AudioTrack)
        } else {
            match role.as_str() {
                "icon" => (AssetKind::Portrait, Placement::CharacterLayer),
                "emotion" | "sprite" | "expression" => {
                    (AssetKind::Sprite, Placement::CharacterLayer)
                }
                "background" | "background_image" => {
                    (AssetKind::Background, Placement::SceneBackground)
                }
                _ if item.mime == "image/gif" => (AssetKind::Animation, Placement::Inline),
                _ => (AssetKind::Illustration, Placement::Inline),
            }
        };
        let mut metadata = Metadata {
            tags: item
                .name
                .split(['_', '-', '.', ' '])
                .filter(|s| s.chars().count() >= 2 && s.len() <= 256)
                .take(32)
                .map(str::to_owned)
                .collect(),
            ..Default::default()
        };
        if placement == Placement::CharacterLayer {
            metadata.characters.push(CharacterId(character_id.into()));
        }
        let origin = if item.source.starts_with("data:") {
            "inline"
        } else {
            item.source.as_str()
        };
        let source = format!("charx:{index}:{origin}");
        if source.len() > 4096 || item.name.len() > 1024 {
            report.warn(format!("에셋 {index}: 이름 또는 출처가 너무 깁니다"));
            continue;
        }
        if let Err(error) = store.register(
            catalog,
            NewAsset {
                name: &item.name,
                source: &source,
                kind,
                placement,
                provenance: Provenance::Card,
                metadata,
                bytes: &item.bytes,
            },
        ) {
            report.warn(format!("에셋 {index} 갤러리 등록 제외: {error}"));
        }
    }
    if !catalog.assets.is_empty() {
        store.save(catalog).map_err(|e| e.to_string())?;
        report.mapped.push(format!(
            "로컬 에셋 {}개 → assets/index.json",
            catalog.assets.len()
        ));
    }
    Ok(())
}
