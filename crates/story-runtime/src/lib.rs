pub mod automation;
pub mod greetings;
pub mod saves;

use story_core::engine_cmd::EngineCommand;
use story_model::{
    DirectorRequest, DomainErrorView, ProviderError, TranslationRequest, TurnRequest, WriterEvent,
    WriterRequest, uuid::Uuid,
};
use story_provider::LlmProvider;
use tokio::sync::mpsc::{Receiver, Sender};
use tokio_util::sync::CancellationToken;

pub enum Stage {
    Turn(TurnRequest),
    Director(DirectorRequest),
    Writer(WriterRequest),
    Translation(TranslationRequest),
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StageModels {
    pub director: String,
    pub writer: String,
    pub choice: String,
    pub translator: String,
}

impl StageModels {
    pub fn apply(&self, stage: &mut Stage, choice_refresh: bool) {
        let (target, model) = match stage {
            Stage::Director(request) => (&mut request.model, &self.director),
            Stage::Writer(request) => (&mut request.model, &self.writer),
            Stage::Turn(request) if choice_refresh => (&mut request.model, &self.choice),
            Stage::Turn(request) => (&mut request.model, &self.writer),
            Stage::Translation(_) => return,
        };
        if !model.trim().is_empty() {
            *target = model.trim().to_owned();
        }
    }
}

pub fn failed(generation_id: Uuid) -> EngineCommand {
    EngineCommand::ProviderFailed {
        generation_id,
        error: DomainErrorView {
            code: "provider_failed".into(),
            title_ko: "생성에 실패했어요".into(),
            message_ko: "모델 연결과 설정을 확인하고 다시 시도해 주세요.".into(),
            recoverable: true,
        },
    }
}

pub async fn run_stage(
    provider: &dyn LlmProvider,
    generation_id: Uuid,
    stage: Stage,
    stream: bool,
    events: Sender<WriterEvent>,
    cancel: CancellationToken,
) -> EngineCommand {
    let streaming = stream && provider.capabilities().supports_streaming;
    let work = async {
        match stage {
            Stage::Turn(request) => {
                let result = if streaming {
                    provider
                        .generate_turn_stream(request, events, cancel.clone())
                        .await
                } else {
                    provider.generate_turn(request, cancel.clone()).await
                };
                result.map(|draft| {
                    if draft.generation_id != generation_id {
                        return failed(generation_id);
                    }
                    EngineCommand::AcceptGeneration {
                        draft: Box::new(draft),
                    }
                })
            }
            Stage::Director(request) => match provider.direct(request, cancel.clone()).await {
                Ok(plan) => Ok(EngineCommand::AcceptDirectorPlan {
                    generation_id,
                    plan: Box::new(plan),
                }),
                Err(ProviderError::InvalidGeneration(_)) => {
                    Ok(EngineCommand::FallbackToSinglePass { generation_id })
                }
                Err(error) => Err(error),
            },
            Stage::Writer(request) => provider
                .write_stream(request, events, cancel.clone())
                .await
                .map(|finish| {
                    if finish.generation_id != generation_id {
                        return failed(generation_id);
                    }
                    EngineCommand::AcceptWriterFinish {
                        finish: Box::new(finish),
                    }
                }),
            Stage::Translation(request) => {
                let result = if streaming && provider.capabilities().supports_translation {
                    provider
                        .translate_stream(request, events, cancel.clone())
                        .await
                } else {
                    provider.translate(request, cancel.clone()).await
                };
                match result {
                    Ok(result) if !result.text.trim().is_empty() => {
                        Ok(EngineCommand::AcceptTranslation {
                            generation_id,
                            text: result.text,
                        })
                    }
                    Err(ProviderError::Cancelled) => Err(ProviderError::Cancelled),
                    _ => Ok(EngineCommand::TranslationFailed {
                        generation_id,
                        reason: "translation unavailable".into(),
                    }),
                }
            }
        }
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => EngineCommand::CancelGeneration { generation_id },
        result = work => match result {
            Ok(command) => command,
            Err(ProviderError::Cancelled) => EngineCommand::CancelGeneration { generation_id },
            Err(error) => {
                let (code, title) = match error {
                    ProviderError::Unavailable(detail) if detail.starts_with("authorization revoked") => {
                        ("provider_signed_out", "로그인이 해제되었어요")
                    }
                    ProviderError::Unavailable(_) => ("provider_unavailable", "모델 서버에 연결할 수 없어요"),
                    ProviderError::Loading(_) => ("provider_loading", "모델을 불러오는 중이에요"),
                    ProviderError::Timeout { .. } => ("provider_timeout", "모델 응답 시간이 초과됐어요"),
                    ProviderError::InvalidGeneration(_) => ("invalid_generation", "모델 응답 형식을 이해하지 못했어요"),
                    ProviderError::Protocol(_) => ("provider_protocol", "모델 서버의 응답을 확인해 주세요"),
                    ProviderError::UnsupportedCapability(_) => ("provider_unsupported", "이 모델이 지원하지 않는 작업이에요"),
                    ProviderError::Quota { .. } => ("provider_quota", "구독 사용량 한도에 도달했어요"),
                    ProviderError::Cancelled => unreachable!(),
                };
                let message_ko = if code == "provider_quota" {
                    "구독의 사용량이 모두 닳았거나 플랜 사용이 꺼졌어요. 잠시 뒤 다시 시도하거나 설정에서 다른 엔진을 선택해 주세요."
                } else if code == "provider_signed_out" {
                    "설정에서 계정을 다시 연결한 뒤 이어가 주세요."
                } else {
                    "모델 연결과 설정을 확인하고 다시 시도해 주세요."
                };
                EngineCommand::ProviderFailed { generation_id, error: DomainErrorView { code: code.into(), title_ko: title.into(), message_ko: message_ko.into(), recoverable: true } }
            }
        }
    }
}

pub async fn pump_writer_events<T>(
    mut events: Receiver<WriterEvent>,
    work: impl Future<Output = T>,
    mut chunk: impl FnMut(String),
) -> T {
    let mut emit = |event| match event {
        WriterEvent::Chunk { text } => chunk(text),
        WriterEvent::Error { detail } => tracing::warn!(%detail, "writer stream soft error"),
        WriterEvent::Done { .. } => {}
    };
    tokio::pin!(work);
    let result = loop {
        tokio::select! {
            result = &mut work => break result,
            event = events.recv() => match event {
                Some(event) => emit(event),
                None => return work.await,
            },
        }
    };
    while let Ok(event) = events.try_recv() {
        emit(event);
    }
    result
}
