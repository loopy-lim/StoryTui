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

/// One selectable pack on the library screen.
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
            Ok((title, language)) => packs.push(PackMeta {
                dir_name,
                path,
                title,
                language,
            }),
            Err(error) => {
                tracing::warn!(pack = %dir_name, %error, "pack scan skipped a broken pack")
            }
        }
    }
    packs.sort_by(|a, b| a.dir_name.cmp(&b.dir_name));
    packs
}

#[derive(serde::Deserialize)]
struct PackManifest {
    #[serde(default)]
    title: String,
    #[serde(default)]
    language: String,
}

fn parse_manifest(text: &str) -> Result<(String, String), String> {
    let manifest: PackManifest =
        toml_manifest(text).map_err(|e| format!("story.toml 파싱 실패: {e}"))?;
    Ok((manifest.title, manifest.language))
}

/// Minimal TOML subset for `title = "..."` / `language = "..."` top-level
/// string keys, avoiding a toml dependency in this crate.
fn toml_manifest(text: &str) -> Result<PackManifest, String> {
    let mut title = String::new();
    let mut language = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            break; // only top-level keys
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim().trim_matches('"').to_string();
        match key {
            "title" => title = value,
            "language" => language = value,
            _ => {}
        }
    }
    Ok(PackManifest { title, language })
}
