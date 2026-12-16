//! Asset gallery modal: inspect pack images/media, edit metadata, and place inline illustrations.

use nsh_base::{button, theme};
use nsh_core::prelude::*;
use story_assets::Asset;

use crate::store::Store;
use crate::ui::motion::{CARD_PRESS_SCALE, FAST};
use crate::ui::{
    Tone, accent_button, border_subtle, callout, card, compact_ghost_button, disclosure_row, field,
    ghost_button, modal_page, primary_button, secondary_button, section_title, segmented_tabs,
    separator, subtle_card, surface_subtle, text_input, textarea,
};

pub(super) fn illustration(store: Store, hash: String, alt: String) -> impl IntoElement {
    let source = store.thumbnail(hash);
    view()
        .gap_1p5()
        .child(dynamic(move || {
            let mut frame = view()
                .rounded_xl()
                .border_1()
                .border_color(border_subtle)
                .bg(surface_subtle)
                .overflow_hidden();
            if let Some(src) = source.get() {
                frame = frame.child(
                    image(src)
                        .object_fit(ResizeMode::Contain)
                        .w_full()
                        .h(px(240.0)),
                );
            }
            frame
        }))
        .child(
            text(alt)
                .text_xs()
                .italic()
                .text_color(move || theme().muted_foreground),
        )
}

pub(super) fn dialog(store: Store, open: Signal<bool>) -> impl IntoElement {
    let selected = signal(None::<String>);
    let page = signal(0usize);
    let generating = signal(store.image_job.get_untracked().is_some());
    modal_page(
        "에셋 갤러리",
        "닫기",
        move || open.set(false),
        view()
            .gap_4()
            .child(segmented_tabs(
                vec![(false, "보관함"), (true, "이미지 생성")],
                move || generating.get(),
                move |value| generating.set(value),
            ))
            .child(when(
                move || generating.get(),
                move || generator(store, open),
            ))
            .child(when(
                move || !generating.get(),
                move || {
                    view()
                        .gap_3()
                        .child((idiom() != nsh_core::platform::Idiom::Terminal).then(|| {
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(primary_button(
                                    "기기에서 추가…",
                                    move || store.asset_busy(),
                                    move || store.add_asset(),
                                ))
                        }))
                        .child(dynamic(move || {
                            let catalog = store.catalog();
                            let mut list = view().gap_2p5();
                            if let Err(message) = store.assets() {
                                return list.child(callout(Tone::Danger, message));
                            }
                            if let Some(id) = selected.get()
                                && let Some(asset) = catalog.assets.iter().find(|a| a.id == id)
                            {
                                return list
                                    .child(
                                        view()
                                            .self_start()
                                            .child(ghost_button("목록으로", move || {
                                                selected.set(None)
                                            })),
                                    )
                                    .child(detail(store, asset.clone(), open));
                            }
                            if catalog.assets.is_empty() {
                                list = list.child(
                                    subtle_card().child(
                                        text("이 팩에는 아직 에셋이 없어요.")
                                            .text_sm()
                                            .text_color(move || theme().muted_foreground),
                                    ),
                                );
                            }
                            let mut pages = catalog.assets.chunks(8);
                            let count = pages.len();
                            let current = page.get().min(count.saturating_sub(1));
                            if count > 1 {
                                list = list.child(
                                    subtle_card()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .px_3()
                                        .py_1p5()
                                        .child((current > 0).then(|| {
                                            compact_ghost_button("이전", move || {
                                                page.set(current - 1)
                                            })
                                        }))
                                        .child(
                                            text(format!("{} / {count}", current + 1))
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .tabular_nums()
                                                .text_color(move || theme().muted_foreground),
                                        )
                                        .child((current + 1 < count).then(|| {
                                            compact_ghost_button("다음", move || {
                                                page.set(current + 1)
                                            })
                                        })),
                                );
                            }
                            for asset in pages.nth(current).unwrap_or_default() {
                                let id = asset.id.clone();
                                list = list.child(
                                    button()
                                        .on_press(move || selected.set(Some(id.clone())))
                                        .w_full()
                                        .min_h(px(48.0))
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .rounded_xl()
                                        .border_1()
                                        .border_color(move || theme().border)
                                        .bg(move || theme().card)
                                        .px_3p5()
                                        .py_2p5()
                                        .hover(|s| {
                                            s.border_color(move || theme().ring)
                                                .bg(move || theme().accent.opacity(0.45))
                                        })
                                        .active(|s| {
                                            let s = s.opacity(0.84);
                                            if reduce_motion() {
                                                s
                                            } else {
                                                s.scale(CARD_PRESS_SCALE)
                                            }
                                        })
                                        .transition_transform()
                                        .duration(FAST)
                                        .focus_visible(|s| {
                                            s.outline(px(2.0))
                                                .outline_offset(px(2.0))
                                                .outline_color(move || theme().ring)
                                        })
                                        .gap_3()
                                        .child(asset.mime.starts_with("image/").then(|| {
                                            let source =
                                                store.thumbnail(asset.content_hash.clone());
                                            view()
                                                .w(px(56.0))
                                                .h(px(56.0))
                                                .flex_shrink_0()
                                                .rounded_lg()
                                                .border_1()
                                                .border_color(border_subtle)
                                                .overflow_hidden()
                                                .bg(surface_subtle)
                                                .child(dynamic(move || {
                                                    source.get().map(|src| {
                                                        image(src)
                                                            .object_fit(ResizeMode::Cover)
                                                            .w_full()
                                                            .h_full()
                                                    })
                                                }))
                                        }))
                                        .child(
                                            text(format!("{} · {}", asset.name, asset.mime))
                                                .flex_1()
                                                .min_w_0()
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || theme().foreground),
                                        )
                                        .child(
                                            text("›")
                                                .text_base()
                                                .text_color(move || theme().muted_foreground),
                                        ),
                                );
                            }
                            list
                        }))
                },
            )),
    )
}

fn generator(store: Store, open: Signal<bool>) -> impl IntoElement {
    let configure = signal(store.settings().images.base_url.trim().is_empty());
    view()
        .gap_3()
        .child(
            card()
                .gap_3()
                .child(disclosure_row(
                    "이미지 서버",
                    move || {
                        let s = store.settings().images;
                        if s.base_url.trim().is_empty() {
                            "이미지 서버가 아직 설정되지 않았어요.".to_owned()
                        } else {
                            let model = if s.model.trim().is_empty() {
                                "현재 체크포인트"
                            } else {
                                &s.model
                            };
                            format!("{} · {} · {}", s.base_url, model, s.size)
                        }
                    },
                    move || {
                        if configure.get() {
                            "생성 설정 접기"
                        } else {
                            "이미지 생성 설정"
                        }
                    },
                    move || configure.update(|v| *v = !*v),
                ))
                .child(when(
                    move || configure.get(),
                    move || {
                        view()
                            .gap_3()
                            .child(separator())
                            .child(crate::pages::settings::image_settings(store))
                    },
                )),
        )
        .child(
            card()
                .gap_3()
                .child(field(
                    "프롬프트",
                    Some("장면을 직접 쓰거나 최근 본문을 가져와 편집하세요."),
                    textarea(
                        "그릴 장면을 입력하세요",
                        move || store.image_prompt.get(),
                        move |v| store.image_prompt.set(v.into()),
                    ),
                ))
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child(compact_ghost_button("최근 본문 가져오기", move || {
                            if let Some(entry) = store.history().last() {
                                store
                                    .image_prompt
                                    .set(entry.narration.chars().take(4000).collect());
                            }
                        }))
                        .child(compact_ghost_button("비우기", move || {
                            store.image_prompt.set(String::new())
                        })),
                )
                .child(callout(Tone::Neutral, move || {
                    let s = store.settings().images;
                    if s.base_url.trim().is_empty() {
                        return "이미지 서버를 설정하세요. 이야기 서버와 별개입니다.".to_owned();
                    }
                    format!(
                        "{} · {} · {}\n생성을 누르면 프롬프트와 스타일 설정이 이 서버로 전송되며 요금이 발생할 수 있어요.",
                        s.base_url,
                        if s.model.trim().is_empty() {
                            "현재 체크포인트"
                        } else {
                            &s.model
                        },
                        s.size
                    )
                }))
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(primary_button(
                            move || {
                                if store.generated_id.get().is_some() {
                                    "새 이미지 생성"
                                } else {
                                    "이미지 1장 생성"
                                }
                            },
                            move || {
                                store.asset_busy()
                                    || store.image_prompt.get().trim().is_empty()
                                    || store.settings().images.base_url.trim().is_empty()
                            },
                            move || store.generate_image(),
                        ))
                        .child(when(
                            move || store.image_job.get().is_some(),
                            move || ghost_button("생성 취소", move || store.cancel_image()),
                        )),
                )
                .child(when(
                    move || !store.image_status.with(String::is_empty),
                    move || callout(Tone::Neutral, move || store.image_status.get()),
                )),
        )
        .child(dynamic(move || {
            let mut result = view().gap_3();
            if let Some(id) = store.generated_id.get()
                && let Some(asset) = store.catalog().assets.iter().find(|a| a.id == id)
            {
                result = result
                    .child(illustration(
                        store,
                        asset.content_hash.clone(),
                        asset.alt().into(),
                    ))
                    .child(placement(store, asset.clone(), open));
            }
            result
        }))
}

fn sound_preview(store: Store, hash: String) -> impl IntoElement {
    let sound = stored(None::<Sound>);
    let status = signal("짧은 소리만 미리 들을 수 있어요 (5초·8 MiB 이하).".to_owned());
    let playing = signal(false);
    let cancelled = signal(false);
    let stop = move || {
        sound.with(|slot| {
            if let Some(current) = slot.take() {
                current.stop();
            }
        })
    };
    cleanup(stop);
    card()
        .gap_3()
        .child(
            text(move || status.get())
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap_2()
                .child(primary_button(
                    "미리 듣기",
                    move || playing.get(),
                    move || {
                        stop();
                        playing.set(true);
                        cancelled.set(false);
                        let assets = store.assets();
                        let hash = hash.clone();
                        spawn(async move {
                            let bytes = blocking(move || assets.ok()?.read(&hash).ok())
                                .await
                                .ok()
                                .flatten();
                            let loaded = match bytes {
                                Some(bytes) => load_sound(bytes).await.ok(),
                                None => None,
                            };
                            if cancelled.get_untracked() {
                                playing.set(false);
                                return;
                            }
                            if let Some(clip) = loaded {
                                clip.play(0.7, 1.0);
                                sound.with(|slot| *slot = Some(clip));
                                status.set("재생을 요청했어요.".into());
                            } else {
                                status.set("이 기기에서 미리 들을 수 없는 소리예요.".into());
                            }
                            playing.set(false);
                        });
                    },
                ))
                .child(secondary_button("소리 멈추기", move || {
                    stop();
                    cancelled.set(true);
                    status.set("멈췄어요.".into());
                })),
        )
}

fn placement(store: Store, asset: Asset, open: Signal<bool>) -> impl IntoElement {
    let choose = signal(false);
    let failed = signal(false);
    view()
        .gap_2p5()
        .child(view().self_start().child(accent_button(
            "최근 턴에 삽화 넣기…",
            move || {
                if !store.writing_blocked() {
                    choose.set(true);
                }
            },
        )))
        .child(when(
            move || choose.get(),
            move || {
                let mut list = subtle_card().gap_2().child(
                    text("선택한 문단의 기존 삽화를 교체합니다.")
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                );
                if let Some(entry) = store.history().last()
                    && let Some(id) = entry.id
                {
                    for (index, paragraph) in story_model::timeline::paragraphs(&entry.narration)
                        .iter()
                        .enumerate()
                    {
                        let image = asset.clone();
                        let preview: String = paragraph.chars().take(32).collect();
                        list = list.child(view().self_start().child(ghost_button(
                            format!("{}문단 · {preview}", index + 1),
                            move || {
                                if store.place_image(id, index as u32, &image) {
                                    open.set(false);
                                } else {
                                    failed.set(true);
                                }
                            },
                        )));
                    }
                }
                list
            },
        ))
        .child(when(
            move || failed.get(),
            || {
                callout(
                    Tone::Danger,
                    "현재 턴과 삽화 개수 제한(8개)을 확인해 주세요.",
                )
            },
        ))
}

fn detail(store: Store, asset: Asset, open: Signal<bool>) -> impl IntoElement {
    let description = signal(asset.effective().description.clone());
    let tags = signal(asset.effective().tags.join(", "));
    let preference = signal(asset.preference.clamp(-3, 3));
    let mut body = view().gap_4().child(section_title(asset.name.clone()));
    if asset.mime.starts_with("image/") {
        body = body
            .child(illustration(
                store,
                asset.content_hash.clone(),
                asset.alt().into(),
            ))
            .child(placement(store, asset.clone(), open));
    } else if asset.mime.starts_with("audio/") || asset.mime.starts_with("video/") {
        body = body.child(super::playback::preview(store, &asset));
        if asset.kind == story_assets::AssetKind::Sfx {
            body = body.child(sound_preview(store, asset.content_hash.clone()));
        }
    }
    let origin = match asset.provenance {
        story_assets::Provenance::Card => "카드",
        story_assets::Provenance::User => "기기에서 추가",
        story_assets::Provenance::Vision { .. } => "이미지 분석",
    };
    let edited = if asset.user_metadata.is_some() {
        " · 직접 수정함"
    } else {
        ""
    };

    let mut meta_card = card().gap_3().child(
        text(format!("{} · {origin}{edited}", asset.mime))
            .text_xs()
            .text_color(move || theme().muted_foreground),
    );
    if asset.kind == story_assets::AssetKind::Illustration
        && asset.placement == story_assets::Placement::Inline
    {
        meta_card = meta_card.child(
            subtle_card()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_2()
                .child(secondary_button("덜 보기", move || {
                    preference.update(|v| *v = (*v - 1).max(-3))
                }))
                .child(
                    text(move || format!("선호도 {:+}", preference.get()))
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .tabular_nums()
                        .px_2()
                        .text_color(move || theme().foreground),
                )
                .child(secondary_button("더 보기", move || {
                    preference.update(|v| *v = (*v + 1).min(3))
                })),
        );
    }

    body.child(
        meta_card
            .child(field(
                "장면 설명",
                None,
                textarea(
                    "장면 설명",
                    move || description.get(),
                    move |v: &str| description.set(v.to_string()),
                ),
            ))
            .child(field(
                "검색 태그",
                None,
                text_input(
                    "검색 태그 (쉼표로 구분)",
                    move || tags.get(),
                    move |v: &str| tags.set(v.to_string()),
                ),
            ))
            .child(view().self_start().child(primary_button(
                "설명 저장",
                move || store.asset_busy(),
                move || {
                    store.edit_asset(
                        asset.clone(),
                        description.get_untracked(),
                        tags.get_untracked(),
                        preference.get_untracked(),
                    )
                },
            ))),
    )
}
