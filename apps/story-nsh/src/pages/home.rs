//! The library: the pack list and where a session starts.

use nsh_base::{button, nav_page, theme};
use nsh_core::{element::Screen, prelude::*};

use crate::nav;
use crate::store::Store;
use crate::ui::{empty_state, ghost_button, page_header, section_title, spinner_row};

/// A pack's cover: the tinted panel standing in for the book itself.
fn cover(initial: SharedString) -> impl IntoElement {
    view()
        .w(px(64.0))
        .h(px(90.0))
        .items_center()
        .justify_center()
        .gap_1()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().primary.opacity(0.28))
        .bg(move || theme().primary.opacity(0.10))
        .child(
            text(initial)
                .font_family("serif")
                .text_2xl()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().primary),
        )
}

/// The library page (the stack's root).
pub(crate) fn home_page() -> Screen {
    let store = Store::from_context();
    nav_page()
        .title("서재")
        .header(page_header("서재"))
        .header_right(ghost_button("설정…", || {
            nav::push(nav::Route::Settings)
        }))
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .p_4()
                    .pb_safe_area_plus(px(16.0))
                    .gap_4()
                    .child(section_title("이야기"))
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
                                "stories 폴더에 Story Pack을 넣으면 여기에 나타나요",
                            )
                        },
                    ))
                    .child(each(
                        move || store.packs(),
                        |meta: &crate::dirs::PackMeta| meta.dir_name.clone(),
                        move |meta, index| {
                            let delay = index.get_untracked().min(8) as f32 * 50.0;
                            let enter = motion()
                                .entering(MotionPreset::FadeInUp.spec().timing(|t| t.delay(delay)));
                            let meta_now = meta.get_untracked();
                            let title = meta_now.title;
                            let language = meta_now.language;
                            let dir_name = meta_now.dir_name;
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
                                        .bg(move || theme().card)
                                })
                                .active(|s| s.opacity(0.85).scale(0.985))
                                .transition_transform()
                                .duration(150.0)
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
                                            text(move || {
                                                if language.is_empty() {
                                                    dir_name.clone()
                                                } else {
                                                    format!("{language} · {dir_name}")
                                                }
                                            })
                                            .text_sm()
                                            .text_color(move || theme().muted_foreground),
                                        )
                                        .child(
                                            text("이야기 열기")
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .letter_spacing(px(1.0))
                                                .text_color(move || theme().primary),
                                        ),
                                )
                        },
                    ))
                    .child(when(
                        move || store.notice().is_some(),
                        move || {
                            crate::ui::notice_banner(store.notice_signal(), move || {
                                store.dismiss_notice()
                            })
                        },
                    )),
            ),
        )
}
