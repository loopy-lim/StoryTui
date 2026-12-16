use crate::{Asset, AssetKind, Catalog, Placement};
use std::collections::{BTreeMap, BTreeSet};
use story_model::CharacterId;

#[derive(Default)]
pub struct Scene<'a> {
    pub paragraph: &'a str,
    pub characters: BTreeSet<CharacterId>,
    pub location: &'a str,
    pub flags: BTreeMap<String, bool>,
    pub outfits: BTreeMap<CharacterId, String>,
    pub recent_hashes: BTreeSet<String>,
}

pub fn select_turn(
    catalog: &Catalog,
    game: &story_model::GameState,
    pack: &story_model::StoryPack,
) -> Vec<story_model::MediaCue> {
    let Some((entry, previous)) = game.history.split_last() else {
        return vec![];
    };
    let recent_hashes = previous
        .iter()
        .rev()
        .take(3)
        .flat_map(|turn| turn.media.iter().flatten())
        .map(|cue| cue.content_hash.clone())
        .collect();
    let mut scene = Scene {
        location: &game.location.0,
        flags: game.flags.clone(),
        recent_hashes,
        ..Default::default()
    };
    let mut selected = Vec::new();
    for (index, paragraph) in story_model::timeline::paragraphs(&entry.narration)
        .into_iter()
        .take(32)
        .enumerate()
    {
        scene.paragraph = paragraph;
        scene.characters = pack
            .characters
            .iter()
            .filter(|(_, actor)| !actor.name.is_empty() && paragraph.contains(&actor.name))
            .map(|(id, _)| id.clone())
            .collect();
        if let Some(candidate) = rank(catalog, &scene, 1).first() {
            let asset = candidate.asset;
            scene.recent_hashes.insert(asset.content_hash.clone());
            selected.push(story_model::MediaCue {
                paragraph: index as u32,
                asset_id: asset.id.clone(),
                content_hash: asset.content_hash.clone(),
                alt: asset.alt().chars().take(240).collect(),
                hidden: false,
            });
            if selected.len() == 2 {
                break;
            }
        }
    }
    selected
}

#[derive(Debug)]
pub struct Candidate<'a> {
    pub asset: &'a Asset,
    pub score: i32,
}

pub fn rank<'a>(catalog: &'a Catalog, scene: &Scene<'_>, limit: usize) -> Vec<Candidate<'a>> {
    let paragraph = scene.paragraph.to_lowercase();
    let mentioned = |term: &str| {
        let term = term.trim();
        term.chars().count() >= 2 && paragraph.contains(&term.to_lowercase())
    };
    let mut matches = Vec::new();
    for asset in &catalog.assets {
        let meta = asset.effective();
        if asset.kind != AssetKind::Illustration
            || asset.placement != Placement::Inline
            || scene.recent_hashes.contains(&asset.content_hash)
            || meta
                .characters
                .iter()
                .any(|id| !scene.characters.contains(id))
            || meta
                .location
                .as_deref()
                .is_some_and(|place| place != scene.location)
            || meta
                .required_flags
                .iter()
                .any(|(flag, value)| scene.flags.get(flag) != Some(value))
            || meta.outfit.as_ref().is_some_and(|outfit| {
                meta.characters.is_empty()
                    || meta
                        .characters
                        .iter()
                        .any(|id| scene.outfits.get(id) != Some(outfit))
            })
            || meta
                .action
                .as_deref()
                .is_some_and(|action| !mentioned(action))
            || meta
                .emotion
                .as_deref()
                .is_some_and(|emotion| !mentioned(emotion))
        {
            continue;
        }
        let tags = meta
            .tags
            .iter()
            .filter(|tag| mentioned(tag))
            .map(|tag| tag.trim().to_lowercase())
            .collect::<BTreeSet<_>>();
        let direct = meta.action.is_some() || meta.emotion.is_some();
        if !direct
            && (tags.is_empty()
                || (tags.len() < 2 && meta.characters.is_empty() && meta.location.is_none()))
        {
            continue;
        }
        let score = 4 * tags.len() as i32
            + 5 * i32::from(direct)
            + 2 * i32::from(!meta.characters.is_empty())
            + i32::from(meta.location.is_some())
            + i32::from(asset.preference.clamp(-3, 3));
        if score >= 5 {
            matches.push(Candidate { asset, score });
        }
    }
    matches.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.asset.id.cmp(&b.asset.id))
    });
    let mut seen = BTreeSet::new();
    matches.retain(|candidate| seen.insert(&candidate.asset.content_hash));
    matches.truncate(limit);
    matches
}
