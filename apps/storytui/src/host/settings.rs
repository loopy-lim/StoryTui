//! Host-owned provider settings operations: safe UI projection, model
//! discovery, and persistence of player-selected model overrides.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use story_model::{ProviderError, ProviderHealth, StoryPack};
use story_provider::{
    BUILTIN_PROVIDER_ID, BuiltinStoryProvider, LlmProvider, OpenAiCompatibleProvider,
    ProviderConfig, builtin_provider_config, is_builtin_config,
};
use story_tts::{TtsService, TtsStatus};
use story_tui::App;

use storytui::config::{
    PlayerProfile, RuntimeConfig, SamplingStyle, StageModels, UserSettings,
    effective_player_profile, resolve_sampling, sampling_style_label, save_user_settings,
};
use storytui::diagnostic::provider_config_safe_with_models;

/// Build either the offline built-in story engine or the HTTP client
/// matching `config`.
pub fn build_provider(config: &ProviderConfig) -> Result<Arc<dyn LlmProvider>, ProviderError> {
    if is_builtin_config(config) {
        Ok(Arc::new(BuiltinStoryProvider::new(config.clone())))
    } else {
        Ok(Arc::new(OpenAiCompatibleProvider::new(config.clone())?))
    }
}

/// Full provider roster shown in the Settings picker: configured profiles plus
/// the always-available built-in offline engine (if not already listed).
pub fn effective_provider_roster(providers: &[ProviderConfig]) -> Vec<ProviderConfig> {
    let mut roster = providers.to_vec();
    if !roster
        .iter()
        .any(|entry| entry.name == BUILTIN_PROVIDER_ID || is_builtin_config(entry))
    {
        roster.push(builtin_provider_config());
    }
    roster
}

/// Format a provider roster for `App::set_providers`.
pub fn provider_roster_labels(providers: &[ProviderConfig]) -> Vec<(String, String)> {
    providers
        .iter()
        .map(|entry| (entry.name.clone(), entry.base_url.clone()))
        .collect()
}

#[allow(clippy::too_many_arguments)] // the projection stays explicit at the host boundary
pub fn refresh_view(
    app: &mut App,
    provider_config: &ProviderConfig,
    health: ProviderHealth,
    director_model: Option<String>,
    choice_model: Option<String>,
    writer_model: Option<String>,
    tts: &TtsStatus,
    images_enabled: bool,
    image_backend: Option<String>,
    use_director_writer: bool,
    stream_turns: bool,
    stream_supported: bool,
    expressions_enabled: bool,
    user_settings: &UserSettings,
    base_player: &PlayerProfile,
) {
    let effective = effective_player_profile(user_settings, base_player);
    app.set_settings(
        provider_config_safe_with_models(
            provider_config,
            director_model,
            choice_model,
            writer_model,
        ),
        health,
        provider_config.temperature,
        provider_config.top_p,
        provider_config.top_k,
        provider_config.max_tokens,
        storytui_tts_display(tts),
        images_enabled,
        image_backend,
        use_director_writer,
        stream_turns,
        stream_supported,
        expressions_enabled,
        sampling_style_label(user_settings.sampling_style()),
        persona_status_label(&effective),
        effective.name.unwrap_or_default(),
        effective.persona.unwrap_or_default(),
    );
}

/// Persona status row: the player's name when set, `설정됨` for a
/// text-only persona, `없음` when both fields are off.
pub fn persona_status_label(profile: &PlayerProfile) -> String {
    let name = profile
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let persona = profile
        .persona
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    match (name, persona) {
        (Some(name), _) => name.to_string(),
        (None, Some(_)) => "설정됨".to_string(),
        (None, None) => "없음".to_string(),
    }
}

/// Marker heading of the injected player-identity section. The app-name
/// suffix keeps the strip match away from anything an imported card might
/// coincidentally carry — only a section this code wrote can match.
const PLAYER_PROFILE_SECTION: &str = "\n\n# Player profile (StoryTUI)\n";

/// Idempotently set (or clear) the pack's `# Player profile` section: the
/// previous section is truncated off before the new one is appended, so
/// repeated application across edits, pack switches, and new games never
/// duplicates. An identity with neither field set leaves no section at all.
pub fn set_player_profile_section(system: &mut String, profile: &PlayerProfile) {
    if let Some(index) = system.find(PLAYER_PROFILE_SECTION) {
        system.truncate(index);
    }
    let name = profile
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let persona = profile
        .persona
        .as_deref()
        .map(str::trim)
        .filter(|persona| !persona.is_empty());
    if name.is_none() && persona.is_none() {
        return;
    }
    system.push_str(PLAYER_PROFILE_SECTION);
    if let Some(name) = name {
        system.push_str(&format!(
            "플레이어의 이름은 `{name}`이다. 다른 이름이나 '이름 씨' 같은 임시 호칭을 만들지 말고, 필요한 호칭에는 `{name} 씨`를 사용한다.\n"
        ));
    }
    if let Some(persona) = persona {
        system.push_str(&format!(
            "플레이어 페르소나: {persona}\n플레이어가 직접 입력하지 않은 행동·감정은 이 페르소나만으로 확정하지 않는다.\n"
        ));
    }
}

/// Marker heading of the injected author's note section. Same app-specific
/// suffix discipline as [`PLAYER_PROFILE_SECTION`] — only a section this
/// code wrote can match.
const AUTHOR_NOTE_SECTION: &str = "\n\n# Author's note (StoryTUI)\n";

/// Rewrite BOTH host-owned prompt overlays — the player identity and the
/// author's note — idempotently: everything from the earliest marker onward
/// is truncated, then the profile and note sections are re-appended in a
/// fixed order. Repeated application across persona edits, note edits, pack
/// loads, pack switches, and new games therefore never duplicates, drops, or
/// reorders the other's section.
pub fn apply_prompt_overlays(system: &mut String, profile: &PlayerProfile, note: Option<&str>) {
    let cut = system
        .find(PLAYER_PROFILE_SECTION)
        .into_iter()
        .chain(system.find(AUTHOR_NOTE_SECTION))
        .min();
    if let Some(index) = cut {
        system.truncate(index);
    }
    set_player_profile_section(system, profile);
    if let Some(note) = note.map(str::trim).filter(|note| !note.is_empty()) {
        system.push_str(AUTHOR_NOTE_SECTION);
        system.push_str(note);
        system.push('\n');
    }
}

/// Activate an edited author's note: persist it and rewrite the pack's
/// overlay sections (idempotent — the next turn builds its prompt from the
/// pack). Returns the trimmed effective text so the UI can re-prefill the
/// modal; an empty string means the note is off.
pub fn activate_author_note(
    note: String,
    pack: &mut StoryPack,
    user_settings: &mut UserSettings,
    base_player: &PlayerProfile,
    config: &RuntimeConfig,
) -> Result<String, String> {
    user_settings.author_note = Some(note);
    save_user_settings(&config.save_dir, user_settings)?;
    let effective = user_settings
        .effective_author_note()
        .unwrap_or_default()
        .to_string();
    let profile = effective_player_profile(user_settings, base_player);
    apply_prompt_overlays(
        &mut pack.prompts.system,
        &profile,
        user_settings.effective_author_note(),
    );
    Ok(effective)
}

/// Map the service status onto the UI's plain display type.
fn storytui_tts_display(tts: &TtsStatus) -> story_tui::app::TtsDisplay {
    story_tui::app::TtsDisplay {
        enabled: tts.enabled,
        backend: tts.backend.as_str().to_string(),
        voice: tts.voice.clone(),
    }
}

pub async fn refresh_model_list(
    app: &mut App,
    provider: &dyn LlmProvider,
    provider_config: &ProviderConfig,
    preserve_selection: bool,
) {
    match provider.list_models().await {
        Ok(models) => {
            if preserve_selection {
                app.refresh_models(models, &provider_config.model);
            } else {
                app.set_models(models, &provider_config.model);
            }
        }
        Err(error) => {
            tracing::warn!(%error, "provider model list could not be refreshed");
            // Some compatible servers expose chat completions but not
            // `/v1/models`; retain the known configured model in that case.
            if preserve_selection {
                app.refresh_models(vec![provider_config.model.clone()], &provider_config.model);
            } else {
                app.set_models(vec![provider_config.model.clone()], &provider_config.model);
            }
        }
    }
}

/// Select an advertised model without treating a stale persisted value as a
/// server capability. Prefer the current model, then the checked-in profile
/// fallback, then the first stable server-advertised id.
pub fn reconcile_active_model(
    current: &str,
    fallback: &str,
    advertised: &[String],
) -> Option<String> {
    if advertised.iter().any(|model| model == current) {
        return Some(current.to_string());
    }
    if advertised.iter().any(|model| model == fallback) {
        return Some(fallback.to_string());
    }
    advertised.first().cloned()
}

/// Common local OpenAI-compatible endpoints probed when the configured
/// endpoint does not answer. Includes standard local LLM router/server ports
/// so local setups connect automatically without manual config edits.
pub const AUTO_SETUP_CANDIDATE_BASE_URLS: &[&str] = &[
    "http://127.0.0.1:8079",
    "http://127.0.0.1:8080",
    "http://127.0.0.1:8000",
    "http://127.0.0.1:8081",
    "http://127.0.0.1:1234",
    "http://127.0.0.1:11434",
];

/// Model ids containing these markers cannot drive story generation —
/// embedding, reranking, and audio endpoints also advertise themselves via
/// `/v1/models`, so auto-setup must never pick one.
const NON_CHAT_MODEL_MARKERS: &[&str] =
    &["embed", "rerank", "whisper", "tts", "clip", "moderation"];

/// Drop advertised ids that cannot serve chat completions.
pub fn filter_chat_models(advertised: &[String]) -> Vec<String> {
    advertised
        .iter()
        .filter(|model| {
            let lower = model.to_lowercase();
            !NON_CHAT_MODEL_MARKERS
                .iter()
                .any(|marker| lower.contains(marker))
        })
        .cloned()
        .collect()
}

/// Pick the model auto-setup should activate: the current model, then the
/// profile fallback, then the first advertised chat model — the same chain
/// as `reconcile_active_model`, just with non-chat ids filtered out first.
pub fn pick_auto_model(current: &str, fallback: &str, advertised: &[String]) -> Option<String> {
    reconcile_active_model(current, fallback, &filter_chat_models(advertised))
}

/// Candidate endpoints for auto-setup: the configured URL first, then the
/// common local ports, deduplicated in order.
pub fn probe_candidates(configured_base_url: &str) -> Vec<String> {
    let mut candidates: Vec<String> = Vec::with_capacity(AUTO_SETUP_CANDIDATE_BASE_URLS.len() + 1);
    let configured = configured_base_url.trim().trim_end_matches('/');
    if !configured.is_empty() && !configured.starts_with("builtin://") {
        candidates.push(configured.to_string());
    }
    for candidate in AUTO_SETUP_CANDIDATE_BASE_URLS {
        if !candidates.iter().any(|existing| existing == candidate) {
            candidates.push((*candidate).to_string());
        }
    }
    candidates
}

/// Returns `false` when a profile requires an env var API key that is unset or empty.
fn provider_has_credentials(config: &ProviderConfig) -> bool {
    if config.api_key.is_some() {
        return true;
    }
    match &config.api_key_env {
        Some(var) => std::env::var(var).is_ok_and(|value| !value.trim().is_empty()),
        None => true,
    }
}

/// Result of the first-run server discovery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscoveryOutcome {
    /// A server answered and a chat model was auto-selected. The URL is
    /// session-only (never persisted — the user-settings policy keeps
    /// endpoints out); the model is persisted by the caller.
    Connected { base_url: String, model: String },
    /// A server answered but exposes no usable chat model.
    NoChatModel,
    /// No candidate endpoint answered.
    NoServer,
}

/// Full outcome of scanning configured HTTP profiles and common local ports.
#[derive(Clone, Debug, PartialEq)]
pub enum HttpDiscoveryResult {
    /// Found a live OpenAI-compatible server with an active chat model.
    Connected {
        config: Box<ProviderConfig>,
        advertised: Vec<String>,
    },
    /// At least one server answered `/v1/models` without a usable chat model.
    NoChatModel,
    /// No configured profile or local port answered.
    NoServer,
}

async fn probe_http_profile(
    profile: &ProviderConfig,
    fallback_model: &str,
) -> Result<(ProviderConfig, Vec<String>), DiscoveryOutcome> {
    if is_builtin_config(profile) || !provider_has_credentials(profile) {
        return Err(DiscoveryOutcome::NoServer);
    }
    let mut candidate = profile.clone();
    candidate.connect_timeout_ms = 1_000;
    candidate.max_retries = 0;
    let provider = match OpenAiCompatibleProvider::new(candidate.clone()) {
        Ok(provider) => provider,
        Err(error) => {
            tracing::debug!(%error, profile = %profile.name, "probe provider build failed");
            return Err(DiscoveryOutcome::NoServer);
        }
    };
    match provider.list_models().await {
        Ok(advertised) if !advertised.is_empty() => {
            if let Some(model) = pick_auto_model(&profile.model, fallback_model, &advertised) {
                let mut resolved = profile.clone();
                resolved.model = model;
                return Ok((resolved, advertised));
            }
            Err(DiscoveryOutcome::NoChatModel)
        }
        Ok(_) => {
            if !profile.model.trim().is_empty()
                && provider.health().await == Ok(ProviderHealth::Ready)
            {
                return Ok((profile.clone(), Vec::new()));
            }
            Err(DiscoveryOutcome::NoChatModel)
        }
        Err(error) => {
            tracing::debug!(%error, base_url = %profile.base_url, "HTTP models probe failed");
            if !profile.model.trim().is_empty()
                && provider.health().await == Ok(ProviderHealth::Ready)
            {
                return Ok((profile.clone(), Vec::new()));
            }
            Err(DiscoveryOutcome::NoServer)
        }
    }
}

/// Scan the preferred HTTP profile first, then any configured `[[providers]]`
/// entries, then common local ports (`8079`, `8080`, `8000`, `8081`, `1234`,
/// `11434`), returning the first live chat provider.
pub async fn discover_best_http_provider(
    preferred: &ProviderConfig,
    profiles: &[ProviderConfig],
    fallback_model: &str,
) -> HttpDiscoveryResult {
    let mut remembered = HttpDiscoveryResult::NoServer;
    let mut visited: Vec<(String, Option<String>, Option<String>)> = Vec::new();

    let key_for = |cfg: &ProviderConfig| {
        (
            cfg.base_url.trim().trim_end_matches('/').to_string(),
            cfg.api_key.clone(),
            cfg.api_key_env.clone(),
        )
    };

    if !is_builtin_config(preferred) {
        visited.push(key_for(preferred));
        match probe_http_profile(preferred, fallback_model).await {
            Ok((config, advertised)) => {
                return HttpDiscoveryResult::Connected {
                    config: Box::new(config),
                    advertised,
                };
            }
            Err(DiscoveryOutcome::NoChatModel) => remembered = HttpDiscoveryResult::NoChatModel,
            Err(_) => {}
        }
    }

    for profile in profiles {
        if is_builtin_config(profile) {
            continue;
        }
        let k = key_for(profile);
        if visited.iter().any(|seen| seen == &k) {
            continue;
        }
        visited.push(k);
        match probe_http_profile(profile, &profile.model).await {
            Ok((config, advertised)) => {
                return HttpDiscoveryResult::Connected {
                    config: Box::new(config),
                    advertised,
                };
            }
            Err(DiscoveryOutcome::NoChatModel) if remembered == HttpDiscoveryResult::NoServer => {
                remembered = HttpDiscoveryResult::NoChatModel;
            }
            Err(_) => {}
        }
    }

    let mut template = ProviderConfig::defaults();
    if !is_builtin_config(preferred) {
        template.name = preferred.name.clone();
        template.stream_turns = preferred.stream_turns;
        template.temperature = preferred.temperature;
        template.top_p = preferred.top_p;
        template.top_k = preferred.top_k;
        template.max_tokens = preferred.max_tokens;
    } else if let Some(first_http) = profiles.iter().find(|p| !is_builtin_config(p)) {
        template.name = first_http.name.clone();
    }

    for base_url in AUTO_SETUP_CANDIDATE_BASE_URLS {
        let k = (
            (*base_url).to_string(),
            template.api_key.clone(),
            template.api_key_env.clone(),
        );
        if visited.iter().any(|seen| seen == &k) {
            continue;
        }
        visited.push(k);
        let mut candidate = template.clone();
        candidate.base_url = (*base_url).to_string();
        match probe_http_profile(&candidate, "").await {
            Ok((mut config, advertised)) => {
                // Keep a clean profile name when discovering a port ad-hoc.
                if let Some(matched) = profiles
                    .iter()
                    .find(|p| p.base_url.trim().trim_end_matches('/') == *base_url)
                {
                    config.name = matched.name.clone();
                }
                return HttpDiscoveryResult::Connected {
                    config: Box::new(config),
                    advertised,
                };
            }
            Err(DiscoveryOutcome::NoChatModel) if remembered == HttpDiscoveryResult::NoServer => {
                remembered = HttpDiscoveryResult::NoChatModel;
            }
            Err(_) => {}
        }
    }

    remembered
}

/// Probe the configured endpoint and the common local candidates, adopting
/// the first one that advertises a usable chat model.
///
/// Each probe uses a short connect timeout and no retries: loopback
/// refusals are instant, and an unresponsive local listener costs at most
/// one `list_models` probe timeout.
pub async fn discover_session_provider(configured: &ProviderConfig) -> DiscoveryOutcome {
    let mut remembered = DiscoveryOutcome::NoServer;
    for base_url in probe_candidates(&configured.base_url) {
        let mut candidate = configured.clone();
        candidate.base_url = base_url.clone();
        candidate.connect_timeout_ms = 1_000;
        candidate.max_retries = 0;
        let provider = match OpenAiCompatibleProvider::new(candidate) {
            Ok(provider) => provider,
            Err(error) => {
                tracing::debug!(%error, "auto-setup candidate provider build failed");
                continue;
            }
        };
        match provider.list_models().await {
            Ok(advertised) => {
                if let Some(model) = pick_auto_model("", "", &advertised) {
                    return DiscoveryOutcome::Connected { base_url, model };
                }
                if remembered == DiscoveryOutcome::NoServer {
                    remembered = DiscoveryOutcome::NoChatModel;
                }
            }
            Err(error) => {
                tracing::debug!(%error, "auto-setup probe failed");
            }
        }
    }
    remembered
}

/// Plain-Korean line for the start menu while no model is selected yet.
/// Attention rows (`true`) render yellow, the rest gray.
pub fn unconfigured_home_status(outcome: &DiscoveryOutcome) -> (String, bool) {
    let line = match outcome {
        DiscoveryOutcome::NoChatModel => {
            "서버에 채팅 모델이 보이지 않아요 — 모델을 로드한 뒤 설정을 열면 이어집니다."
        }
        _ => "모델 서버를 찾지 못했어요 — 서버를 켠 뒤 설정을 열면 자동으로 연결됩니다.",
    };
    (line.to_string(), true)
}

/// Plain-Korean line when StoryTUI auto-selected the built-in offline story
/// engine because no external model server was running (gray — ready to play).
pub fn builtin_fallback_home_status() -> (String, bool) {
    (
        "외부 모델 서버가 없어 내장 오프라인 모드로 실행 중 — 서버를 켜면 자동 연결됩니다."
            .to_string(),
        false,
    )
}

/// Plain-Korean line for a returning user whose persisted model's server is
/// unreachable (gray — the menu stays fully usable).
pub fn server_down_home_status() -> (String, bool) {
    (
        "모델 서버에 연결할 수 없어요 — 서버를 켠 뒤 설정을 열어 주세요.".to_string(),
        false,
    )
}

/// Whether automatic HTTP server discovery/promotion should run when Settings
/// opens or the periodic reprobe fires. True when no model is selected, OR when
/// the session is running in automatic offline fallback mode (not explicitly
/// pinned to `builtin-offline` in `user_settings.provider`).
pub fn should_auto_discover(
    provider_config: &ProviderConfig,
    user_settings: &UserSettings,
) -> bool {
    provider_config.model.trim().is_empty()
        || (is_builtin_config(provider_config)
            && user_settings.provider.as_deref() != Some(BUILTIN_PROVIDER_ID))
}

/// Re-run auto-setup when the settings menu opens while no model is
/// selected or while running in automatic built-in fallback mode.
pub async fn reprobe_if_unconfigured(
    app: &mut App,
    provider_config: &mut ProviderConfig,
    provider: &mut Arc<dyn LlmProvider>,
    user_settings: &mut UserSettings,
    config: &mut RuntimeConfig,
    tts: &TtsService,
) -> Option<DiscoveryOutcome> {
    if !should_auto_discover(provider_config, user_settings) {
        return None;
    }
    let was_builtin = is_builtin_config(provider_config);
    let outcome = match discover_best_http_provider(
        provider_config,
        &config.providers,
        &config.fallback_model,
    )
    .await
    {
        HttpDiscoveryResult::Connected {
            config: adopted,
            advertised,
        } => {
            let mut adopted = *adopted;
            config.base_sampling = (adopted.temperature, adopted.top_p, adopted.top_k);
            user_settings.apply_sampling_taste(&mut adopted);
            adopted.stream_turns = user_settings.stream_turns.unwrap_or(adopted.stream_turns);
            match build_provider(&adopted) {
                Ok(rebuilt) => {
                    let connected_url = adopted.base_url.clone();
                    let connected_model = adopted.model.clone();
                    *provider = rebuilt;
                    *provider_config = adopted.clone();
                    config.provider = adopted;
                    // Restore or repair stage models for the promoted HTTP profile.
                    let saved = user_settings.stage_models.get(&provider_config.name);
                    let default = config.stage_defaults.get(&provider_config.name);
                    let current = StageModels {
                        director: config.director_model.clone(),
                        choice: config.choice_model.clone(),
                        writer: config.writer_model.clone(),
                    };
                    let (resolved, repairs) = resolve_stage_assignments(
                        saved,
                        default,
                        &current,
                        &advertised,
                        &provider_config.model,
                    );
                    config.director_model = resolved.director.clone();
                    config.choice_model = resolved.choice.clone();
                    config.writer_model = resolved.writer.clone();
                    record_repaired_stages(
                        &mut user_settings.stage_models,
                        &provider_config.name,
                        repairs,
                        &resolved,
                    );
                    if !is_builtin_config(provider_config) {
                        user_settings.model = Some(connected_model.clone());
                    }
                    if let Err(error) = save_user_settings(&config.save_dir, user_settings) {
                        tracing::warn!(%error, "auto-selected model could not be persisted");
                    }
                    let roster =
                        provider_roster_labels(&effective_provider_roster(&config.providers));
                    app.set_providers(&roster, &provider_config.name);
                    refresh_projection(
                        app,
                        provider_config,
                        provider.as_ref(),
                        config,
                        tts,
                        user_settings,
                    )
                    .await;
                    refresh_model_list(app, provider.as_ref(), provider_config, false).await;
                    tracing::info!(
                        base_url = %connected_url,
                        model = %connected_model,
                        "auto-setup promoted session to live HTTP server"
                    );
                    return Some(DiscoveryOutcome::Connected {
                        base_url: connected_url,
                        model: connected_model,
                    });
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        "auto-setup adopted provider build failed; keeping current provider"
                    );
                    DiscoveryOutcome::NoServer
                }
            }
        }
        HttpDiscoveryResult::NoChatModel => DiscoveryOutcome::NoChatModel,
        HttpDiscoveryResult::NoServer => DiscoveryOutcome::NoServer,
    };
    if was_builtin {
        // Keep auto-fallback built-in mode quiet — refresh its own model list cleanly.
        refresh_model_list(app, provider.as_ref(), provider_config, false).await;
        return None;
    }
    Some(outcome)
}

/// One background availability reprobe (AC-4), shared by the settings-open
/// path and the periodic frame timer. Re-runs auto-setup while no model is
/// selected or while running in automatic built-in fallback mode; otherwise
/// probes health and, on any change, re-projects the Settings screen and
/// refreshes the home status line. Returns `true` when availability changed
/// (worth a redraw).
pub async fn reprobe_availability(
    app: &mut App,
    provider_config: &mut ProviderConfig,
    provider: &mut Arc<dyn LlmProvider>,
    user_settings: &mut UserSettings,
    config: &mut RuntimeConfig,
    tts: &TtsService,
) -> bool {
    if should_auto_discover(provider_config, user_settings) {
        let was_builtin = is_builtin_config(provider_config);
        let outcome =
            reprobe_if_unconfigured(app, provider_config, provider, user_settings, config, tts)
                .await;
        return match outcome {
            Some(DiscoveryOutcome::Connected { .. }) => {
                // Adopted a server: clear any offline / unconfigured notice.
                clear_home_status_if_matches(
                    app,
                    &unconfigured_home_status(&DiscoveryOutcome::NoServer).0,
                );
                clear_home_status_if_matches(app, &builtin_fallback_home_status().0);
                clear_home_status_if_matches(app, &server_down_home_status().0);
                true
            }
            Some(other) if !was_builtin => {
                app.set_home_status(Some(unconfigured_home_status(&other)));
                false
            }
            _ => false,
        };
    }
    let health = provider
        .health()
        .await
        .unwrap_or(ProviderHealth::Unavailable);
    let previous = app.provider_health().unwrap_or(ProviderHealth::Unavailable);
    if health == previous {
        return false;
    }
    refresh_projection(
        app,
        provider_config,
        provider.as_ref(),
        config,
        tts,
        user_settings,
    )
    .await;
    if health != ProviderHealth::Unavailable {
        // The server came back: the gray "서버를 켠 뒤…" line must go.
        clear_home_status_if_matches(app, &server_down_home_status().0);
        tracing::info!(?health, "provider recovered; status refreshed");
    }
    true
}

/// Drop the home status line when it still holds exactly `text` — a recovery
/// clears the notice it owns, never a player-facing picker error.
fn clear_home_status_if_matches(app: &mut App, text: &str) {
    if app.home_status_text() == Some(text) {
        app.set_home_status(None);
    }
}

/// Re-project the Settings screen after a model-stage activation: probe
/// health, read back the session assignments, and refresh the display.
async fn refresh_projection(
    app: &mut App,
    provider_config: &ProviderConfig,
    provider: &dyn LlmProvider,
    config: &RuntimeConfig,
    tts: &TtsService,
    user_settings: &UserSettings,
) {
    let health = provider
        .health()
        .await
        .unwrap_or(ProviderHealth::Unavailable);
    let tts_status = tts.status().await;
    refresh_view(
        app,
        provider_config,
        health,
        config.director_model.clone(),
        config.choice_model.clone(),
        config.writer_model.clone(),
        &tts_status,
        app.images_enabled(),
        app.image_backend_label(),
        app.use_director_writer(),
        config.provider.stream_turns,
        provider.capabilities().supports_streaming,
        app.expressions_enabled(),
        user_settings,
        &config.player,
    );
}

/// Apply a style preset (or 자동) onto the live profile: resolve the triple
/// against the base snapshot and the legacy user temperature, write it into
/// the active config, and return the label + values for the Settings patch.
/// Pure — no I/O, no provider calls.
pub fn apply_style_to_config(
    style: Option<SamplingStyle>,
    user_settings: &UserSettings,
    provider_config: &mut ProviderConfig,
    config: &RuntimeConfig,
) -> (String, f32, f32, u32) {
    let (temperature, top_p, top_k) =
        resolve_sampling(style, config.base_sampling, user_settings.temperature);
    provider_config.temperature = temperature;
    provider_config.top_p = top_p;
    provider_config.top_k = top_k;
    (sampling_style_label(style), temperature, top_p, top_k)
}

/// Cycle the Settings `x` style preset (자동 → 창의적 → 균형 → 정밀): apply
/// the next preset to the live provider, rebuild it, persist the choice, and
/// patch the sampling block. Sampling rides the request config, so the next
/// turn generates with the new values; nothing else in the session changes.
pub async fn cycle_sampling_style(
    app: &mut App,
    provider_config: &mut ProviderConfig,
    provider: &mut Arc<dyn LlmProvider>,
    user_settings: &mut UserSettings,
    config: &mut RuntimeConfig,
) -> Result<(), String> {
    let next = SamplingStyle::next_after(user_settings.sampling_style());
    user_settings.sampling_preset = next.map(|style| style.id().to_string());
    let (label, temperature, top_p, top_k) =
        apply_style_to_config(next, user_settings, provider_config, config);
    // Build before swapping: a failed construction leaves the old provider
    // fully in charge (same discipline as `apply_model`).
    *provider = build_provider(provider_config)
        .map_err(|e| format!("샘플링 스타일을 적용하지 못했습니다: {e}"))?;
    save_user_settings(&config.save_dir, user_settings)?;
    app.update_settings_sampling(label.clone(), temperature, top_p, top_k);
    tracing::info!(style = %label, temperature, top_p, top_k, "sampling style cycled");
    Ok(())
}

/// Activate an edited player identity from the persona modal: persist it,
/// rewrite the pack's `# Player profile` section (idempotent — the next turn
/// builds its prompt from the pack), and return the display values for the
/// Settings patch (`label`, name, persona text).
pub fn activate_persona(
    name: String,
    persona: String,
    pack: &mut StoryPack,
    user_settings: &mut UserSettings,
    base_player: &PlayerProfile,
    config: &RuntimeConfig,
) -> Result<(String, String, String), String> {
    user_settings.player_name = Some(name);
    user_settings.player_persona = Some(persona);
    save_user_settings(&config.save_dir, user_settings)?;
    let effective = effective_player_profile(user_settings, base_player);
    // Re-apply both overlays so a persona edit never drops the author's note.
    apply_prompt_overlays(
        &mut pack.prompts.system,
        &effective,
        user_settings.effective_author_note(),
    );
    let label = persona_status_label(&effective);
    Ok((
        label,
        effective.name.unwrap_or_default(),
        effective.persona.unwrap_or_default(),
    ))
}

/// Which stages a resolution or preflight pass had to repair to the active
/// model. Field names mirror [`StageModels`]; a `true` marks a stage whose
/// value the pass changed. Only repaired stages may be pinned into the
/// profile's `stage_models` entry — restored, defaulted, and carried-over
/// stages stay unrecorded so a later `[[providers]]` default edit keeps
/// applying.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StageRepairs {
    pub director: bool,
    pub choice: bool,
    pub writer: bool,
}

impl StageRepairs {
    pub fn any(self) -> bool {
        self.director || self.choice || self.writer
    }
}

/// Resolve all three stage assignments for a provider switch. Each stage
/// follows the precedence chain — the profile's saved choice, then the
/// `[[providers]]` TOML default, then the value in effect (carried over from
/// the previous profile) — and a desired model the new server does not
/// advertise is repaired to the active model, the same semantics as the
/// startup preflight. Returns the resolved assignments and which stages were
/// repaired, so the caller can pin exactly those and log with its own
/// context. Pure: no I/O, no provider calls.
pub fn resolve_stage_assignments(
    saved: Option<&StageModels>,
    profile_default: Option<&StageModels>,
    current: &StageModels,
    advertised: &[String],
    active_model: &str,
) -> (StageModels, StageRepairs) {
    let mut repaired = StageRepairs::default();
    let stage = |flag: &mut bool,
                 saved: Option<String>,
                 default: Option<String>,
                 carried: Option<String>|
     -> Option<String> {
        let desired = saved.or(default).or(carried);
        if let Some(model) = &desired
            && !advertised.is_empty()
            && !advertised
                .iter()
                .any(|advertised_model| advertised_model == model)
        {
            *flag = true;
            return Some(active_model.to_string());
        }
        desired
    };
    let resolved = StageModels {
        director: stage(
            &mut repaired.director,
            saved.and_then(|s| s.director.clone()),
            profile_default.and_then(|d| d.director.clone()),
            current.director.clone(),
        ),
        choice: stage(
            &mut repaired.choice,
            saved.and_then(|s| s.choice.clone()),
            profile_default.and_then(|d| d.choice.clone()),
            current.choice.clone(),
        ),
        writer: stage(
            &mut repaired.writer,
            saved.and_then(|s| s.writer.clone()),
            profile_default.and_then(|d| d.writer.clone()),
            current.writer.clone(),
        ),
    };
    (resolved, repaired)
}

/// Pin repaired stages into the profile's map entry, creating the entry when
/// absent. Only the flagged fields are written: stages the pass merely
/// restored, defaulted, or carried over stay unrecorded, so a later
/// `[[providers]]` default edit cannot be shadowed by inherited values.
pub fn record_repaired_stages(
    stage_models: &mut BTreeMap<String, StageModels>,
    profile: &str,
    repairs: StageRepairs,
    assignments: &StageModels,
) {
    if !repairs.any() {
        return;
    }
    let entry = stage_models.entry(profile.to_string()).or_default();
    if repairs.director {
        entry.director = assignments.director.clone();
    }
    if repairs.choice {
        entry.choice = assignments.choice.clone();
    }
    if repairs.writer {
        entry.writer = assignments.writer.clone();
    }
}

/// Core of a provider switch, shared by the TUI path: re-apply the
/// machine-level sampling overrides, rebuild the provider, restore this
/// profile's stage assignments (saved → TOML default → carried over, with
/// stale repair), and persist the choice. Returns the observed health for the
/// caller to project, or `None` when the profile name is not configured. The
/// engine state is untouched — a provider swap is transparent to the story in
/// progress.
pub async fn switch_provider(
    name: &str,
    providers: &[ProviderConfig],
    provider_config: &mut ProviderConfig,
    provider: &mut Arc<dyn LlmProvider>,
    user_settings: &mut UserSettings,
    config: &mut RuntimeConfig,
) -> Result<Option<ProviderHealth>, String> {
    let builtin_fallback;
    let selected = if let Some(entry) = providers.iter().find(|entry| entry.name == name) {
        entry
    } else if name == BUILTIN_PROVIDER_ID {
        builtin_fallback = builtin_provider_config();
        &builtin_fallback
    } else {
        tracing::warn!(provider = %name, "requested provider is not configured");
        return Ok(None);
    };
    tracing::info!(
        from = %provider_config.name,
        to = %selected.name,
        base_url = %selected.base_url,
        "switching provider"
    );
    let was_builtin = is_builtin_config(provider_config);
    // Build before swapping any state: a failed construction (rare — client
    // build) must leave the old provider fully in charge. Sampling taste is
    // machine-level and travels across switches; `model` does not — the
    // repair below resolves it against the new server's advertised list.
    let mut selected = selected.clone();
    // Snapshot the profile's own tuning before taste is layered on: the style
    // cycle's 자동 restores exactly these values.
    config.base_sampling = (selected.temperature, selected.top_p, selected.top_k);
    user_settings.apply_sampling_taste(&mut selected);
    // The Settings `s` streaming toggle is a player preference like the
    // sampling taste: a persisted `Some(bool)` travels across profile
    // switches instead of reverting to the new profile's own value, so the
    // session flag and the Settings row never desync mid-session.
    selected.stream_turns = user_settings.stream_turns.unwrap_or(selected.stream_turns);
    let rebuilt = build_provider(&selected)
        .map_err(|e| format!("프로바이더 '{name}'를 적용하지 못했습니다: {e}"))?;
    *provider_config = selected;
    config.provider = provider_config.clone();
    *provider = rebuilt;

    let health = provider
        .health()
        .await
        .unwrap_or(ProviderHealth::Unavailable);
    let advertised = provider.list_models().await.unwrap_or_default();

    // Mirror the startup repair: a model the new server does not advertise
    // falls back to the profile's own model, then to the first advertised id.
    if !advertised.is_empty() {
        let fallback = provider_config.model.clone();
        if let Some(model) = reconcile_active_model(&provider_config.model, &fallback, &advertised)
            && model != provider_config.model
        {
            tracing::warn!(
                stale_model = %provider_config.model,
                fallback_model = %model,
                provider = %name,
                "model is not advertised by the new provider; using an available one"
            );
            provider_config.model = model;
            config.provider = provider_config.clone();
        }
    }

    // Restore this profile's stage assignments: its saved choice first, then
    // its `[[providers]]` TOML default, then the assignments in effect (the
    // previous profile's), with stale values repaired to the active model.
    // Built-in model IDs never leak into an HTTP profile's stage assignments.
    let current = if was_builtin && !is_builtin_config(provider_config) {
        StageModels::default()
    } else {
        StageModels {
            director: config.director_model.clone(),
            choice: config.choice_model.clone(),
            writer: config.writer_model.clone(),
        }
    };
    let (resolved, repairs) = resolve_stage_assignments(
        user_settings.stage_models.get(name),
        config.stage_defaults.get(name),
        &current,
        &advertised,
        &provider_config.model,
    );
    if repairs.any() {
        tracing::warn!(
            provider = %name,
            director = ?resolved.director,
            choice = ?resolved.choice,
            writer = ?resolved.writer,
            "stage assignments repaired against the new provider's advertised list"
        );
    }
    config.director_model = resolved.director.clone();
    config.choice_model = resolved.choice.clone();
    config.writer_model = resolved.writer.clone();
    // Pin only the fields this switch settled: a repaired stage is recorded
    // under the profile's name, while restored, defaulted, and carried-over
    // fields stay unrecorded so a `[[providers]]` default added later cannot
    // be shadowed by inherited values.
    record_repaired_stages(&mut user_settings.stage_models, name, repairs, &resolved);

    // Persist the provider choice and the (possibly repaired) active model.
    user_settings.provider = Some(name.to_string());
    user_settings.model = Some(provider_config.model.clone());
    save_user_settings(&config.save_dir, user_settings)?;
    Ok(Some(health))
}

/// Activate a different configured provider profile at runtime: run the
/// [`switch_provider`] core, then refresh the settings projection, the
/// provider picker roster, and the model list.
#[allow(clippy::too_many_arguments)] // mirrors the other apply_* activation signatures
pub async fn apply_provider(
    app: &mut App,
    name: &str,
    providers: &[ProviderConfig],
    provider_config: &mut ProviderConfig,
    provider: &mut Arc<dyn LlmProvider>,
    user_settings: &mut UserSettings,
    config: &mut RuntimeConfig,
    tts: &TtsService,
) -> Result<(), String> {
    let roster_configs = effective_provider_roster(providers);
    let Some(health) = switch_provider(
        name,
        &roster_configs,
        provider_config,
        provider,
        user_settings,
        config,
    )
    .await?
    else {
        return Ok(());
    };
    let tts_status = tts.status().await;
    refresh_view(
        app,
        provider_config,
        health,
        config.director_model.clone(),
        config.choice_model.clone(),
        config.writer_model.clone(),
        &tts_status,
        app.images_enabled(),
        app.image_backend_label(),
        app.use_director_writer(),
        config.provider.stream_turns,
        provider.capabilities().supports_streaming,
        app.expressions_enabled(),
        user_settings,
        &config.player,
    );
    let roster = provider_roster_labels(&roster_configs);
    app.set_providers(&roster, name);
    if health != ProviderHealth::Unavailable {
        clear_home_status_if_matches(app, &builtin_fallback_home_status().0);
        clear_home_status_if_matches(app, &server_down_home_status().0);
        clear_home_status_if_matches(
            app,
            &unconfigured_home_status(&DiscoveryOutcome::NoServer).0,
        );
    }
    refresh_model_list(app, provider.as_ref(), provider_config, false).await;
    Ok(())
}

/// Persist and activate a newly selected model. This creates a fresh provider
/// so later generation requests cannot retain the prior model configuration.
#[allow(clippy::too_many_arguments)] // mirrors the other apply_* activation signatures
pub async fn apply_model(
    app: &mut App,
    model: String,
    config: &RuntimeConfig,
    provider_config: &mut ProviderConfig,
    provider: &mut Arc<dyn LlmProvider>,
    user_settings: &mut UserSettings,
    save_dir: &Path,
    tts: &TtsService,
) -> Result<(), String> {
    let mut updated_config = provider_config.clone();
    updated_config.model = model.clone();
    let rebuilt = build_provider(&updated_config)
        .map_err(|e| format!("선택한 모델을 적용하지 못했습니다: {e}"))?;
    *provider_config = updated_config;
    *provider = rebuilt;
    if !is_builtin_config(provider_config)
        || user_settings.provider.as_deref() == Some(BUILTIN_PROVIDER_ID)
    {
        user_settings.model = Some(model);
        save_user_settings(save_dir, user_settings)?;
    }
    refresh_projection(
        app,
        provider_config,
        provider.as_ref(),
        config,
        tts,
        user_settings,
    )
    .await;
    Ok(())
}

/// Persist and activate a newly selected Director model, recorded under the
/// active profile so a later switch restores it.
pub async fn apply_director_model(
    app: &mut App,
    model: String,
    config: &mut RuntimeConfig,
    provider_config: &ProviderConfig,
    provider: &dyn LlmProvider,
    user_settings: &mut UserSettings,
    tts: &TtsService,
) -> Result<(), String> {
    config.director_model = Some(model.clone());
    user_settings
        .stage_models
        .entry(config.provider.name.clone())
        .or_default()
        .director = Some(model);
    save_user_settings(&config.save_dir, user_settings)?;
    refresh_projection(app, provider_config, provider, config, tts, user_settings).await;
    Ok(())
}

/// Persist and activate the lightweight choice-rewrite model, recorded under
/// the active profile so a later switch restores it.
pub async fn apply_choice_model(
    app: &mut App,
    model: String,
    config: &mut RuntimeConfig,
    provider_config: &ProviderConfig,
    provider: &dyn LlmProvider,
    user_settings: &mut UserSettings,
    tts: &TtsService,
) -> Result<(), String> {
    config.choice_model = Some(model.clone());
    user_settings
        .stage_models
        .entry(config.provider.name.clone())
        .or_default()
        .choice = Some(model);
    save_user_settings(&config.save_dir, user_settings)?;
    refresh_projection(app, provider_config, provider, config, tts, user_settings).await;
    Ok(())
}

/// Persist and activate a newly selected Writer model, recorded under the
/// active profile so a later switch restores it.
pub async fn apply_writer_model(
    app: &mut App,
    model: String,
    config: &mut RuntimeConfig,
    provider_config: &ProviderConfig,
    provider: &dyn LlmProvider,
    user_settings: &mut UserSettings,
    tts: &TtsService,
) -> Result<(), String> {
    config.writer_model = Some(model.clone());
    user_settings
        .stage_models
        .entry(config.provider.name.clone())
        .or_default()
        .writer = Some(model);
    save_user_settings(&config.save_dir, user_settings)?;
    refresh_projection(app, provider_config, provider, config, tts, user_settings).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        BUILTIN_PROVIDER_ID, DiscoveryOutcome, HttpDiscoveryResult, StageRepairs,
        activate_author_note, activate_persona, apply_prompt_overlays, apply_style_to_config,
        build_provider, builtin_provider_config, discover_best_http_provider,
        effective_provider_roster, filter_chat_models, persona_status_label, pick_auto_model,
        probe_candidates, reconcile_active_model, record_repaired_stages,
        resolve_stage_assignments, server_down_home_status, set_player_profile_section,
        should_auto_discover, switch_provider, unconfigured_home_status,
    };
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use story_provider::ProviderConfig;
    use story_tts::TtsConfig;
    use storytui::config::{
        PlayerProfile, RuntimeConfig, StageModels, UserSettings, load_user_settings,
    };
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn stale_model_falls_back_to_profile_model() {
        let advertised = vec!["available-a".to_string(), "profile".to_string()];
        assert_eq!(
            reconcile_active_model("removed", "profile", &advertised).as_deref(),
            Some("profile")
        );
    }

    #[test]
    fn stale_model_uses_first_advertised_when_profile_is_missing() {
        let advertised = vec!["available-a".to_string(), "available-b".to_string()];
        assert_eq!(
            reconcile_active_model("removed", "also-removed", &advertised).as_deref(),
            Some("available-a")
        );
    }

    #[test]
    fn chat_model_filter_excludes_embedding_rerank_and_audio_ids() {
        let advertised = vec![
            "text-embedding-nomic-embed-text-v1.5".to_string(),
            "whisper-large-v3".to_string(),
            "kokoro-tts".to_string(),
            "bge-reranker-v2".to_string(),
            "Qwen3.6-27B-Uncensored-Heretic-v2-MLX-4bit".to_string(),
        ];
        assert_eq!(
            filter_chat_models(&advertised),
            vec!["Qwen3.6-27B-Uncensored-Heretic-v2-MLX-4bit".to_string()]
        );
    }

    #[test]
    fn auto_model_pick_prefers_current_then_first_chat_model() {
        let advertised = vec![
            "text-embedding-nomic-embed-text-v1.5".to_string(),
            "chat-a".to_string(),
        ];
        assert_eq!(
            pick_auto_model("", "", &advertised).as_deref(),
            Some("chat-a")
        );
        assert_eq!(
            pick_auto_model("chat-a", "", &advertised).as_deref(),
            Some("chat-a")
        );
        // No chat model at all → nothing to pick.
        let embeddings = vec!["text-embedding-nomic-embed-text-v1.5".to_string()];
        assert_eq!(pick_auto_model("", "", &embeddings), None);
    }

    #[test]
    fn persona_section_is_idempotent_and_clears() {
        let base = "이야기 지침.\n";
        let profile = PlayerProfile {
            name: Some("민준".to_string()),
            persona: Some("조용한 관찰자".to_string()),
        };
        let mut system = base.to_string();
        set_player_profile_section(&mut system, &profile);
        let once = system.clone();
        set_player_profile_section(&mut system, &profile);
        assert_eq!(system, once, "repeated application never duplicates");
        assert_eq!(system.matches("# Player profile").count(), 1);
        assert!(system.starts_with(base));
        assert!(system.contains("`민준`"));

        // Replacing the identity swaps the content in place.
        let replacement = PlayerProfile {
            name: Some("레오".to_string()),
            persona: None,
        };
        set_player_profile_section(&mut system, &replacement);
        assert_eq!(system.matches("# Player profile").count(), 1);
        assert!(system.contains("`레오`"));
        assert!(!system.contains("민준"));

        // An identity with both fields off leaves no section at all.
        let empty = PlayerProfile::default();
        set_player_profile_section(&mut system, &empty);
        assert!(!system.contains("# Player profile"));
        assert_eq!(system, base);
    }

    #[test]
    fn persona_status_label_prefers_name_then_text_then_none() {
        let both = PlayerProfile {
            name: Some("민준".to_string()),
            persona: Some("관찰자".to_string()),
        };
        assert_eq!(persona_status_label(&both), "민준");
        let text_only = PlayerProfile {
            name: Some(String::new()),
            persona: Some("관찰자".to_string()),
        };
        assert_eq!(persona_status_label(&text_only), "설정됨");
        assert_eq!(persona_status_label(&PlayerProfile::default()), "없음");
    }

    #[test]
    fn style_activation_uses_preset_then_restores_base_taste() {
        let user_settings = UserSettings {
            temperature: Some(0.5),
            ..UserSettings::default()
        };
        let mut config = runtime_for(PathBuf::from("."), vec![dead_profile("a", "a-main")]);
        config.base_sampling = (0.85, 0.92, 40);
        let mut provider_config = config.provider.clone();

        // 자동: the legacy user temperature applies to the base triple...
        let (label, temperature, top_p, top_k) =
            apply_style_to_config(None, &user_settings, &mut provider_config, &config);
        assert_eq!(label, "자동");
        assert_eq!((temperature, top_p, top_k), (0.5, 0.92, 40));
        assert_eq!(
            (
                provider_config.temperature,
                provider_config.top_p,
                provider_config.top_k
            ),
            (0.5, 0.92, 40)
        );

        // ...while an active preset decides the whole triple.
        let style = storytui::config::SamplingStyle::from_id("precise");
        let (label, temperature, top_p, top_k) =
            apply_style_to_config(style, &user_settings, &mut provider_config, &config);
        assert_eq!(label, "정밀");
        assert_eq!((temperature, top_p, top_k), (0.4, 0.8, 20));
        assert_eq!(
            (
                provider_config.temperature,
                provider_config.top_p,
                provider_config.top_k
            ),
            (0.4, 0.8, 20)
        );
    }

    #[tokio::test]
    async fn sampling_style_survives_provider_switch() {
        let save_dir = switch_test_dir("style-switch");
        let profile_a = dead_profile("a", "a-main");
        let profile_b = dead_profile("b", "b-main");
        let mut config = runtime_for(save_dir.clone(), vec![profile_a.clone(), profile_b.clone()]);
        let mut provider_config = profile_a;
        let mut provider = build_provider(&provider_config).expect("provider");
        let mut user_settings = UserSettings {
            sampling_preset: Some("precise".to_string()),
            ..UserSettings::default()
        };

        // Clone the roster: the call also needs `config` mutably.
        let roster = config.providers.clone();
        switch_provider(
            "b",
            &roster,
            &mut provider_config,
            &mut provider,
            &mut user_settings,
            &mut config,
        )
        .await
        .expect("switch")
        .expect("profile exists");

        // The preset re-applied on top of profile b's own defaults...
        assert_eq!(provider_config.temperature, 0.4);
        assert_eq!(provider_config.top_p, 0.8);
        assert_eq!(provider_config.top_k, 20);
        // ...and b's pristine tuning is snapshotted for the 자동 restore.
        assert_eq!(config.base_sampling, (0.85, 0.92, 40));
        assert_eq!(user_settings.sampling_preset.as_deref(), Some("precise"));
        std::fs::remove_dir_all(save_dir).ok();
    }

    #[tokio::test]
    async fn persona_submit_persists_and_rewrites_the_pack_section() {
        let save_dir = switch_test_dir("persona-apply");
        let mut config = runtime_for(save_dir.clone(), vec![dead_profile("a", "a-main")]);
        config.player = PlayerProfile {
            name: Some("토마스".to_string()),
            persona: Some("TOML 기본 페르소나".to_string()),
        };
        let mut pack = story_core::tests_support::sample_pack();
        let mut user_settings = UserSettings::default();

        let (label, name_text, persona_text) = activate_persona(
            "레오".to_string(),
            "조용한 관찰자".to_string(),
            &mut pack,
            &mut user_settings,
            &config.player,
            &config,
        )
        .expect("activate persona");
        assert_eq!(label, "레오");
        assert_eq!(
            (name_text.as_str(), persona_text.as_str()),
            ("레오", "조용한 관찰자")
        );
        // The user-settings identity wins over the base [player] profile.
        let system = &pack.prompts.system;
        assert_eq!(system.matches("# Player profile").count(), 1);
        assert!(system.contains("`레오`"));
        assert!(!system.contains("토마스"));
        let persisted = load_user_settings(&save_dir).expect("reload");
        assert_eq!(persisted.player_name.as_deref(), Some("레오"));

        // Submitting both fields empty clears the section entirely.
        let (label, _, _) = activate_persona(
            String::new(),
            String::new(),
            &mut pack,
            &mut user_settings,
            &config.player,
            &config,
        )
        .expect("clear persona");
        assert_eq!(label, "없음");
        assert!(!pack.prompts.system.contains("# Player profile"));
        std::fs::remove_dir_all(save_dir).ok();
    }

    #[test]
    fn prompt_overlays_are_idempotent_and_keep_each_other() {
        let base = "이야기 지침.\n";
        let profile = PlayerProfile {
            name: Some("민준".to_string()),
            persona: None,
        };
        let mut system = base.to_string();
        apply_prompt_overlays(&mut system, &profile, Some("조용한 장면"));
        let once = system.clone();
        apply_prompt_overlays(&mut system, &profile, Some("조용한 장면"));
        assert_eq!(system, once, "repeated application never duplicates");
        assert_eq!(system.matches("# Player profile").count(), 1);
        assert_eq!(system.matches("# Author's note (StoryTUI)").count(), 1);
        assert!(system.starts_with(base));

        // A persona edit re-applies both sections — the note survives it.
        let replacement = PlayerProfile {
            name: Some("레오".to_string()),
            persona: None,
        };
        apply_prompt_overlays(&mut system, &replacement, Some("다른 노트"));
        assert!(system.contains("`레오`") && system.contains("다른 노트"));
        assert!(!system.contains("민준") && !system.contains("조용한 장면"));

        // A blank note drops the note section but keeps the profile.
        apply_prompt_overlays(&mut system, &replacement, Some("   "));
        assert!(!system.contains("# Author's note"));
        assert!(system.contains("`레오`"));
    }

    #[test]
    fn author_note_submit_persists_and_rewrites_sections() {
        let save_dir = switch_test_dir("note-apply");
        let config = runtime_for(save_dir.clone(), vec![dead_profile("a", "a-main")]);
        let mut pack = story_core::tests_support::sample_pack();
        let mut user_settings = UserSettings::default();
        let base = PlayerProfile::default();

        let effective = activate_author_note(
            "조용한 장면".to_string(),
            &mut pack,
            &mut user_settings,
            &base,
            &config,
        )
        .expect("set note");
        assert_eq!(effective, "조용한 장면");
        assert_eq!(pack.prompts.system.matches("# Author's note").count(), 1);
        let persisted = load_user_settings(&save_dir).expect("reload");
        assert_eq!(persisted.effective_author_note(), Some("조용한 장면"));

        // An empty submit clears the note section entirely.
        let effective =
            activate_author_note(String::new(), &mut pack, &mut user_settings, &base, &config)
                .expect("clear note");
        assert_eq!(effective, "");
        assert!(!pack.prompts.system.contains("# Author's note"));
        std::fs::remove_dir_all(save_dir).ok();
    }

    #[test]
    fn probe_candidates_puts_configured_first_and_dedups() {
        assert_eq!(
            probe_candidates("http://127.0.0.1:8000"),
            vec![
                "http://127.0.0.1:8000".to_string(),
                "http://127.0.0.1:8079".to_string(),
                "http://127.0.0.1:8080".to_string(),
                "http://127.0.0.1:8081".to_string(),
                "http://127.0.0.1:1234".to_string(),
                "http://127.0.0.1:11434".to_string(),
            ]
        );
        // A configured URL that matches a default is not probed twice.
        assert_eq!(
            probe_candidates("http://127.0.0.1:1234/"),
            vec![
                "http://127.0.0.1:1234".to_string(),
                "http://127.0.0.1:8079".to_string(),
                "http://127.0.0.1:8080".to_string(),
                "http://127.0.0.1:8000".to_string(),
                "http://127.0.0.1:8081".to_string(),
                "http://127.0.0.1:11434".to_string(),
            ]
        );
        assert_eq!(probe_candidates("  "), probe_candidates(""));
        assert_eq!(probe_candidates("builtin://offline"), probe_candidates(""));
    }

    #[test]
    fn home_status_lines_distinguish_unconfigured_and_server_down() {
        // Fresh clone, no server anywhere → attention line.
        let (line, attention) = unconfigured_home_status(&DiscoveryOutcome::NoServer);
        assert!(attention);
        assert!(line.contains("모델 서버를 찾지 못했어요"));
        // Server answered, but no chat model.
        let (line, attention) = unconfigured_home_status(&DiscoveryOutcome::NoChatModel);
        assert!(attention);
        assert!(line.contains("채팅 모델"));
        // Returning user with a persisted model but a down server → gray.
        let (line, attention) = server_down_home_status();
        assert!(!attention);
        assert!(line.contains("연결할 수 없어요"));
    }

    #[test]
    fn resolve_restores_saved_assignments_over_carried_ones() {
        let saved = StageModels {
            director: Some("b-dir".to_string()),
            writer: Some("b-wri".to_string()),
            ..StageModels::default()
        };
        let current = StageModels {
            director: Some("a-dir".to_string()),
            choice: Some("a-cho".to_string()),
            writer: Some("a-wri".to_string()),
        };
        let advertised = vec![
            "b-dir".to_string(),
            "a-cho".to_string(),
            "b-wri".to_string(),
        ];
        let (resolved, repaired) =
            resolve_stage_assignments(Some(&saved), None, &current, &advertised, "fallback");
        // The profile's own choice wins.
        assert_eq!(resolved.director.as_deref(), Some("b-dir"));
        // A field the saved entry omits inherits the carried-over value.
        assert_eq!(resolved.choice.as_deref(), Some("a-cho"));
        assert_eq!(resolved.writer.as_deref(), Some("b-wri"));
        assert!(!repaired.any());
    }

    #[test]
    fn resolve_falls_back_to_profile_defaults_then_repairs_stale() {
        let default = StageModels {
            director: Some("d-dir".to_string()),
            ..StageModels::default()
        };
        let current = StageModels {
            director: Some("a-dir".to_string()),
            choice: Some("a-cho".to_string()),
            writer: Some("stale".to_string()),
        };
        let advertised = vec![
            "d-dir".to_string(),
            "a-cho".to_string(),
            "fallback".to_string(),
        ];
        let (resolved, repaired) =
            resolve_stage_assignments(None, Some(&default), &current, &advertised, "fallback");
        // TOML default outranks the carried-over assignment.
        assert_eq!(resolved.director.as_deref(), Some("d-dir"));
        assert_eq!(resolved.choice.as_deref(), Some("a-cho"));
        // A carried-over model the new server does not advertise is repaired —
        // and only that stage is reported, so the caller can pin just it.
        assert_eq!(resolved.writer.as_deref(), Some("fallback"));
        assert_eq!(
            repaired,
            StageRepairs {
                writer: true,
                ..StageRepairs::default()
            }
        );
    }

    #[test]
    fn resolve_keeps_everything_when_nothing_is_advertised() {
        // list_models failed (empty advertised): restore as saved, no repair —
        // a down server must not rewrite the profile's assignments.
        let saved = StageModels {
            director: Some("gone".to_string()),
            ..StageModels::default()
        };
        let (resolved, repaired) =
            resolve_stage_assignments(Some(&saved), None, &StageModels::default(), &[], "fallback");
        assert_eq!(resolved.director.as_deref(), Some("gone"));
        assert!(!repaired.any());
    }

    #[test]
    fn record_repaired_stages_pins_only_flagged_fields() {
        let assignments = StageModels {
            director: Some("b-dir".to_string()),
            choice: Some("carried".to_string()),
            writer: Some("active".to_string()),
        };
        let mut stage_models = BTreeMap::new();
        // An entry that already curates two fields: only the flagged stage is
        // overwritten, the carried-over choice stays unrecorded.
        stage_models.insert(
            "b".to_string(),
            StageModels {
                director: Some("b-dir".to_string()),
                writer: Some("b-wri".to_string()),
                ..StageModels::default()
            },
        );
        record_repaired_stages(
            &mut stage_models,
            "b",
            StageRepairs {
                writer: true,
                ..StageRepairs::default()
            },
            &assignments,
        );
        let entry = stage_models.get("b").expect("existing entry");
        assert_eq!(entry.director.as_deref(), Some("b-dir"));
        assert_eq!(entry.choice, None);
        assert_eq!(entry.writer.as_deref(), Some("active"));

        // A profile without an entry gets one holding just the repaired field.
        record_repaired_stages(
            &mut stage_models,
            "c",
            StageRepairs {
                choice: true,
                ..StageRepairs::default()
            },
            &assignments,
        );
        let entry = stage_models.get("c").expect("new entry");
        assert_eq!(entry.director, None);
        assert_eq!(entry.choice.as_deref(), Some("carried"));
        assert_eq!(entry.writer, None);

        // Nothing repaired: nothing is recorded at all.
        record_repaired_stages(
            &mut stage_models,
            "d",
            StageRepairs::default(),
            &assignments,
        );
        assert!(!stage_models.contains_key("d"));
    }

    fn switch_test_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "storytui-switch-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create test directory");
        dir
    }

    /// A loopback URL whose port is closed: connect is refused instantly, so
    /// health probing and model listing fail without waiting on timeouts.
    fn dead_profile(name: &str, model: &str) -> ProviderConfig {
        ProviderConfig {
            name: name.to_string(),
            model: model.to_string(),
            base_url: "http://127.0.0.1:1".to_string(),
            connect_timeout_ms: 200,
            request_timeout_ms: 500,
            max_retries: 0,
            ..ProviderConfig::default()
        }
    }

    fn runtime_for(save_dir: PathBuf, providers: Vec<ProviderConfig>) -> RuntimeConfig {
        let active = providers[0].clone();
        RuntimeConfig {
            provider: active,
            providers,
            stage_defaults: Default::default(),
            fallback_model: String::new(),
            base_sampling: (0.85, 0.92, 40),
            director_model: None,
            choice_model: None,
            writer_model: None,
            tts: TtsConfig::default(),
            save_dir,
            player: PlayerProfile::default(),
            use_director_writer: false,
            narration_language: story_core::NarrationLanguage::Ko,
            pack_dir: PathBuf::from("."),
            source_path: None,
        }
    }

    #[tokio::test]
    async fn switch_restores_saved_stage_assignments_without_a_server() {
        let save_dir = switch_test_dir("restore");
        let profile_a = dead_profile("a", "a-main");
        let profile_b = dead_profile("b", "b-main");
        let mut config = runtime_for(save_dir.clone(), vec![profile_a.clone(), profile_b.clone()]);
        config.director_model = Some("a-dir".to_string());
        config.choice_model = Some("a-cho".to_string());
        config.writer_model = Some("a-wri".to_string());

        let mut provider_config = profile_a;
        let mut provider = build_provider(&provider_config).expect("provider");
        let mut user_settings = UserSettings::default();
        user_settings.stage_models.insert(
            "b".to_string(),
            StageModels {
                director: Some("b-dir".to_string()),
                writer: Some("b-wri".to_string()),
                ..StageModels::default()
            },
        );

        // Clone the roster: the call also needs `config` mutably.
        let roster = config.providers.clone();
        let health = switch_provider(
            "b",
            &roster,
            &mut provider_config,
            &mut provider,
            &mut user_settings,
            &mut config,
        )
        .await
        .expect("switch")
        .expect("profile exists");

        assert_eq!(health, story_model::ProviderHealth::Unavailable);
        // The saved profile assignment replaced the carried-over one...
        assert_eq!(config.director_model.as_deref(), Some("b-dir"));
        assert_eq!(config.writer_model.as_deref(), Some("b-wri"));
        // ...while a field it omits keeps the carried-over value.
        assert_eq!(config.choice_model.as_deref(), Some("a-cho"));
        // The switch is persisted under the profile name, but only its own
        // fields: nothing was repaired here, so the inherited choice stays
        // unrecorded and a later [[providers]] default for it keeps applying.
        assert_eq!(user_settings.provider.as_deref(), Some("b"));
        let persisted = load_user_settings(&save_dir).expect("reload");
        let entry = persisted.stage_models.get("b").expect("persisted entry");
        assert_eq!(entry.director.as_deref(), Some("b-dir"));
        assert_eq!(entry.choice, None);
        assert_eq!(entry.writer.as_deref(), Some("b-wri"));
        std::fs::remove_dir_all(save_dir).ok();
    }

    #[tokio::test]
    async fn switch_without_saved_entries_carries_over_and_keeps_sampling() {
        let save_dir = switch_test_dir("carryover");
        let profile_a = dead_profile("a", "a-main");
        let profile_c = dead_profile("c", "c-main");
        let mut config = runtime_for(save_dir.clone(), vec![profile_a.clone(), profile_c.clone()]);
        config.director_model = Some("kept-dir".to_string());

        let mut provider_config = profile_a;
        let mut provider = build_provider(&provider_config).expect("provider");
        let mut user_settings = UserSettings {
            // Machine-level sampling taste: profile c itself carries the
            // defaults.
            temperature: Some(0.4),
            max_tokens: Some(777),
            ..UserSettings::default()
        };

        // Clone the roster: the call also needs `config` mutably.
        let roster = config.providers.clone();
        switch_provider(
            "c",
            &roster,
            &mut provider_config,
            &mut provider,
            &mut user_settings,
            &mut config,
        )
        .await
        .expect("switch")
        .expect("profile exists");

        // Carry-over without repair is kept but deliberately not recorded, so
        // a [[providers]] default added later cannot be shadowed by it.
        assert_eq!(config.director_model.as_deref(), Some("kept-dir"));
        assert!(!user_settings.stage_models.contains_key("c"));
        // Sampling overrides survive the switch even though the profile has
        // its own defaults.
        assert_eq!(provider_config.temperature, 0.4);
        assert_eq!(provider_config.max_tokens, 777);
        std::fs::remove_dir_all(save_dir).ok();
    }

    #[test]
    fn should_auto_discover_distinguishes_auto_fallback_from_pinned_builtin() {
        let unconfigured = ProviderConfig {
            model: String::new(),
            ..ProviderConfig::default()
        };
        assert!(should_auto_discover(
            &unconfigured,
            &UserSettings::default()
        ));

        let auto_builtin = builtin_provider_config();
        assert!(should_auto_discover(
            &auto_builtin,
            &UserSettings::default()
        ));

        let pinned_builtin = UserSettings {
            provider: Some(BUILTIN_PROVIDER_ID.to_string()),
            ..UserSettings::default()
        };
        assert!(!should_auto_discover(&auto_builtin, &pinned_builtin));

        let http_profile = dead_profile("local", "qwen");
        assert!(!should_auto_discover(
            &http_profile,
            &UserSettings::default()
        ));
    }

    #[test]
    fn effective_provider_roster_always_appends_builtin_once() {
        let a = dead_profile("a", "a-main");
        let roster = effective_provider_roster(std::slice::from_ref(&a));
        assert_eq!(roster.len(), 2);
        assert_eq!(roster[0].name, "a");
        assert_eq!(roster[1].name, BUILTIN_PROVIDER_ID);

        // Calling again on an already-expanded roster never duplicates it.
        let roster_again = effective_provider_roster(&roster);
        assert_eq!(roster_again.len(), 2);
    }

    #[tokio::test]
    async fn discover_best_http_provider_falls_over_from_dead_primary_to_live_secondary() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"data": [{"id": "chat-live"}]})),
            )
            .mount(&server)
            .await;

        let mut primary = dead_profile("dead-primary", "dead-model");
        primary.api_key_env = Some("STORYTUI_DEFINITELY_MISSING_KEY".to_string());
        let mut live_secondary = dead_profile("live-secondary", "stale-model");
        live_secondary.base_url = server.uri();

        let result =
            discover_best_http_provider(&primary, &[primary.clone(), live_secondary], "fallback")
                .await;
        match result {
            HttpDiscoveryResult::Connected { config, advertised } => {
                assert_eq!(config.name, "live-secondary");
                assert_eq!(config.base_url, server.uri());
                assert_eq!(config.model, "chat-live");
                assert_eq!(advertised, vec!["chat-live".to_string()]);
            }
            other => panic!("expected Connected, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn switch_provider_activates_builtin_offline_even_when_unlisted() {
        let save_dir = switch_test_dir("builtin-switch");
        let profile_a = dead_profile("a", "a-main");
        let mut config = runtime_for(save_dir.clone(), vec![profile_a.clone()]);
        config.director_model = Some("external-dir".to_string());
        let mut provider_config = profile_a;
        let mut provider = build_provider(&provider_config).expect("provider");
        let mut user_settings = UserSettings::default();

        let roster = config.providers.clone();
        let health = switch_provider(
            BUILTIN_PROVIDER_ID,
            &roster,
            &mut provider_config,
            &mut provider,
            &mut user_settings,
            &mut config,
        )
        .await
        .expect("switch")
        .expect("builtin exists");

        assert_eq!(health, story_model::ProviderHealth::Ready);
        assert_eq!(provider.id(), BUILTIN_PROVIDER_ID);
        assert_eq!(provider_config.name, BUILTIN_PROVIDER_ID);
        assert_eq!(user_settings.provider.as_deref(), Some(BUILTIN_PROVIDER_ID));
        // External stage model was repaired cleanly to a valid built-in model.
        assert_eq!(config.director_model.as_deref(), Some("builtin-story-v1"));

        // Switching back to an offline HTTP profile must NOT leak built-in stage
        // models into the HTTP profile.
        switch_provider(
            "a",
            &roster,
            &mut provider_config,
            &mut provider,
            &mut user_settings,
            &mut config,
        )
        .await
        .expect("switch back")
        .expect("profile a exists");
        assert_eq!(config.director_model, None);
        assert_eq!(config.choice_model, None);
        assert_eq!(config.writer_model, None);

        std::fs::remove_dir_all(save_dir).ok();
    }
}
