use crate::CharacterId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Portrait,
    Sprite,
    Illustration,
    Background,
    Video,
    Animation,
    Bgm,
    Sfx,
    Voice,
    VisualEffect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    Inline,
    SceneBackground,
    CharacterLayer,
    Overlay,
    AudioTrack,
    Fullscreen,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Card,
    User,
    Vision { model: String, version: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Metadata {
    pub description: String,
    pub tags: Vec<String>,
    pub characters: Vec<CharacterId>,
    pub location: Option<String>,
    pub emotion: Option<String>,
    pub action: Option<String>,
    pub outfit: Option<String>,
    pub pose: Option<String>,
    pub environment: Option<String>,
    pub camera: Option<String>,
    pub required_flags: BTreeMap<String, bool>,
    pub embedding: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub id: String,
    pub content_hash: String,
    pub name: String,
    pub source: String,
    pub mime: String,
    pub kind: AssetKind,
    pub placement: Placement,
    pub provenance: Provenance,
    pub metadata: Metadata,
    #[serde(default)]
    pub user_metadata: Option<Metadata>,
    #[serde(default)]
    pub preference: i8,
}

impl Asset {
    pub fn effective(&self) -> &Metadata {
        self.user_metadata.as_ref().unwrap_or(&self.metadata)
    }
    pub fn alt(&self) -> &str {
        let description = self.effective().description.trim();
        if description.is_empty() {
            &self.name
        } else {
            description
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub version: u32,
    pub assets: Vec<Asset>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            version: 1,
            assets: Vec::new(),
        }
    }
}
