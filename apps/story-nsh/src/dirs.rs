//! Data directories and first-run setup.
//!
//! Dev checkout: the workspace root (its `stories/` is detected) so the app
//! behaves like the TUI. Installed app: the platform's data directory, with
//! the bundled starter pack extracted on first run so a fresh install has a
//! story to play. `STORYTUI_HOME` overrides both; tests pin a temp root.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use include_dir::{Dir, include_dir};

/// The starter pack shipped inside the binary.
static BUNDLED_PACK: Dir = include_dir!("$CARGO_MANIFEST_DIR/../../stories/rainy-reunion");
/// Test-pinned root (checked before everything else).
static ROOT_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();
/// The engine's data directory, pinned from the engine thread (the mobile
/// hosts set it; the ambient is only readable there).
static ENGINE_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Remember the engine's data directory for the mobile data root. Called
/// from the root component, while the engine's ambient is in scope.
pub fn pin_engine_data_dir() {
    if let Some(dir) = nsh_core::element::data_dir() {
        let _ = ENGINE_DATA_DIR.set(dir);
    }
}

/// Pin the data root (tests only).
#[doc(hidden)]
#[cfg_attr(not(test), allow(dead_code))] // tests point the root at a temp dir
pub fn set_root_override(path: PathBuf) {
    let _ = ROOT_OVERRIDE.set(path);
}

/// The app's data root: `stories/`, `saves/` and `settings.json` live here.
pub fn data_root() -> PathBuf {
    if let Some(root) = ROOT_OVERRIDE.get() {
        return root.clone();
    }
    if let Ok(home) = std::env::var("STORYTUI_HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home);
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    if cwd.join("stories").is_dir() {
        // Dev checkout: share the workspace's packs and saves with the TUI.
        return cwd;
    }
    platform_data_dir()
}

fn platform_data_dir() -> PathBuf {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        // The engine's data directory (the mobile runner sets it); the
        // process CWD is `/` there and not writable.
        if let Some(dir) = ENGINE_DATA_DIR.get() {
            return dir.join("data");
        }
        return std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    }
    #[cfg(target_os = "macos")]
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home).join("Library/Application Support/storytui");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join("storytui");
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.is_empty()
        {
            return PathBuf::from(home).join(".local/share/storytui");
        }
    }
    #[cfg(target_os = "windows")]
    if let Ok(appdata) = std::env::var("APPDATA")
        && !appdata.trim().is_empty()
    {
        return PathBuf::from(appdata).join("storytui");
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Where story packs live.
pub fn stories_dir() -> PathBuf {
    data_root().join("stories")
}

/// Where save slots live.
pub fn saves_dir() -> PathBuf {
    data_root().join("saves")
}

/// Where the app settings file lives.
pub fn settings_path() -> PathBuf {
    data_root().join("settings.json")
}

/// Where the library's own organization lives (favorites, folders, tags,
/// sort order): one file beside the settings, separate from the packs.
pub fn library_index_path() -> PathBuf {
    data_root().join("library.json")
}

/// Sign in with ChatGPT files: the host id, the issued client registration
/// and the credentials, all owner-only.
pub fn chatgpt_host_path() -> PathBuf {
    data_root().join("chatgpt").join("chatgpt-host.json")
}

pub fn chatgpt_client_path() -> PathBuf {
    data_root().join("chatgpt").join("chatgpt-client.json")
}

pub fn chatgpt_auth_path() -> PathBuf {
    data_root().join("chatgpt").join("chatgpt-auth.json")
}

/// Extract the bundled starter pack when no copy exists yet.
pub fn ensure_starter_pack() {
    let target = stories_dir().join("rainy-reunion");
    if target.join("story.toml").is_file() {
        return;
    }
    if std::fs::create_dir_all(&target).is_err() {
        return;
    }
    extract_dir(&BUNDLED_PACK, &target);
}

fn extract_dir(dir: &Dir, target: &Path) {
    for file in dir.files() {
        if let Some(parent) = Path::new(file.path()).parent() {
            let _ = std::fs::create_dir_all(target.join(parent));
        }
        let _ = std::fs::write(target.join(file.path()), file.contents());
    }
    for sub in dir.dirs() {
        extract_dir(sub, target);
    }
}

/// The card a pack was imported from (`sources/card.json`), as the importer
/// preserved it: who made the character, its tags and description.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CardSource {
    pub name: String,
    pub creator: Option<String>,
    pub description: Option<String>,
    pub tags: Vec<String>,
}

impl CardSource {
    /// `None` for a native pack (no `sources/card.json`), or an unreadable one.
    pub fn load(pack_root: &Path) -> Option<Self> {
        let path = pack_root.join("sources").join("card.json");
        let bytes = read_capped(&path, MAX_CARD_BYTES)?;
        let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        // Character Card V2/V3 keep the fields under `data`; V1 has them at
        // the top level.
        let data = json.get("data").unwrap_or(&json);
        let string = |key: &str| {
            data.get(key)
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        let tags = data
            .get("tags")
            .and_then(|value| value.as_array())
            .into_iter()
            .flatten()
            .filter_map(|tag| tag.as_str())
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect();
        Some(Self {
            name: string("name").unwrap_or_default(),
            creator: string("creator"),
            description: string("description"),
            tags,
        })
    }
}

/// One selectable character on the library grid: a pack plus what the grid
/// and its details show without loading the pack.
#[derive(Clone, Debug, PartialEq)]
pub struct PackMeta {
    /// Directory name under `stories/` (identity for opening).
    pub dir_name: String,
    /// Resolved absolute path.
    pub path: PathBuf,
    /// Display title from `story.toml`.
    pub title: String,
    /// Language tag from `story.toml`.
    pub language: String,
    /// `story_id` from `story.toml`: the key its saves are filed under.
    pub story_id: String,
    /// Genre tags from `story.toml`.
    pub genres: Vec<String>,
    /// The cover: the first character portrait, else a location image.
    pub cover: Option<PathBuf>,
    pub backdrops: Vec<PathBuf>,
    /// Character portraits under `images/characters/`.
    pub portraits: usize,
    /// Images elsewhere under `images/`.
    pub images: usize,
    /// Alternate greetings (`greetings/*.md`), beyond the card's first.
    pub greetings: usize,
    /// Lorebook entries.
    pub lorebook: usize,
    /// The card it was imported from, for an imported pack.
    pub card: Option<CardSource>,
    /// What the details show and the search finds: the card's description,
    /// else the first character's, else the first paragraph of the world.
    pub description: Option<String>,
}

const MAX_CARD_BYTES: u64 = 8 * 1024 * 1024;

fn read_capped(path: &Path, cap: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(cap).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Scan the stories directory for loadable packs. Broken entries are skipped,
/// never fatal — one bad directory must not take the library down.
pub fn scan_packs() -> Vec<PackMeta> {
    let root = stories_dir();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut packs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().to_string();
        if dir_name.starts_with('.') {
            continue;
        }
        let manifest_path = path.join("story.toml");
        if !manifest_path.is_file() {
            continue;
        }
        let parsed = std::fs::read_to_string(&manifest_path)
            .map_err(|e| e.to_string())
            .and_then(|text| parse_manifest(&text));
        match parsed {
            Ok(manifest) => packs.push(PackMeta {
                dir_name,
                cover: ["images/characters", "images/locations", "images"]
                    .into_iter()
                    .find_map(|folder| image_files(&path.join(folder)).into_iter().next()),
                backdrops: image_files(&path.join("images/locations")),
                portraits: count_files(&path.join("images/characters")),
                images: count_files_recursive(&path.join("images"))
                    .saturating_sub(count_files(&path.join("images/characters"))),
                greetings: count_files(&path.join("greetings")),
                lorebook: count_table_rows(&path.join("lorebook.toml"), "entries"),
                card: CardSource::load(&path),
                description: description_of(&path),
                path,
                title: manifest.title,
                language: manifest.language,
                story_id: manifest.story_id,
                genres: manifest.genres,
            }),
            Err(error) => {
                tracing::warn!(pack = %dir_name, %error, "pack scan skipped a broken pack")
            }
        }
    }
    packs.sort_by(|a, b| a.dir_name.cmp(&b.dir_name));
    packs
}

/// The description a character shows, read without loading the pack.
fn description_of(pack_root: &Path) -> Option<String> {
    let text = |relative: &str| {
        read_capped(&pack_root.join(relative), MAX_CARD_BYTES)
            .and_then(|bytes| String::from_utf8(bytes).ok())
    };
    if let Some(card) = CardSource::load(pack_root)
        && let Some(description) = card.description
    {
        return Some(description);
    }
    if let Some(characters) = text("characters.toml")
        && let Some(description) = crate::store::library::toml_edit::get_string(
            &characters,
            Some("characters"),
            "description_md",
        )
        && !description.trim().is_empty()
    {
        return Some(description);
    }
    text("world.md").and_then(|world| {
        world
            .split("\n\n")
            .map(str::trim)
            .find(|paragraph| !paragraph.is_empty() && !paragraph.starts_with('#'))
            .map(str::to_owned)
    })
}

fn image_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_image(path))
        .collect();
    files.sort();
    files
}

fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" | "bmp"
            )
        })
}

fn count_files(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().is_file())
                .count()
        })
        .unwrap_or(0)
}

fn count_files_recursive(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                count_files_recursive(&path)
            } else {
                usize::from(path.is_file())
            }
        })
        .sum()
}

/// How many rows a `[[name]]` array-of-tables header opens in a TOML file.
fn count_table_rows(path: &Path, name: &str) -> usize {
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0;
    };
    let header = format!("[[{name}]]");
    text.lines().filter(|line| line.trim() == header).count()
}

#[derive(Default, serde::Deserialize)]
struct PackManifest {
    #[serde(default)]
    title: String,
    #[serde(default)]
    language: String,
    #[serde(default)]
    story_id: String,
    #[serde(default)]
    genres: Vec<String>,
}

fn parse_manifest(text: &str) -> Result<PackManifest, String> {
    toml_manifest(text).map_err(|e| format!("story.toml 파싱 실패: {e}"))
}

/// Minimal TOML subset for the top-level `title = "..."`, `language = "..."`,
/// `story_id = "..."` string keys and the `genres = ["...", ...]` array,
/// avoiding a toml dependency in this crate. Unquoted values are taken as
/// they are written, as the schema allows a bare word.
fn toml_manifest(text: &str) -> Result<PackManifest, String> {
    let mut manifest = PackManifest::default();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            break; // only top-level keys
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "title" => manifest.title = unquote(value.trim()),
            "language" => manifest.language = unquote(value.trim()),
            "story_id" => manifest.story_id = unquote(value.trim()),
            "genres" => manifest.genres = quoted_items(value),
            _ => {}
        }
    }
    Ok(manifest)
}

fn unquote(value: &str) -> String {
    value.trim().trim_matches('"').to_string()
}

fn quoted_items(value: &str) -> Vec<String> {
    value
        .split(',')
        .filter_map(|item| {
            let item = item.trim().trim_matches(['[', ']', '"', ' ']);
            (!item.is_empty()).then(|| item.to_owned())
        })
        .collect()
}
