use super::{select_setting, text_setting};
use crate::settings::{ApiKey, Settings};
use crate::store::Store;
use crate::ui::{
    Tone, border_subtle, callout, card, danger_ghost_button, disclosure_row, field, primary_button,
    secondary_button, segmented_tabs, separator, subtle_card, surface_subtle, text_input,
};
use nsh_base::theme;
use nsh_core::prelude::*;

pub(super) fn api_key(
    store: Store,
    label: &'static str,
    key: fn(&mut Settings) -> &mut ApiKey,
) -> impl IntoElement {
    let draft = signal(None::<String>);
    let commit = move || {
        if let Some(value) = draft.get_untracked() {
            let mut settings = store.settings();
            key(&mut settings).0 = value.trim().into();
            store.apply_settings(settings);
            draft.set(None);
        }
    };
    field(
        label,
        Some("이 앱을 종료하거나 서버 주소를 바꾸면 지워져요. 원격 서버에는 HTTPS를 사용하세요."),
        text_input(
            "API 키 · 선택",
            move || {
                draft
                    .get()
                    .unwrap_or_else(|| key(&mut store.settings()).0.clone())
            },
            move |v| draft.set(Some(v.to_owned())),
        )
        .masked(true)
        .on_submit(move |_: &str| commit())
        .on_blur(commit),
    )
}

pub(super) fn profiles(store: Store) -> impl IntoElement {
    let open = signal(false);
    let name = signal(String::new());
    let status = signal(String::new());
    let deleting = signal(None::<String>);
    card()
        .gap_3()
        .child(disclosure_row(
            "모델 프리셋",
            move || {
                let count = store.settings().profiles.len();
                if count == 0 {
                    "자주 쓰는 서버·모델 조합을 이름으로 저장해 두고 전환할 수 있어요.".to_owned()
                } else {
                    format!("저장된 프리셋 {count}개")
                }
            },
            move || {
                if open.get() {
                    "모델 프리셋 접기"
                } else {
                    "모델 프리셋 관리"
                }
            },
            move || open.update(|v| *v = !*v),
        ))
        .child(when(
            move || open.get(),
            move || {
                view()
                    .gap_3()
                    .child(separator())
                    .child(
                        text("서버 주소, 역할별 모델, 집필 과정, 온도와 이미지 설정을 함께 저장합니다. API 키는 저장하지 않아요.")
                            .text_xs()
                            .line_height(px(18.0))
                            .text_color(move || theme().muted_foreground),
                    )
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                text_input(
                                    "프리셋 이름",
                                    move || name.get(),
                                    move |v| name.set(v.into()),
                                )
                                .flex_1()
                                .min_w(px(160.0)),
                            )
                            .child(primary_button(
                                "현재 설정 저장",
                                move || name.get().trim().is_empty(),
                                move || {
                                    let mut s = store.settings();
                                    match s.save_profile(&name.get_untracked()) {
                                        Ok(()) => {
                                            store.apply_settings(s);
                                            name.set(String::new());
                                            status.set("프리셋을 추가했어요.".into());
                                        }
                                        Err(message) => status.set(message.into()),
                                    }
                                },
                            )),
                    )
                    .child(when(
                        move || !status.with(String::is_empty),
                        move || callout(Tone::Neutral, move || status.get()),
                    ))
                    .child(dynamic(move || {
                        let mut list = view().gap_2();
                        for profile in store.settings().profiles {
                            let id = profile.name.clone();
                            let label = id.clone();
                            list = list.child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(border_subtle)
                                    .bg(surface_subtle)
                                    .px_3()
                                    .py_2()
                                    .child(secondary_button(
                                        format!("{} 불러오기", profile.name),
                                        move || {
                                            let mut s = store.settings();
                                            s.load_profile(&profile);
                                            store.apply_settings(s);
                                            deleting.set(None);
                                            status.set(format!(
                                                "{} 적용됨 · 서버 주소와 키를 확인하세요.",
                                                profile.name
                                            ));
                                        },
                                    ))
                                    .child(danger_ghost_button(
                                        move || {
                                            if deleting.get().as_ref() == Some(&label) {
                                                "삭제 확정"
                                            } else {
                                                "삭제"
                                            }
                                        },
                                        move || {
                                            if deleting.get_untracked().as_ref() != Some(&id) {
                                                deleting.set(Some(id.clone()));
                                                return;
                                            }
                                            let mut s = store.settings();
                                            s.profiles.retain(|p| p.name != id);
                                            store.apply_settings(s);
                                            deleting.set(None);
                                            status.set("프리셋을 삭제했어요.".into());
                                        },
                                    )),
                            );
                        }
                        list
                    }))
            },
        ))
}

fn image_models(store: Store) -> impl IntoElement {
    let busy = signal(false);
    let report = signal(None::<(String, bool, Result<Vec<String>, &'static str>)>);
    subtle_card()
        .gap_2p5()
        .child(view().self_start().child(primary_button(
            move || {
                if busy.get() {
                    "목록 확인 중…"
                } else {
                    "이미지 서버 모델 목록"
                }
            },
            move || busy.get() || store.settings().images.base_url.trim().is_empty(),
            move || {
                let settings = store.settings();
                busy.set(true);
                report.set(None);
                spawn(async move {
                    let images = settings.images;
                    let result = images.list_models(&settings.image_key.0).await;
                    report.set(Some((images.base_url, images.webui, result)));
                    busy.set(false);
                });
            },
        )))
        .child(dynamic(move || {
            let mut list = view().gap_2();
            if let Some((url, webui, result)) = report.get() {
                let images = store.settings().images;
                if images.base_url != url || images.webui != webui {
                    return list;
                }
                list = match result {
                    Ok(ids) => list.child(super::model_picker(store, ids, |s| &mut s.images.model)),
                    Err(error) => list.child(callout(Tone::Danger, error)),
                };
            }
            list
        }))
}

pub(crate) fn image_settings(store: Store) -> impl IntoElement {
    view()
        .gap_3p5()
        .child(segmented_tabs(
            vec![(false, "OpenAI 호환"), (true, "SD WebUI")],
            move || store.settings().images.webui,
            move |webui| {
                let mut s = store.settings();
                if s.images.webui != webui {
                    s.images.webui = webui;
                    s.images.base_url = if webui {
                        "http://127.0.0.1:7860".into()
                    } else {
                        String::new()
                    };
                    s.images.model = if webui {
                        String::new()
                    } else {
                        "gpt-image-1".into()
                    };
                    s.image_key = Default::default();
                    store.apply_settings(s);
                }
            },
        ))
        .child(super::endpoint_setting(
            store,
            "이미지 서버 주소",
            "https://api.openai.com/v1",
            |s| s.images.base_url.clone(),
            |s, v| s.images.base_url = v,
        ))
        .child(api_key(store, "이미지 서버 API 키", |s| {
            &mut s.image_key
        }))
        .child(text_setting(
            store,
            "이미지 모델 / 체크포인트",
            "WebUI는 비우면 현재 체크포인트 사용",
            |s| s.images.model.clone(),
            |s, v| s.images.model = v,
        ))
        .child(image_models(store))
        .child(select_setting(
            store,
            "이미지 크기",
            Some("모델에서 지원하는 크기를 선택하세요."),
            crate::images::SIZES.iter().map(|&v| (v, v)).collect(),
            |s| s.images.size.clone(),
            |s, v| s.images.size = v.into(),
        ))
        .child(text_setting(
            store,
            "공통 스타일",
            "예: 수채화, 부드러운 오후 햇빛",
            |s| s.images.style.clone(),
            |s, v| s.images.style = v,
        ))
        .child(when(
            move || store.settings().images.webui,
            move || {
                view()
                    .gap_3()
                    .child(text_setting(
                        store,
                        "네거티브 프롬프트",
                        "제외할 요소",
                        |s| s.images.negative.clone(),
                        |s, v| s.images.negative = v,
                    ))
                    .child(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .gap_3()
                            .child(view().flex_1().min_w(px(110.0)).child(text_setting(
                                store,
                                "스텝",
                                "1~100",
                                |s| s.images.steps.clone(),
                                |s, v| s.images.steps = v,
                            )))
                            .child(view().flex_1().min_w(px(110.0)).child(text_setting(
                                store,
                                "CFG",
                                "1~30",
                                |s| s.images.cfg.clone(),
                                |s, v| s.images.cfg = v,
                            )))
                            .child(view().flex_1().min_w(px(110.0)).child(text_setting(
                                store,
                                "시드",
                                "-1이면 무작위",
                                |s| s.images.seed.clone(),
                                |s, v| s.images.seed = v,
                            ))),
                    )
            },
        ))
}
