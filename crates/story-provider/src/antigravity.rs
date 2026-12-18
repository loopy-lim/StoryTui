//! Headless Google Antigravity CLI (`agy`) provider adapter.
//!
//! Invokes the unmodified `agy` CLI as a subprocess in documented headless
//! mode (`-p`, `--output-format stream-json`). Never reads credentials or calls
//! upstream endpoints directly, never passes `--dangerously-skip-permissions`,
//! and never forwards sampling parameters.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use story_model::{
    ChatMessage, DirectorPlan, DirectorRequest, GeneratedTurnDraft, ProviderCapabilities,
    ProviderError, ProviderHealth, TokenUsage, TranslationRequest, TranslationResult, TurnRequest,
    WriterEvent, WriterFinish, WriterRequest, serde_json, uuid,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::Sender;
use tokio_util::sync::CancellationToken;

use crate::narration_stream::NarrationStreamExtractor;
use crate::recovery::{parse_generated_choices, parse_generated_turn};

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_UNBOUNDED_TIMEOUT_S: u64 = 600;
const STDERR_CAP_BYTES: usize = 16 * 1024;
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
const JSON_FINAL_INSTRUCTION: &str = "위 지침에 따라 이번 턴의 결과를 JSON 스키마에 맞춰 JSON 객체 하나로만 출력하세요. 도구를 사용하지 마세요.";
const PROSE_FINAL_INSTRUCTION: &str =
    "위 지침에 따라 결과 본문만 출력하세요. 도구를 사용하지 마세요.";

/// Configuration for [`AntigravityProvider`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AntigravityConfig {
    /// Executable name or path for the official `agy` CLI.
    pub program: String,
    /// Model slug passed via `--model`.
    pub model: String,
    /// Per-turn `--print-timeout` value in seconds.
    pub print_timeout_s: u64,
    /// Optional model slug override for translation passes.
    pub translation_model: Option<String>,
}

impl Default for AntigravityConfig {
    fn default() -> Self {
        Self {
            program: "agy".to_string(),
            model: String::new(),
            print_timeout_s: 600,
            translation_model: None,
        }
    }
}

/// [`crate::LlmProvider`] adapter that drives the unmodified `agy` CLI in
/// documented headless mode.
///
/// To comply with Antigravity Terms of Service, this adapter only spawns
/// `program` as a subprocess in an isolated temporary working directory, never
/// reads OAuth tokens or calls remote endpoints directly, never passes
/// `--dangerously-skip-permissions`, and never sends sampling parameters (the
/// agent decides its own sampling).
#[derive(Clone, Debug)]
pub struct AntigravityProvider {
    config: AntigravityConfig,
}

impl AntigravityProvider {
    /// Construct a validated provider. Rejects an empty `program` or `model`.
    pub fn new(config: AntigravityConfig) -> Result<Self, ProviderError> {
        if config.program.trim().is_empty() {
            return Err(ProviderError::Unavailable(
                "antigravity: program not set".to_string(),
            ));
        }
        if config.model.trim().is_empty() {
            return Err(ProviderError::Unavailable(
                "antigravity: model not set".to_string(),
            ));
        }
        Ok(Self { config })
    }

    fn effective_model<'a>(&'a self, request_model: &'a str) -> &'a str {
        let trimmed = request_model.trim();
        if trimmed.is_empty() || trimmed == "mock" {
            &self.config.model
        } else {
            trimmed
        }
    }

    fn translation_model_name(&self) -> &str {
        self.config
            .translation_model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or(&self.config.model)
    }

    fn wall_timeout(&self) -> Duration {
        let base_s = if self.config.print_timeout_s == 0 {
            DEFAULT_UNBOUNDED_TIMEOUT_S
        } else {
            self.config.print_timeout_s
        };
        let grace_s = base_s.clamp(1, 5);
        Duration::from_secs(base_s.saturating_add(grace_s))
    }

    async fn run_models_command(&self) -> Result<std::process::Output, ProviderError> {
        run_models_command(&self.config.program).await
    }

    async fn execute_headless(
        &self,
        model: &str,
        prompt: &str,
        schema: &serde_json::Value,
        stream_mode: StreamMode<'_>,
        cancel: &CancellationToken,
    ) -> Result<HeadlessOutcome, ProviderError> {
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }

        let temp_dir = TempDirGuard::create().map_err(|err| {
            ProviderError::Unavailable(format!("antigravity: failed to create temp dir: {err}"))
        })?;
        let schema_path = temp_dir.path().join("schema.json");
        let schema_bytes = serde_json::to_vec(schema).map_err(|err| {
            ProviderError::Protocol(format!("antigravity: schema serialize failed: {err}"))
        })?;
        std::fs::write(&schema_path, schema_bytes).map_err(|err| {
            ProviderError::Unavailable(format!("antigravity: failed to write schema.json: {err}"))
        })?;

        let timeout_arg = format!("{}s", self.config.print_timeout_s);
        let mut cmd = Command::new(&self.config.program);
        cmd.current_dir(temp_dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .arg("-p")
            .arg(prompt)
            .arg("--output-format")
            .arg("stream-json")
            .arg("--json-schema")
            .arg(&schema_path)
            .arg("--model")
            .arg(model)
            .arg("--print-timeout")
            .arg(&timeout_arg);

        let mut child = spawn_with_retry(&mut cmd).await.map_err(|err| {
            ProviderError::Unavailable(format!(
                "antigravity: failed to spawn `{}`: {err}",
                self.config.program
            ))
        })?;

        let stdout = child.stdout.take().ok_or_else(|| {
            ProviderError::Protocol("antigravity: missing piped stdout".to_string())
        })?;
        let stderr = child.stderr.take();
        let stderr_task = tokio::spawn(async move {
            let Some(mut err_pipe) = stderr else {
                return String::new();
            };
            let mut buf = Vec::with_capacity(1024);
            let mut limited = (&mut err_pipe).take(STDERR_CAP_BYTES as u64);
            let _ = limited.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).trim().to_string()
        });

        let wall_timeout = self.wall_timeout();
        let deadline = tokio::time::Instant::now() + wall_timeout;
        let mut lines = BufReader::new(stdout).lines();
        let mut result_event: Option<AgyResult> = None;
        let mut accumulated_deltas = String::new();
        let mut narration_extractor =
            matches!(stream_mode, StreamMode::Narration(_)).then(NarrationStreamExtractor::new);

        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    kill_child(&mut child, stderr_task).await;
                    return Err(ProviderError::Cancelled);
                }
                _ = tokio::time::sleep_until(deadline) => {
                    kill_child(&mut child, stderr_task).await;
                    return Err(ProviderError::Timeout {
                        ms: wall_timeout.as_millis() as u64,
                    });
                }
                next_line = lines.next_line() => {
                    match next_line {
                        Ok(Some(line)) => {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            let Ok(event) = serde_json::from_str::<AgyStreamEvent>(trimmed) else {
                                tracing::debug!(
                                    target: "story_provider::antigravity",
                                    "ignoring non-JSON stdout line from agy"
                                );
                                continue;
                            };
                            match event {
                                AgyStreamEvent::StepUpdate { step_update } => {
                                    if step_update.step_type == "agent_response"
                                        && let Some(delta) = step_update.text_delta
                                        && !delta.is_empty()
                                    {
                                        accumulated_deltas.push_str(&delta);
                                        let chunk = match &stream_mode {
                                            StreamMode::None => None,
                                            StreamMode::Raw(sink) => Some((sink, delta)),
                                            StreamMode::Narration(sink) => {
                                                let text = narration_extractor
                                                    .as_mut()
                                                    .map(|ex| ex.feed(&delta))
                                                    .unwrap_or_default();
                                                (!text.is_empty()).then_some((sink, text))
                                            }
                                        };
                                        if let Some((sink, text)) = chunk {
                                            tokio::select! {
                                                biased;
                                                _ = cancel.cancelled() => {
                                                    kill_child(&mut child, stderr_task).await;
                                                    return Err(ProviderError::Cancelled);
                                                }
                                                _ = tokio::time::sleep_until(deadline) => {
                                                    kill_child(&mut child, stderr_task).await;
                                                    return Err(ProviderError::Timeout {
                                                        ms: wall_timeout.as_millis() as u64,
                                                    });
                                                }
                                                _ = sink.send(WriterEvent::Chunk { text }) => {}
                                            }
                                        }
                                    }
                                }
                                AgyStreamEvent::Result { result } => {
                                    result_event = Some(result);
                                }
                                AgyStreamEvent::Init | AgyStreamEvent::Unknown => {}
                            }
                        }
                        Ok(None) => break,
                        Err(err) => {
                            kill_child(&mut child, stderr_task).await;
                            return Err(ProviderError::Protocol(format!(
                                "antigravity: stdout read failed: {err}"
                            )));
                        }
                    }
                }
            }
        }

        let status = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                kill_child(&mut child, stderr_task).await;
                return Err(ProviderError::Cancelled);
            }
            _ = tokio::time::sleep_until(deadline) => {
                kill_child(&mut child, stderr_task).await;
                return Err(ProviderError::Timeout {
                    ms: wall_timeout.as_millis() as u64,
                });
            }
            res = child.wait() => {
                res.map_err(|err| {
                    ProviderError::Protocol(format!("antigravity: wait failed: {err}"))
                })?
            }
        };

        // The pipes die with the child; a descendant holding them must not
        // hold this open. The text is only ever surfaced, never logged whole.
        let mut stderr_task = stderr_task;
        let stderr_text = match tokio::time::timeout(STDERR_DRAIN_TIMEOUT, &mut stderr_task).await {
            Ok(joined) => joined.unwrap_or_default(),
            Err(_elapsed) => {
                stderr_task.abort();
                String::new()
            }
        };
        if !status.success() {
            tracing::warn!(
                target: "story_provider::antigravity",
                exit_code = ?status.code(),
                stderr_bytes = stderr_text.len(),
                "agy exited with an error"
            );
        }

        let Some(result) = result_event else {
            return Err(ProviderError::Protocol(
                "antigravity: no result event".to_string(),
            ));
        };
        if !status.success() && result.status == "SUCCESS" {
            return Err(ProviderError::Protocol(format!(
                "antigravity: exited with {status:?} after a SUCCESS result"
            )));
        }

        map_terminal_result(result, accumulated_deltas, &stderr_text)
    }

    async fn run_turn(
        &self,
        request: TurnRequest,
        sink: Option<&Sender<WriterEvent>>,
        cancel: CancellationToken,
    ) -> Result<GeneratedTurnDraft, ProviderError> {
        let model = self.effective_model(&request.model);
        let prompt = build_prompt(&request.messages, JSON_FINAL_INSTRUCTION);
        let schema = request
            .json_schema
            .clone()
            .unwrap_or_else(|| serde_json::json!({"type": "object"}));
        let choice_only = is_choice_only_request(&request);
        let stream_mode = match sink {
            Some(tx) => StreamMode::Narration(tx),
            None => StreamMode::None,
        };

        let outcome = self
            .execute_headless(model, &prompt, &schema, stream_mode, &cancel)
            .await?;

        let raw_json = extract_json_payload(&outcome)?;
        let parsed = if choice_only {
            parse_generated_choices(&raw_json, request.generation_id)?
        } else {
            parse_generated_turn(&raw_json, request.generation_id)?
        };
        let mut draft = parsed.draft;
        if draft.usage.is_none() {
            draft.usage = outcome.usage;
        }
        if let Some(tx) = sink {
            let _ = tx.try_send(WriterEvent::Done {
                usage: draft.usage.clone(),
                finish_reason: Some("stop".to_string()),
            });
        }
        Ok(draft)
    }

    async fn run_translation(
        &self,
        request: TranslationRequest,
        sink: Option<&Sender<WriterEvent>>,
        cancel: CancellationToken,
    ) -> Result<TranslationResult, ProviderError> {
        let model = self.translation_model_name();
        let prompt = build_prompt(&request.messages, PROSE_FINAL_INSTRUCTION);
        let schema = serde_json::json!({"type": "string"});
        let stream_mode = match sink {
            Some(tx) => StreamMode::Raw(tx),
            None => StreamMode::None,
        };

        let outcome = self
            .execute_headless(model, &prompt, &schema, stream_mode, &cancel)
            .await?;

        let text = outcome
            .response
            .or(match outcome.structured_output {
                Some(serde_json::Value::String(s)) => Some(s),
                _ => None,
            })
            .unwrap_or(outcome.accumulated_deltas);

        if let Some(tx) = sink {
            let _ = tx.try_send(WriterEvent::Done {
                usage: outcome.usage.clone(),
                finish_reason: Some("stop".to_string()),
            });
        }

        Ok(TranslationResult {
            text,
            usage: outcome.usage,
        })
    }
}

#[async_trait]
impl crate::provider::LlmProvider for AntigravityProvider {
    fn id(&self) -> &str {
        "antigravity"
    }

    fn model_name(&self) -> &str {
        &self.config.model
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            supports_structured_output: true,
            supports_director: true,
            supports_streaming: true,
            supports_translation: true,
        }
    }

    async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        list_models(self.config.program.clone()).await
    }

    async fn health(&self) -> Result<ProviderHealth, ProviderError> {
        let output = match self.run_models_command().await {
            Ok(out) => out,
            Err(_) => return Ok(ProviderHealth::Unavailable),
        };
        if !output.status.success() {
            return Ok(ProviderHealth::Unavailable);
        }
        if self.config.model.trim().is_empty() {
            return Ok(ProviderHealth::Ready);
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let models = parse_models_output(&stdout);
        if models.iter().any(|slug| slug == self.config.model.trim()) {
            Ok(ProviderHealth::Ready)
        } else {
            Ok(ProviderHealth::Misconfigured)
        }
    }

    async fn generate_turn(
        &self,
        request: TurnRequest,
        cancel: CancellationToken,
    ) -> Result<GeneratedTurnDraft, ProviderError> {
        self.run_turn(request, None, cancel).await
    }

    async fn generate_turn_stream(
        &self,
        request: TurnRequest,
        sink: Sender<WriterEvent>,
        cancel: CancellationToken,
    ) -> Result<GeneratedTurnDraft, ProviderError> {
        self.run_turn(request, Some(&sink), cancel).await
    }

    async fn direct(
        &self,
        request: DirectorRequest,
        cancel: CancellationToken,
    ) -> Result<DirectorPlan, ProviderError> {
        let model = self.effective_model(&request.model);
        let prompt = build_prompt(&request.messages, JSON_FINAL_INSTRUCTION);
        let schema = request
            .json_schema
            .clone()
            .unwrap_or_else(|| serde_json::json!({"type": "object"}));

        let outcome = self
            .execute_headless(model, &prompt, &schema, StreamMode::None, &cancel)
            .await?;
        let raw_json = extract_json_payload(&outcome)?;
        serde_json::from_str::<DirectorPlan>(&raw_json).map_err(|err| {
            ProviderError::InvalidGeneration(format!("antigravity director plan: {err}"))
        })
    }

    async fn write_stream(
        &self,
        request: WriterRequest,
        sink: Sender<WriterEvent>,
        cancel: CancellationToken,
    ) -> Result<WriterFinish, ProviderError> {
        let model = self.effective_model(&request.model);
        let prompt = build_prompt(&request.messages, PROSE_FINAL_INSTRUCTION);
        let schema = serde_json::json!({"type": "string"});

        let outcome = self
            .execute_headless(model, &prompt, &schema, StreamMode::Raw(&sink), &cancel)
            .await?;

        let full_text = outcome
            .response
            .filter(|s| !s.is_empty())
            .or(match outcome.structured_output {
                Some(serde_json::Value::String(s)) if !s.is_empty() => Some(s),
                _ => None,
            })
            .unwrap_or(outcome.accumulated_deltas);

        let finish_reason = Some("stop".to_string());
        let _ = sink.try_send(WriterEvent::Done {
            usage: outcome.usage.clone(),
            finish_reason: finish_reason.clone(),
        });

        Ok(WriterFinish {
            generation_id: request.generation_id,
            full_text,
            usage: outcome.usage,
            finish_reason,
        })
    }

    async fn translate(
        &self,
        request: TranslationRequest,
        cancel: CancellationToken,
    ) -> Result<TranslationResult, ProviderError> {
        self.run_translation(request, None, cancel).await
    }

    async fn translate_stream(
        &self,
        request: TranslationRequest,
        sink: Sender<WriterEvent>,
        cancel: CancellationToken,
    ) -> Result<TranslationResult, ProviderError> {
        self.run_translation(request, Some(&sink), cancel).await
    }
}

enum StreamMode<'a> {
    None,
    Raw(&'a Sender<WriterEvent>),
    Narration(&'a Sender<WriterEvent>),
}

async fn kill_child(
    child: &mut tokio::process::Child,
    stderr_task: tokio::task::JoinHandle<String>,
) {
    let _ = child.kill().await;
    let _ = child.wait().await;
    stderr_task.abort();
}

async fn spawn_with_retry(cmd: &mut Command) -> std::io::Result<tokio::process::Child> {
    for attempt in 0..5 {
        match cmd.spawn() {
            Ok(child) => return Ok(child),
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 4 => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(err) => return Err(err),
        }
    }
    cmd.spawn()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn create() -> std::io::Result<Self> {
        let dir = std::env::temp_dir().join(format!("storytui-agy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum AgyStreamEvent {
    Init,
    StepUpdate {
        step_update: AgyStepUpdate,
    },
    Result {
        result: AgyResult,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize)]
struct AgyStepUpdate {
    #[serde(default)]
    step_type: String,
    #[serde(default)]
    text_delta: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AgyResult {
    #[serde(default)]
    status: String,
    #[serde(default)]
    response: Option<String>,
    #[serde(default)]
    structured_output: Option<serde_json::Value>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    usage: Option<AgyUsage>,
}

#[derive(Debug, Deserialize)]
struct AgyUsage {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
}

impl AgyUsage {
    fn into_token_usage(self) -> Option<TokenUsage> {
        if self.input_tokens.is_none()
            && self.output_tokens.is_none()
            && self.total_tokens.is_none()
        {
            return None;
        }
        let input = self.input_tokens.unwrap_or(0);
        let output = self.output_tokens.unwrap_or(0);
        let total = self
            .total_tokens
            .unwrap_or_else(|| input.saturating_add(output));
        Some(TokenUsage {
            prompt_tokens: u32::try_from(input).unwrap_or(u32::MAX),
            completion_tokens: u32::try_from(output).unwrap_or(u32::MAX),
            total_tokens: u32::try_from(total).unwrap_or(u32::MAX),
        })
    }
}

struct HeadlessOutcome {
    response: Option<String>,
    structured_output: Option<serde_json::Value>,
    usage: Option<TokenUsage>,
    accumulated_deltas: String,
}

fn map_terminal_result(
    result: AgyResult,
    accumulated_deltas: String,
    stderr_text: &str,
) -> Result<HeadlessOutcome, ProviderError> {
    match result.status.as_str() {
        "SUCCESS" => Ok(HeadlessOutcome {
            response: result.response,
            structured_output: result.structured_output,
            usage: result.usage.and_then(AgyUsage::into_token_usage),
            accumulated_deltas,
        }),
        "ERROR" => {
            let detail = result
                .error
                .filter(|s| !s.trim().is_empty())
                .or_else(|| (!stderr_text.is_empty()).then(|| stderr_text.to_string()))
                .unwrap_or_else(|| "antigravity: error".to_string());
            Err(ProviderError::Unavailable(single_line(&detail)))
        }
        "CANCELED" => Err(ProviderError::Cancelled),
        other => Err(ProviderError::Protocol(format!(
            "antigravity status {other}"
        ))),
    }
}

/// One line, at most 300 chars: the detail reaches the player's screen.
fn single_line(text: &str) -> String {
    let mut line: String = text
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if line.chars().count() > 300 {
        line = line.chars().take(300).collect();
    }
    line
}

fn extract_json_payload(outcome: &HeadlessOutcome) -> Result<String, ProviderError> {
    if let Some(obj @ serde_json::Value::Object(_)) = &outcome.structured_output {
        return serde_json::to_string(obj).map_err(|err| {
            ProviderError::InvalidGeneration(format!("antigravity structured output: {err}"))
        });
    }
    let raw = outcome
        .response
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&outcome.accumulated_deltas);
    Ok(strip_json_fences(raw).to_string())
}

fn strip_json_fences(input: &str) -> &str {
    let trimmed = input.trim();
    let Some(after_open) = trimmed.strip_prefix("```") else {
        return trimmed;
    };
    let body = if let Some(newline_idx) = after_open.find('\n') {
        &after_open[newline_idx + 1..]
    } else if let Some(rest) = after_open.strip_prefix("json") {
        rest
    } else {
        after_open
    };
    body.trim().strip_suffix("```").unwrap_or(body).trim()
}

fn build_prompt(messages: &[ChatMessage], final_instruction: &str) -> String {
    let mut parts: Vec<String> = messages
        .iter()
        .map(|msg| {
            let heading = match msg.role.as_str() {
                "system" => "지침",
                "user" => "사용자",
                "assistant" => "이야기",
                other => other,
            };
            format!("## {heading}\n{}", msg.content)
        })
        .collect();
    parts.push(final_instruction.to_string());
    parts.join("\n\n")
}

/// Runs `<program> models` and returns the slugs, without a configured model.
pub async fn list_models(program: impl Into<String>) -> Result<Vec<String>, ProviderError> {
    let program = program.into();
    let output = run_models_command(&program).await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            format!("antigravity: models failed with status {}", output.status)
        } else {
            stderr
        };
        return Err(ProviderError::Unavailable(detail));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_models_output(&stdout))
}

async fn run_models_command(program: &str) -> Result<std::process::Output, ProviderError> {
    let mut cmd = Command::new(program);
    cmd.arg("models")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = spawn_with_retry(&mut cmd).await.map_err(|err| {
        ProviderError::Unavailable(format!("antigravity: failed to spawn `{program}`: {err}"))
    })?;
    tokio::time::timeout(PROBE_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| ProviderError::Timeout {
            ms: PROBE_TIMEOUT.as_millis() as u64,
        })?
        .map_err(|err| {
            ProviderError::Unavailable(format!(
                "antigravity: failed to run `{program}` models: {err}"
            ))
        })
}

fn parse_models_output(stdout: &str) -> Vec<String> {
    let mut slugs = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(slug) = trimmed.split_whitespace().next()
            && !slugs.iter().any(|existing| existing == slug)
        {
            slugs.push(slug.to_string());
        }
    }
    slugs
}

fn is_choice_only_request(request: &TurnRequest) -> bool {
    request
        .json_schema
        .as_ref()
        .and_then(|schema| schema.get("properties"))
        .and_then(serde_json::Value::as_object)
        .is_some_and(|properties| properties.len() == 1 && properties.contains_key("choices"))
}
