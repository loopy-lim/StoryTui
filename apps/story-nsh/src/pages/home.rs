//! The library: the pack bookshelf and where a session starts.

mod backups;

use nsh_base::{button, nav_page, theme};
use nsh_core::prelude::*;

use crate::nav;
use crate::store::Store;
use crate::ui::motion::{CARD_PRESS_SCALE, FAST, stagger_enter};
use crate::ui::{
    Tone, empty_state, ghost_button, modal_page, notice_banner, page_header_with_action,
    secondary_button, section_title, spinner_row, status_badge, uses_custom_header,
};

/// A pack's cover: a miniature paperback spine and serif initial.
fn cover(initial: SharedString) -> impl IntoElement {
    view()
        .w(px(58.0))
        .h(px(82.0))
        .flex_row()
        .overflow_hidden()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().primary.opacity(0.28))
        .bg(move || theme().primary.opacity(0.09))
        .child(view().w(px(5.0)).bg(move || theme().primary.opacity(0.28)))
        .child(
            view().flex_1().items_center().justify_center().child(
                text(initial)
                    .font_family("serif")
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || theme().primary),
            ),
        )
}

fn friendly_language(code: &str) -> String {
    match code.trim().to_ascii_lowercase().as_str() {
        "ko" | "ko-kr" => "한국어".to_string(),
        "en" | "en-us" | "en-gb" => "English".to_string(),
        "ja" | "ja-jp" => "日本語".to_string(),
        "" => "이야기 팩".to_string(),
        other => other.to_string(),
    }
}

fn greeting_option_card(
    title: impl IntoReactive<SharedString>,
    subtitle: Option<&'static str>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .w_full()
        .min_h(px(52.0))
        .items_start()
        .gap_1()
        .rounded_xl()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .px_4()
        .py_3()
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
        .child(
            text(title)
                .text_base()
                .text_color(move || theme().foreground),
        )
        .child(subtitle.map(|hint| {
            text(hint)
                .text_xs()
                .text_color(move || theme().muted_foreground)
        }))
}

/// The library page (the stack's root).
pub(crate) fn home_page() -> NavPage {
    let store = Store::from_context();
    let backups_open = signal(false);
    let settings_btn = || ghost_button("설정…", || nav::push(nav::Route::Settings));

    nav_page()
        .title("서재")
        .header(page_header_with_action("서재", Some(settings_btn())))
        .when(!uses_custom_header(), |page| {
            page.header_right(settings_btn())
        })
        .child(when(
            move || backups_open.get(),
            move || backups::dialog(store, backups_open),
        ))
        .child(when(
            move || !store.greetings.get().is_empty(),
            move || {
                let mut list = view().gap_3().child(
                    text("이 이야기를 어떤 첫 장면으로 시작할까요?")
                        .text_sm()
                        .text_color(move || theme().muted_foreground),
                );
                list = list.child(greeting_option_card(
                    "기본 오프닝",
                    Some("카드의 첫 번째 시작 인사"),
                    move || store.choose_greeting(Some(0)),
                ));
                for (index, label) in store.greetings.get_untracked().into_iter().enumerate() {
                    list = list.child(greeting_option_card(label, None, move || {
                        store.choose_greeting(Some(index + 1))
                    }));
                }
                modal_page(
                    "시작 인사 선택",
                    "취소",
                    move || store.choose_greeting(None),
                    list,
                )
            },
        ))
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .p_4()
                    .pb_safe_area_plus(px(24.0))
                    .gap_4()
                    .max_w(px(680.0))
                    .w_full()
                    .self_center()
                    .child(when(
                        move || store.notice().is_some(),
                        move || {
                            notice_banner(store.notice_signal(), move || store.dismiss_notice())
                        },
                    ))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .child(view().flex_1().min_w_0().child(section_title("이야기")))
                            .child(status_badge(
                                move || {
                                    if store.settings().mode == "server" {
                                        "서버 모드"
                                    } else {
                                        "오프라인 엔진"
                                    }
                                },
                                Tone::Neutral,
                            ))
                            .child((idiom() != nsh_core::platform::Idiom::Terminal).then(|| {
                                secondary_button("카드 가져오기…", move || {
                                    store.import_card()
                                })
                            })),
                    )
                    .child((idiom() != nsh_core::platform::Idiom::Terminal).then(|| {
                        secondary_button("백업 · 데이터 이전", move || {
                            if !store.opening() && !store.loading_packs() {
                                backups_open.set(true);
                            }
                        })
                    }))
                    .child(when(
                        move || store.loading_packs() || store.opening(),
                        move || {
                            spinner_row(move || {
                                if store.opening() {
                                    "이야기를 여는 중..."
                                } else {
                                    "이야기를 찾는 중..."
                                }
                            })
                        },
                    ))
                    .child(when(
                        move || !store.loading_packs() && store.packs().is_empty(),
                        move || {
                            empty_state(
                                "아직 이야기가 없어요",
                                "카드를 가져오거나 stories 폴더에 Story Pack을 넣어 보세요",
                            )
                        },
                    ))
                    .child(each(
                        move || store.packs(),
                        |meta: &crate::dirs::PackMeta| meta.dir_name.clone(),
                        move |meta, index| {
                            let enter = stagger_enter(index.get_untracked());
                            let meta_now = meta.get_untracked();
                            let title = meta_now.title;
                            let language = friendly_language(&meta_now.language);
                            let initial: SharedString = title
                                .chars()
                                .next()
                                .map(String::from)
                                .unwrap_or_default()
                                .into();
                            button()
                                .on_press(move || store.open_pack(meta.get_untracked()))
                                .flex_row()
                                .items_center()
                                .gap_4()
                                .rounded_xl()
                                .border_1()
                                .border_color(move || theme().border)
                                .bg(move || theme().card)
                                .p_4()
                                .hover(|s| {
                                    s.border_color(move || theme().ring)
                                        .bg(move || theme().accent.opacity(0.35))
                                })
                                .active(|s| {
                                    let s = s.opacity(0.85);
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
                                .bind_motion(&enter)
                                .child(cover(initial))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .items_start()
                                        .child(
                                            text(title)
                                                .text_xl()
                                                .font_family("serif")
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || theme().foreground),
                                        )
                                        .child(
                                            text(language)
                                                .text_sm()
                                                .text_color(move || theme().muted_foreground),
                                        )
                                        .child(
                                            text("이야기 열기")
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .letter_spacing(px(0.8))
                                                .text_color(move || theme().primary),
                                        ),
                                )
                                .child(
                                    text("›")
                                        .text_xl()
                                        .text_color(move || theme().muted_foreground.opacity(0.7)),
                                )
                        },
                    )),
            ),
        )
}
