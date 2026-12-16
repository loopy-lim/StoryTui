//! Media playback preview and narration speech synthesis controls.

use nsh_base::theme;
use nsh_core::{
    audio::{AudioEvent, PlayerSettings},
    prelude::*,
};
use story_assets::Asset;
use url::Url;

use crate::store::Store;
use crate::ui::{
    Tone, border_subtle, callout, card, field, primary_button, secondary_button, section_title,
    subtle_card, surface_subtle, text_input,
};

pub(super) fn preview(store: Store, asset: &Asset) -> impl IntoElement {
    let storage = store.assets();
    let hash = asset.content_hash.clone();
    let is_video = asset.mime.starts_with("video/");
    let source = signal(None::<String>);
    let status = signal("파일 확인 중…".to_owned());
    spawn(async move {
        let url = blocking(move || {
            let file = storage.ok()?.verified_path(&hash).ok()?;
            Url::from_file_path(file).ok().map(String::from)
        })
        .await
        .ok()
        .flatten();
        if let Some(url) = url {
            status.set("재생할 준비가 됐어요.".into());
            source.set(Some(url));
        } else {
            status.set("원본 파일이 없거나 내용이 변경됐어요.".into());
        }
    });
    card()
        .gap_3()
        .child(dynamic(move || {
            let mut body = view()
                .rounded_lg()
                .border_1()
                .border_color(border_subtle)
                .bg(surface_subtle)
                .overflow_hidden();
            if let Some(url) = source.get() {
                if is_video {
                    body = body.child(
                        video(url)
                            .paused(true)
                            .controls(true)
                            .volume(0.7)
                            .w_full()
                            .h(px(240.0))
                            .on_error(move |_: &str| {
                                status.set("이 기기에서는 영상을 재생할 수 없어요.".into())
                            }),
                    );
                } else {
                    body = body.p_2p5().child(audio_controls(url, status));
                }
            }
            body
        }))
        .child(
            text(move || status.get())
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
}

pub(super) fn speech(store: Store) -> impl IntoElement {
    use story_tts::{TtsConfig, TtsService, openai::OpenAiTtsBackend};
    let mut section = view().gap_2p5().child(section_title("최근 본문 낭독"));
    let narration = store
        .history()
        .pop()
        .map(|v| story_tts::text::speakable_text(&v.narration))
        .unwrap_or_default();
    let mut box_card = card().gap_3();

    if cfg!(target_os = "macos") {
        let local = stored(TtsService::new(TtsConfig {
            enabled: true,
            ..Default::default()
        }));
        let prose = narration.clone();
        box_card = box_card.child(
            view()
                .flex_row()
                .flex_wrap()
                .gap_2()
                .child(secondary_button("이 기기에서 읽기", move || {
                    let service = local.with(|service| service.clone());
                    let text = prose.clone();
                    spawn(async move {
                        service.speak(text).await;
                    });
                }))
                .child(secondary_button("낭독 멈추기", move || {
                    let service = local.with(|service| service.clone());
                    spawn(async move {
                        service.stop().await;
                    });
                })),
        );
    }

    let settings = store.settings();
    if settings.mode != "server" {
        if !cfg!(target_os = "macos") {
            return section.child(
                subtle_card().child(
                    text("서버 모드에서 음성 합성을 사용할 수 있어요.")
                        .text_sm()
                        .text_color(move || theme().muted_foreground),
                ),
            );
        }
        return section.child(box_card);
    }

    let endpoint = crate::settings::provider_config(&settings).base_url;
    let Ok(url) = Url::parse(&endpoint) else {
        return section.child(box_card);
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https"
            || (url.scheme() == "http" && story_provider::is_loopback_base_url(&endpoint)))
    {
        return section.child(box_card);
    }

    let model = signal(TtsConfig::default().openai_model);
    let status = signal(String::new());
    let waiting = signal(false);
    let audio = signal(None::<String>);
    let guard = stored(None::<tempfile::TempDir>);

    box_card = box_card
        .child(callout(
            Tone::Neutral,
            format!(
                "합성을 누르면 최근 본문을 {endpoint} 서버에 보냅니다. 창을 닫으면 임시 음성을 삭제합니다."
            ),
        ))
        .child(field(
            "음성 모델 ID",
            None,
            text_input(
                "음성 모델 ID",
                move || model.get(),
                move |s: &str| model.set(s.to_owned()),
            ),
        ))
        .child(view().self_start().child(primary_button(
            "서버로 보내 합성",
            move || waiting.get() || model.get().trim().is_empty(),
            move || {
                waiting.set(true);
                audio.set(None);
                status.set("목소리를 만드는 중…".into());
                let config = TtsConfig {
                    base_url: endpoint.clone(),
                    openai_model: model.get_untracked().trim().into(),
                    ..Default::default()
                };
                let prose = narration.clone();
                spawn(async move {
                    let result = OpenAiTtsBackend::new(config).synthesize(&prose).await;
                    let staged = match result {
                        Ok(bytes) if !bytes.is_empty() => blocking(move || {
                            let dir = tempfile::tempdir().ok()?;
                            let path = dir.path().join("speech.mp3");
                            std::fs::write(&path, bytes).ok()?;
                            Some((dir, Url::from_file_path(path).ok()?.to_string()))
                        })
                        .await
                        .ok()
                        .flatten(),
                        _ => None,
                    };
                    waiting.set(false);
                    if let Some((dir, url)) = staged {
                        guard.with(|slot| *slot = Some(dir));
                        status.set("합성 완료".into());
                        audio.set(Some(url));
                    } else {
                        status.set("합성하지 못했어요. 서버의 음성 모델을 확인해 주세요.".into());
                    }
                });
            },
        )))
        .child(dynamic(move || {
            view().child(audio.get().map(|url| audio_controls(url, status)))
        }))
        .child(when(
            move || !status.with(String::is_empty),
            move || callout(Tone::Neutral, move || status.get()),
        ));

    section = section.child(box_card);
    section
}

fn audio_controls(url: String, status: Signal<String>) -> impl IntoElement {
    let (sender, mut commands) = tokio::sync::mpsc::channel::<bool>(4);
    let pause = sender.clone();
    spawn(async move {
        let mut settings = PlayerSettings::default();
        settings.volume = 0.7;
        let mut player = audio_player(&url, settings);
        loop {
            tokio::select! {
                cmd = commands.recv() => match cmd { Some(true) => player.play(), Some(false) => player.pause(), None => break },
                event = player.next() => match event {
                    Some(AudioEvent::Playing) => status.set("재생 중".into()),
                    Some(AudioEvent::Paused) => status.set("일시 정지".into()),
                    Some(AudioEvent::Ended) => status.set("재생 완료".into()),
                    Some(AudioEvent::Failed { .. }) | None => { status.set("이 기기에서는 소리를 재생할 수 없어요.".into()); break; }
                    _ => {}
                }
            }
        }
        player.close();
    });
    view()
        .flex_row()
        .flex_wrap()
        .gap_2()
        .child(secondary_button("재생", move || {
            let _ = sender.try_send(true);
        }))
        .child(secondary_button("일시 정지", move || {
            let _ = pause.try_send(false);
        }))
}
