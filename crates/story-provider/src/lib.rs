#![warn(clippy::all)]
//! LLM provider abstraction for StoryTUI: the trait surface and a local MLX
//! HTTP client implementation. Owns all network interaction (`reqwest`) so that
//! [`story-core`] and [`story-model`] remain IO-free. Streaming, retry, and
//! prompt scaffolding live here.
//!
//! # Tranche 1 scope (W5.1–W5.4)
//! - [`LlmProvider`] trait + [`MockProvider`] (no network).
//! - recovery parser (W5.3): strict `GeneratedTurn` JSON parse + limited repair.
//! - [`envelope`] is a stub — the real OpenAI HTTP client lands in W6.

pub mod antigravity;
pub mod builtin;
pub mod chatgpt_oauth;
pub mod config;
pub mod envelope;
pub mod error;
pub mod mock;
pub mod narration_stream;
pub mod openai_compatible;
pub mod provider;
pub mod recovery;
pub mod responses;
pub mod sse;

pub use antigravity::{AntigravityConfig, AntigravityProvider, list_models as antigravity_models};
pub use builtin::{
    BUILTIN_BASE_URL, BUILTIN_DEFAULT_MODEL, BUILTIN_MODELS, BUILTIN_PROVIDER_ID,
    BuiltinStoryProvider, builtin_provider_config, is_builtin_config,
};
pub use chatgpt_oauth::{
    APP_NAME as CHATGPT_APP_NAME, Credentials as ChatgptCredentials, MANAGE_USAGE_URL,
    OAuthEndpoints as ChatgptOAuthEndpoints, OAuthError, PendingAuth,
    Registration as ChatgptRegistration, TokenSource as ChatgptTokenSource, auth_epoch,
    bind_callback, exchange_code, invalidate_authorizations, load_or_create_host_id,
    refresh as refresh_chatgpt_credentials, registration_from_callback, validate_id_token,
    wait_for_callback, with_authorizations,
};
pub use config::{MaxTokensField, ProviderConfig, StructuredOutputMode};
pub use mock::{MockProvider, MockResponse};
pub use openai_compatible::{OpenAiCompatibleProvider, is_loopback_base_url};
pub use provider::LlmProvider;
pub use recovery::{ParseOutcome, parse_generated_choices, parse_generated_turn};
pub use responses::{AccessTokenSource, ResponsesApiProvider, ResponsesConfig};
pub use sse::{SseEvent, SseParser};

// Convenient re-export of the boundary DTOs / error for downstream crates.
pub use story_model::{
    ChatMessage, GeneratedTurnDraft, ProviderCapabilities, ProviderError, ProviderHealth,
    TranslationRequest, TranslationResult, TurnRequest,
};
