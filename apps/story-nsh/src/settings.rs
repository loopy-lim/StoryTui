//! App settings: which provider plays the story, persisted as JSON in the
//! data root. Changes apply to the current session when it is idle and to
//! every new session.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use story_provider::{
    AntigravityConfig, AntigravityProvider, BuiltinStoryProvider, LlmProvider,
    OpenAiCompatibleProvider, ProviderConfig, ResponsesApiProvider, ResponsesConfig,
    builtin_provider_config, is_builtin_config,
};

use crate::dirs;

/// The public Responses API root the ChatGPT plan-usage route is served from.
pub const CHATGPT_API_BASE_URL: &str = "https://api.openai.com/v1";
/// The engine modes offered in settings.
pub const MODES: [(&str, &str); 4] = [
    ("builtin", "오프라인 내장 엔진"),
    ("server", "OpenAI 호환 서버"),
    ("chatgpt", "ChatGPT 구독"),
    ("antigravity", "Antigravity CLI · 데스크톱"),
];

/// Ready-made server addresses for the OpenAI-compatible mode.
pub fn server_presets() -> [(&'static str, &'static str); 5] {
    [
        ("https://api.openai.com/v1", "OpenAI"),
        ("https://api.z.ai/api/paas/v4", "Z.ai GLM"),
        ("http://127.0.0.1:11434/v1", "Ollama"),
        ("http://127.0.0.1:1234/v1", "LM Studio"),
        ("https://openrouter.ai/api/v1", "OpenRouter"),
    ]
}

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

#[derive(Clone, Default, PartialEq)]
pub struct ApiKey(pub String);

impl std::fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sampling {
    pub top_p: f32,
    pub max_tokens: u32,
    pub stream: bool,
}

impl Default for Sampling {
    fn default() -> Self {
        let config = ProviderConfig::default();
        Self {
            top_p: config.top_p,
            max_tokens: config.max_tokens,
            stream: config.stream_turns,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelProfile {
    pub name: String,
    mode: String,
    base_url: String,
    model: String,
    auxiliary_url: String,
    auxiliary_model: String,
    #[serde(default)]
    chatgpt_model: String,
    #[serde(default)]
    antigravity_model: String,
    models: story_runtime::StageModels,
    pipeline: Pipeline,
    temperature: f32,
    sampling: Sampling,
    images: crate::images::ImageSettings,
}

pub fn valid_endpoint(value: &str) -> bool {
    url::Url::parse(value).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

pub fn permits_api_key(endpoint: &str) -> bool {
    url::Url::parse(endpoint).is_ok_and(|url| {
        url.scheme() == "https"
            || match url.host() {
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                Some(url::Host::Domain(name)) => name == "localhost",
                None => false,
            }
    })
}

/// Provider selection plus the sampling preset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub extensions: crate::extensions::Extensions,
    /// `builtin` (offline engine), `server` (OpenAI-compatible), `chatgpt`
    /// (Sign in with ChatGPT → Responses API) or `antigravity` (headless CLI).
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
    pub auxiliary_model: String,
    #[serde(default)]
    pub auxiliary_url: String,
    /// Responses API model slug for `chatgpt` mode.
    #[serde(default)]
    pub chatgpt_model: String,
    /// `agy models` slug for `antigravity` mode.
    #[serde(default)]
    pub antigravity_model: String,
    #[serde(default)]
    pub images: crate::images::ImageSettings,
    #[serde(default)]
    pub profiles: Vec<ModelProfile>,
    #[serde(skip)]
    pub main_key: ApiKey,
    #[serde(skip)]
    pub auxiliary_key: ApiKey,
    #[serde(skip)]
    pub image_key: ApiKey,
    #[serde(default)]
    pub manual_images: bool,
    #[serde(default)]
    pub models: story_runtime::StageModels,
    /// Sampling temperature (see [`TEMPERATURE_PRESETS`]).
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    #[serde(default)]
    pub sampling: Sampling,
    /// A hardware keyboard is attached: Android then never raises the IME,
    /// so the app must not pad for (or dismiss) a software keyboard.
    #[serde(default)]
    pub hardware_keyboard: bool,
    #[serde(default)]
    pub reading: ReadingMode,
    #[serde(default)]
    pub layouts: std::collections::BTreeMap<String, Layout>,
    #[serde(default)]
    pub chose_layout: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub mode: ReadingMode,
    pub size: i8,
    pub leading: i8,
    pub font: i8,
    pub light: i8,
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
    pub fn validate_transfer(&self) -> Result<(), &'static str> {
        self.extensions.validate()?;
        let mut current = self.clone();
        if self.profiles.len() > 32 {
            return Err("모델 프리셋이 32개를 초과했어요.");
        }
        for profile in std::iter::once(None).chain(self.profiles.iter().map(Some)) {
            if let Some(profile) = profile {
                current.load_profile(profile);
            }
            if !MODES.iter().any(|(id, _)| *id == current.mode)
                || [
                    &current.base_url,
                    &current.auxiliary_url,
                    &current.images.base_url,
                ]
                .into_iter()
                .any(|url| !url.is_empty() && !valid_endpoint(url))
                || !(0.0..=2.0).contains(&current.temperature)
                || !(0.0..=1.0).contains(&current.sampling.top_p)
                || !(1..=131072).contains(&current.sampling.max_tokens)
            {
                return Err("복원할 서버 주소 또는 샘플링 설정을 확인하세요.");
            }
        }
        Ok(())
    }

    pub fn save_profile(&mut self, name: &str) -> Result<(), &'static str> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 60 {
            return Err("프리셋 이름을 1~60자로 입력하세요.");
        }
        if self.profiles.iter().any(|p| p.name == name) {
            return Err("같은 이름이 있어요. 다른 이름을 입력하세요.");
        }
        if self.profiles.len() >= 32 {
            return Err("프리셋은 32개까지 저장할 수 있어요.");
        }
        self.profiles.push(ModelProfile {
            name: name.into(),
            mode: self.mode.clone(),
            base_url: self.base_url.clone(),
            model: self.model.clone(),
            auxiliary_url: self.auxiliary_url.clone(),
            auxiliary_model: self.auxiliary_model.clone(),
            chatgpt_model: self.chatgpt_model.clone(),
            antigravity_model: self.antigravity_model.clone(),
            models: self.models.clone(),
            pipeline: self.pipeline,
            temperature: self.temperature,
            sampling: self.sampling,
            images: self.images.clone(),
        });
        Ok(())
    }

    pub fn load_profile(&mut self, profile: &ModelProfile) {
        self.mode = profile.mode.clone();
        self.base_url = profile.base_url.clone();
        self.model = profile.model.clone();
        self.auxiliary_url = profile.auxiliary_url.clone();
        self.auxiliary_model = profile.auxiliary_model.clone();
        self.chatgpt_model = profile.chatgpt_model.clone();
        self.antigravity_model = profile.antigravity_model.clone();
        self.models = profile.models.clone();
        self.pipeline = profile.pipeline;
        self.temperature = profile.temperature;
        self.sampling = profile.sampling;
        self.images = profile.images.clone();
    }

    /// The model the main writer uses in the active mode.
    pub fn engine_model(&self) -> String {
        match self.mode.as_str() {
            "chatgpt" => self.chatgpt_model.trim().to_owned(),
            "antigravity" => self.antigravity_model.trim().to_owned(),
            _ => self.model.trim().to_owned(),
        }
    }

    pub fn active_models(&self) -> story_runtime::StageModels {
        let supporting = match self.mode.as_str() {
            "server" => self.auxiliary_model.trim().to_owned(),
            // Subscription routes serve every role from the same account.
            "chatgpt" | "antigravity" => self.engine_model(),
            _ => return Default::default(),
        };
        let mut models = self.models.clone();
        for role in [
            &mut models.director,
            &mut models.choice,
            &mut models.translator,
        ] {
            if role.trim().is_empty() {
                *role = supporting.clone();
            }
        }
        models
    }

    pub fn active_pipeline(&self) -> Pipeline {
        if self.mode != "server" && self.pipeline == Pipeline::Translate {
            Pipeline::Single
        } else {
            self.pipeline
        }
    }
}

#[test]
fn subscription_modes_serve_every_role_from_one_model() {
    let mut settings: Settings = serde_json::from_str(
        r#"{"mode":"chatgpt","chatgpt_model":"gpt-x","auxiliary_model":"helper"}"#,
    )
    .unwrap();
    let roles = settings.active_models();
    assert_eq!(roles.director, "gpt-x");
    assert_eq!(roles.choice, "gpt-x");
    assert_eq!(roles.translator, "gpt-x");
    let config = provider_config(&settings);
    assert_eq!(config.name, "chatgpt");
    assert_eq!(config.base_url, CHATGPT_API_BASE_URL);
    assert_eq!(config.model, "gpt-x");
    assert_eq!(config.translation_model.as_deref(), Some("gpt-x"));
    settings.mode = "antigravity".into();
    settings.antigravity_model = "gemini-4-hydrogen-high".into();
    assert_eq!(settings.engine_model(), "gemini-4-hydrogen-high");
    assert_eq!(
        settings.active_models().translator,
        "gemini-4-hydrogen-high"
    );
    settings.mode = "builtin".into();
    assert_eq!(
        settings.active_models(),
        story_runtime::StageModels::default()
    );
    assert!(settings.validate_transfer().is_ok());
    settings.mode = "unknown".into();
    assert!(settings.validate_transfer().is_err());
    let old: Settings = serde_json::from_str(r#"{"mode":"server","profiles":[{"name":"p","mode":"server","base_url":"https://x/v1","model":"m","auxiliary_url":"","auxiliary_model":"","models":{"director":"","writer":"","choice":"","translator":""},"pipeline":"single","temperature":0.8,"sampling":{"top_p":0.9,"max_tokens":10,"stream":true},"images":{"webui":false,"base_url":"","model":"","size":""}}]}"#).unwrap();
    assert!(
        old.validate_transfer().is_ok(),
        "profiles saved before the new fields still load"
    );
}

#[test]
fn auxiliary_model_fills_only_unassigned_supporting_roles() {
    let mut settings: Settings =
        serde_json::from_str(r#"{"mode":"server","model":"main"}"#).unwrap();
    assert_eq!(
        settings.active_models(),
        story_runtime::StageModels::default()
    );
    assert!(!settings.manual_images);
    settings.auxiliary_model = " helper ".into();
    settings.models.director = "planner".into();
    let roles = settings.active_models();
    assert_eq!(roles.director, "planner");
    assert_eq!(roles.choice, "helper");
    assert!(roles.writer.is_empty());
    let config = provider_config(&settings);
    assert_eq!(config.model, "main");
    assert_eq!(config.translation_model.as_deref(), Some("helper"));
    settings.models.translator = "translator".into();
    assert_eq!(
        provider_config(&settings).translation_model.as_deref(),
        Some("translator")
    );
    settings.mode = "builtin".into();
    assert_eq!(
        settings.active_models(),
        story_runtime::StageModels::default()
    );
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
            extensions: Default::default(),
            mode: default_mode(),
            pipeline: Pipeline::Single,
            base_url: default_base_url(),
            model: String::new(),
            auxiliary_model: String::new(),
            auxiliary_url: String::new(),
            chatgpt_model: String::new(),
            antigravity_model: String::new(),
            images: Default::default(),
            profiles: Vec::new(),
            main_key: Default::default(),
            auxiliary_key: Default::default(),
            image_key: Default::default(),
            manual_images: false,
            models: story_runtime::StageModels::default(),
            temperature: default_temperature(),
            sampling: Sampling::default(),
            hardware_keyboard: false,
            reading: ReadingMode::Reader,
            layouts: Default::default(),
            chose_layout: false,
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

/// Resolve settings into the sampling/transport view of the active engine.
/// For the subscription routes this only carries the model and the sampling
/// fields the session stores; their providers take their own configs.
pub fn provider_config(settings: &Settings) -> ProviderConfig {
    if settings.mode == "builtin" {
        let mut config = builtin_provider_config();
        config.temperature = settings.temperature;
        config
    } else if matches!(settings.mode.as_str(), "chatgpt" | "antigravity") {
        ProviderConfig {
            name: settings.mode.clone(),
            base_url: if settings.mode == "chatgpt" {
                CHATGPT_API_BASE_URL.to_string()
            } else {
                builtin_base_url()
            },
            model: settings.engine_model(),
            translation_model: Some(settings.active_models().translator)
                .filter(|model| !model.is_empty()),
            temperature: settings.temperature,
            top_p: settings.sampling.top_p,
            max_tokens: settings.sampling.max_tokens,
            stream_turns: settings.sampling.stream,
            ..ProviderConfig::default()
        }
    } else {
        ProviderConfig {
            name: "server".to_string(),
            base_url: if settings.base_url.trim().is_empty() {
                builtin_base_url()
            } else {
                settings.base_url.trim().to_string()
            },
            api_key: Some(settings.main_key.0.trim().to_owned()).filter(|s| !s.is_empty()),
            model: settings.model.trim().to_string(),
            translation_model: Some(settings.active_models().translator.trim().to_owned())
                .filter(|name| !name.is_empty()),
            temperature: settings.temperature,
            top_p: settings.sampling.top_p,
            max_tokens: settings.sampling.max_tokens,
            stream_turns: settings.sampling.stream,
            ..ProviderConfig::default()
        }
    }
}

pub fn auxiliary_config(settings: &Settings) -> ProviderConfig {
    let mut config = provider_config(settings);
    if settings.mode == "server" && !settings.auxiliary_url.trim().is_empty() {
        config.base_url = settings.auxiliary_url.trim().to_owned();
        config.api_key = Some(settings.auxiliary_key.0.trim().to_owned()).filter(|s| !s.is_empty());
    }
    if !settings.auxiliary_model.trim().is_empty() {
        config.model = settings.auxiliary_model.trim().to_owned();
    }
    config
}

pub fn build_auxiliary(
    settings: &Settings,
) -> Result<Option<std::sync::Arc<dyn LlmProvider>>, String> {
    (settings.mode == "server" && !settings.auxiliary_url.trim().is_empty())
        .then(|| build_provider(&auxiliary_config(settings)))
        .transpose()
}

/// Build the provider for whatever engine mode the settings select.
pub fn build_engine(settings: &Settings) -> Result<std::sync::Arc<dyn LlmProvider>, String> {
    match settings.mode.as_str() {
        "chatgpt" => {
            let credentials = crate::chatgpt::credentials().ok_or_else(|| {
                "ChatGPT에 로그인하지 않았어요. 설정에서 'ChatGPT로 계속하기'를 눌러주세요."
                    .to_owned()
            })?;
            if !credentials.sharing_enabled() {
                return Err(
                    "ChatGPT 플랜 사용이 꺼져 있어요. ChatGPT 설정의 사용량에서 이 앱의 플랜 사용을 허용하세요.".into(),
                );
            }
            if settings.chatgpt_model.trim().is_empty() {
                return Err(
                    "ChatGPT 모델을 선택하세요. 모델 목록을 불러온 뒤 하나 고르세요.".into(),
                );
            }
            let config = ResponsesConfig {
                base_url: CHATGPT_API_BASE_URL.to_string(),
                model: settings.chatgpt_model.trim().to_owned(),
                translation_model: translation_model(settings),
                ..ResponsesConfig::default()
            };
            ResponsesApiProvider::new(
                config,
                std::sync::Arc::new(crate::chatgpt::shared_token_source(credentials)),
            )
            .map(|provider| std::sync::Arc::new(provider) as std::sync::Arc<dyn LlmProvider>)
            .map_err(|e| e.to_string())
        }
        "antigravity" => {
            if settings.antigravity_model.trim().is_empty() {
                return Err(
                    "Antigravity 모델을 선택하세요. 모델 목록을 불러온 뒤 하나 고르세요.".into(),
                );
            }
            AntigravityProvider::new(AntigravityConfig {
                model: settings.antigravity_model.trim().to_owned(),
                translation_model: translation_model(settings),
                ..AntigravityConfig::default()
            })
            .map(|provider| std::sync::Arc::new(provider) as std::sync::Arc<dyn LlmProvider>)
            .map_err(|e| e.to_string())
        }
        _ => build_provider(&provider_config(settings)),
    }
}

type ModelListing =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<String>, String>> + Send>>;

/// Lists the models `engine` can serve, before any is selected. The engine
/// comes from the screen, which may differ from the saved settings.
pub fn list_models(settings: &Settings, engine: &str) -> Result<ModelListing, String> {
    if !MODES.iter().any(|(id, _)| *id == engine) {
        return Err("알 수 없는 엔진이에요.".into());
    }
    let mut draft = settings.clone();
    draft.mode = engine.to_owned();
    if engine == "antigravity" {
        let program = AntigravityConfig::default().program;
        return Ok(Box::pin(async move {
            story_provider::antigravity_models(program)
                .await
                .map_err(|e| antigravity_hint(e.to_string()))
        }));
    }
    let provider = if engine == "chatgpt" {
        let credentials = crate::chatgpt::credentials().ok_or_else(|| {
            "ChatGPT에 로그인하지 않았어요. 설정에서 'ChatGPT로 계속하기'를 눌러주세요.".to_owned()
        })?;
        ResponsesApiProvider::new(
            ResponsesConfig::default(),
            std::sync::Arc::new(crate::chatgpt::shared_token_source(credentials)),
        )
        .map(|provider| std::sync::Arc::new(provider) as std::sync::Arc<dyn LlmProvider>)
        .map_err(|e| e.to_string())?
    } else {
        build_provider(&provider_config(&draft))?
    };
    Ok(Box::pin(async move {
        provider.list_models().await.map_err(|e| e.to_string())
    }))
}

/// The CLI is desktop-only; say so instead of showing a spawn failure.
fn antigravity_hint(error: String) -> String {
    if error.contains("failed to spawn") {
        "이 기기에서 `agy` CLI를 찾지 못했어요. Antigravity 엔진은 CLI가 설치된 데스크톱에서만 작동해요.".into()
    } else if error.contains("auth") {
        "Antigravity CLI에 로그인하지 않았어요. 터미널에서 `agy`를 실행해 로그인하세요.".into()
    } else {
        error
    }
}

fn translation_model(settings: &Settings) -> Option<String> {
    Some(settings.active_models().translator).filter(|model| !model.is_empty())
}

/// Build the provider the session will call.
pub fn build_provider(config: &ProviderConfig) -> Result<std::sync::Arc<dyn LlmProvider>, String> {
    if is_builtin_config(config) {
        Ok(std::sync::Arc::new(BuiltinStoryProvider::new(
            config.clone(),
        )))
    } else {
        if !valid_endpoint(&config.base_url) {
            return Err("서버 주소는 인증 정보나 쿼리가 없는 HTTP(S) 주소여야 해요.".into());
        }
        if config.api_key.is_some() && !permits_api_key(&config.base_url) {
            return Err("원격 서버에 API 키를 보낼 때는 HTTPS 주소를 사용하세요.".into());
        }
        OpenAiCompatibleProvider::new(config.clone())
            .map(|provider| std::sync::Arc::new(provider) as std::sync::Arc<dyn LlmProvider>)
            .map_err(|e| e.to_string())
    }
}
