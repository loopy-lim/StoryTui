mod script;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};
use story_import::modules::{self, Module};
use story_model::{GameState, StoryPack};
use story_persistence::checksum::hex_sha256;

pub const MAX_MODULE: usize = 2 * 1024 * 1024;
pub type Vars = BTreeMap<String, String>;
const PREFIX: &str = "storytui.module.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Mode {
    Chat,
    #[default]
    Mixed,
    Novel,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Play {
    pub mode: Mode,
    pub count: u8,
    pub automatic: bool,
    pub edit: bool,
    pub risk: bool,
    pub prompt: String,
    pub fixed: String,
}
impl Default for Play {
    fn default() -> Self {
        Self {
            mode: Mode::Mixed,
            count: 3,
            automatic: true,
            edit: false,
            risk: true,
            prompt: String::new(),
            fixed: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Extensions {
    #[serde(default)]
    pub play: BTreeMap<String, Play>,
    #[serde(default)]
    pub items: Vec<Installed>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Scope {
    Global,
    Story(String),
    Room(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Installed {
    pub scope: Scope,
    pub enabled: bool,
    pub package: Package,
    #[serde(default)]
    pub note: String,
    #[serde(skip)]
    pub permission: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Package(Arc<Content>);
impl std::ops::Deref for Package {
    type Target = Content;
    fn deref(&self) -> &Content {
        &self.0
    }
}
impl Serialize for Package {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(&self.bytes))
    }
}
impl<'de> Deserialize<'de> for Package {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let encoded = String::deserialize(d)?;
        if encoded.len() > MAX_MODULE * 2 {
            return Err(D::Error::custom("모듈 크기 초과"));
        }
        Self::parse(STANDARD.decode(encoded).map_err(D::Error::custom)?).map_err(D::Error::custom)
    }
}
#[derive(Debug, PartialEq)]
pub struct Content {
    pub module: Module,
    pub bytes: Vec<u8>,
    pub digest: String,
    pub ui: Widgets,
}
#[derive(Debug, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct Widgets {
    pub panel: String,
    pub choices: Vec<String>,
    pub script: Option<script::Script>,
    pub version: String,
}
impl Package {
    pub fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() > MAX_MODULE {
            return Err("모듈은 2 MiB까지 설치할 수 있어요.".into());
        }
        let mut module = modules::parse(&bytes)?;
        if module.name.trim().is_empty() {
            module.name = format!("모듈 {}", &hex_sha256(&bytes)[..8]);
        }
        if module.lore.len() > 1024 {
            return Err("모듈 로어는 1,024개까지 지원합니다.".into());
        }
        let mut ui = Widgets::default();
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some(widgets) = value
                .get("storytui")
                .or_else(|| value["module"].get("storytui"))
        {
            ui = serde_json::from_value(widgets.clone()).map_err(|e| e.to_string())?;
        }
        if ui.choices.len() > 12
            || ui.choices.iter().any(|s| s.len() > 1024)
            || ui.panel.len() > 8192
            || ui.script.as_ref().is_some_and(|s| s.code.len() > 32768)
        {
            return Err("모듈의 선택지·패널 또는 코드가 너무 큽니다.".into());
        }
        Ok(Self(Arc::new(Content {
            module,
            digest: hex_sha256(&bytes),
            bytes,
            ui,
        })))
    }
}
impl Installed {
    pub fn applies(&self, game: &GameState) -> bool {
        self.enabled
            && (self.package.ui.script.is_none() || self.permission)
            && match &self.scope {
                Scope::Global => true,
                Scope::Story(id) => id == &game.story_id,
                Scope::Room(id) => id == &game.session_id.to_string(),
            }
    }
}

pub fn variables(game: &GameState) -> Vars {
    game.strings
        .iter()
        .filter_map(|(k, v)| k.strip_prefix(PREFIX).map(|k| (k.to_owned(), v.clone())))
        .collect()
}
fn valid_vars(vars: &Vars) -> bool {
    vars.len() <= 128
        && vars
            .iter()
            .all(|(k, v)| !k.is_empty() && k.len() <= 128 && v.len() <= 4096)
        && vars.values().map(String::len).sum::<usize>() <= 65536
}
pub fn set_variables(game: &mut GameState, vars: Vars) -> bool {
    let mut clean = true;
    let mut remaining = 65536;
    let mut count = 0;
    game.strings.retain(|k, _| !k.starts_with(PREFIX));
    for (key, value) in vars {
        if key == "chat_index" {
            continue;
        }
        if count >= 128
            || key.is_empty()
            || key.len() > 128
            || value.len() > 4096
            || value.len() > remaining
        {
            clean = false;
            continue;
        }
        count += 1;
        remaining -= value.len();
        game.strings.insert(format!("{PREFIX}{key}"), value);
    }
    clean
}

impl Extensions {
    pub fn active<'a>(&'a self, game: &GameState) -> Vec<&'a Installed> {
        self.items
            .iter()
            .filter(|m| m.applies(game))
            .take(32)
            .collect()
    }
    pub fn policy(&self, game: &GameState) -> Play {
        self.play
            .get(&game.story_id)
            .or_else(|| self.play.get(""))
            .cloned()
            .unwrap_or_default()
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.items.len() > 32
            || self
                .items
                .iter()
                .map(|m| m.package.bytes.len())
                .sum::<usize>()
                > 16 * 1024 * 1024
            || self.items.iter().any(|m| m.note.len() > 4096)
        {
            return Err("모듈은 최대 32개, 합계 16 MiB까지입니다.");
        }
        if self
            .play
            .values()
            .any(|p| !(1..=5).contains(&p.count) || p.prompt.len() > 4096 || p.fixed.len() > 8192)
        {
            return Err("진행 설정의 크기나 개수를 확인하세요.");
        }
        Ok(())
    }
}

pub fn character(pack: &StoryPack) -> &str {
    pack.characters
        .values()
        .next()
        .map(|ch| ch.name.as_str())
        .unwrap_or(&pack.metadata.title)
}

pub fn decorate(pack: &StoryPack, modules: &[&Installed], policy: &Play, vars: &Vars) -> StoryPack {
    let mut copy = pack.clone();
    copy.metadata.default_choice_count = policy.count.clamp(1, 5);
    let name = character(pack);
    let mut scratch = vars.clone();
    for item in modules {
        let m = &item.package.module;
        for source in [&m.prompt, &item.note] {
            if !source.trim().is_empty() {
                let expanded = m.expand(source, &mut scratch, name);
                copy.prompts.system.push('\n');
                copy.prompts.system.extend(expanded.chars().take(4096));
            }
        }
        for entry in &m.lore {
            if pack
                .lorebook
                .entries
                .iter()
                .any(|l| l.content == entry.content && l.keys == entry.keys)
            {
                continue;
            }
            let mut entry = entry.clone();
            entry.id = format!("{}:{}", &item.package.digest[..12], entry.id);
            entry.content = m.expand(&entry.content, &mut scratch, name);
            copy.lorebook.entries.push(entry);
        }
    }
    copy
}
