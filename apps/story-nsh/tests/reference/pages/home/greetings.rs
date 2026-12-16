//! The greeting prompt: which first scene a fresh game, or a new chat's
//! room, opens with.

use nsh_base::{button, theme};
use nsh_core::prelude::*;

use crate::store::Store;
use crate::ui::motion::{CARD_PRESS_SCALE, FAST};
use crate::ui::{field, modal_page, text_input};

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

pub(super) fn dialog(store: Store) -> impl IntoElement {
    let new_room = store.library.new_room.get_untracked();
    modal_page(
        if new_room {
            "새 대화"
        } else {
            "시작 인사 선택"
        },
        "취소",
        move || store.choose_greeting(None),
        view()
            .gap_4()
            .child(when(
                move || store.library.new_room.get(),
                move || {
                    let name = store.library.room_name;
                    field(
                        "대화 방 이름",
                        Some("이 대화를 구분할 이름이에요. 나중에 바꿀 수 있어요."),
                        text_input(
                            "대화 방 이름",
                            move || name.get(),
                            move |text| store.set_room_name(text.to_owned()),
                        )
                        .test_id("new-room-name"),
                    )
                },
            ))
            .child(
                text(move || {
                    if store.library.new_room.get() {
                        "어떤 첫 장면으로 시작할까요?"
                    } else {
                        "이 이야기를 어떤 첫 장면으로 시작할까요?"
                    }
                })
                .text_sm()
                .text_color(move || theme().muted_foreground),
            )
            .child(greeting_option_card(
                "기본 오프닝",
                Some("카드의 첫 번째 시작 인사"),
                move || store.choose_greeting(Some(0)),
            ))
            .child(each(
                move || store.greetings.get(),
                |label: &String| label.clone(),
                move |label: ReadSignal<String>, index| {
                    let index = index.get_untracked() + 1;
                    greeting_option_card(
                        move || label.get(),
                        None,
                        move || store.choose_greeting(Some(index)),
                    )
                },
            )),
    )
}
