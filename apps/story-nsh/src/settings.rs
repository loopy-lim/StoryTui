//! App settings: which provider plays the story, persisted as JSON in the
//! data root. Changes apply to the current session when it is idle and to
//! every new session.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use story_provider::{
    BuiltinStoryProvider, LlmProvider, OpenAiCompatibleProvider, ProviderConfig,
    builtin_provider_config, is_builtin_config,
};

use crate::dirs;

/// The temperature presets offered in settings (the value is stored, the
/// label is derived).
pub const TEMPERATURE_PRESETS: [(&str, f32, &str); 3] = [
    ("0.4", 0.4, "담백한 문체"),
    ("0.8", 0.8, "기본"),
    ("1.1", 1.1, "다채로운 문체"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pipeline {
    #[default]
    Single,
    DirectorWriter,
    Translate,
}

impl Pipeline {
    pub fn configure(self, engine: &mut story_core::engine::EngineState) {
        use story_core::engine::NarrationLanguage;
        engine.use_director_writer = self == Self::DirectorWriter;
        engine.narration_language = if self == Self::Translate {
            NarrationLanguage::EnTranslate
        } else {
            NarrationLanguage::Ko
        };
    }
}

/// Provider selection plus the sampling preset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// `"builtin"` (offline built-in engine) or `"server"` (OpenAI-compatible).
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub pipeline: Pipeline,
    /// Base URL of the OpenAI-compatible server (server mode only).
    #[serde(default)]
    pub base_url: String,
    /// Model id (server mode only).
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub models: story_runtime::StageModels,
    /// Sampling temperature (see [`TEMPERATURE_PRESETS`]).
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    /// A hardware keyboard is attached: Android then never raises the IME,
    /// so the app must not pad for (or dismiss) a software keyboard.
    #[serde(default)]
    pub hardware_keyboard: bool,
    #[serde(default)]
    pub reading: ReadingMode,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingMode {
    #[default]
    Reader,
    Chat,
    VisualNovel,
}

impl Settings {
    pub fn active_models(&self) -> story_runtime::StageModels {
        if self.mode == "server" {
            self.models.clone()
        } else {
            Default::default()
        }
    }

    pub fn active_pipeline(&self) -> Pipeline {
        if self.mode != "server" && self.pipeline == Pipeline::Translate {
            Pipeline::Single
        } else {
            self.pipeline
        }
    }
}

fn default_mode() -> String {
    "builtin".to_string()
}

fn default_temperature() -> f32 {
    0.8
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: default_mode(),
            pipeline: Pipeline::Single,
            base_url: default_base_url(),
            model: String::new(),
            models: story_runtime::StageModels::default(),
            temperature: default_temperature(),
            hardware_keyboard: false,
            reading: ReadingMode::Reader,
        }
    }
}

fn default_base_url() -> String {
    builtin_base_url()
}

/// The base URL presets offered in settings.
pub fn builtin_base_url() -> String {
    "http://127.0.0.1:8080".to_string()
}

static LOADED: OnceLock<Settings> = OnceLock::new();

/// Load settings from disk once per process (defaults when absent/broken).
pub fn load_or_default() -> Settings {
    LOADED
        .get_or_init(|| read_settings().unwrap_or_default())
        .clone()
}

fn read_settings() -> Option<Settings> {
    let path = dirs::settings_path();
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(settings) => Some(settings),
        Err(error) => {
            tracing::warn!(%error, "settings file ignored");
            None
        }
    }
}

/// Persist settings to disk.
pub fn save(settings: &Settings) -> Result<(), String> {
    let path = dirs::settings_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("설정 디렉터리를 만들지 못했습니다: {e}"))?;
    }
    let text = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("설정을 직렬화하지 못했습니다: {e}"))?;
    story_persistence::atomic_write::atomic_write_json(&path, text.as_bytes(), 0)
        .map_err(|e| format!("설정을 저장하지 못했습니다: {e}"))
}

/// Resolve settings into a ready [`ProviderConfig`].
pub fn provider_config(settings: &Settings) -> ProviderConfig {
    if settings.mode == "builtin" {
        let mut config = builtin_provider_config();
        config.temperature = settings.temperature;
        config
    } else {
        ProviderConfig {
            name: "server".to_string(),
            base_url: if settings.base_url.trim().is_empty() {
                builtin_base_url()
            } else {
                settings.base_url.trim().to_string()
            },
            model: settings.model.trim().to_string(),
            translation_model: Some(settings.models.translator.trim().to_owned())
                .filter(|name| !name.is_empty()),
            temperature: settings.temperature,
            ..ProviderConfig::default()
        }
    }
}

/// Build the provider the session will call.
pub fn build_provider(config: &ProviderConfig) -> Result<std::sync::Arc<dyn LlmProvider>, String> {
    if is_builtin_config(config) {
        Ok(std::sync::Arc::new(BuiltinStoryProvider::new(
            config.clone(),
        )))
    } else {
        OpenAiCompatibleProvider::new(config.clone())
            .map(|provider| std::sync::Arc::new(provider) as std::sync::Arc<dyn LlmProvider>)
            .map_err(|e| e.to_string())
    }
}
