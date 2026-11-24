//! The story page: the reading scroll, the choices, the composer, and the
//! session menu (save/load, undo, leave).

use nsh_base::{button, input, menu, menu_item, menu_separator, nav_page, text_view, theme};
use nsh_core::{element::Screen, prelude::*};
use story_model::ChoiceView;

use crate::store::Store;
use crate::ui::{
    ghost_button, notice_banner, page_header, primary_button, risk_badge, section_title,
    spinner_row,
};

/// The story session page.
pub(crate) fn story_page() -> Screen {
    let store = Store::from_context();
    let draft = signal(String::new());
    let dialog = signal(None::<SaveLoadMode>);

    let send = move || {
        let text = draft.get_untracked();
        if !text.trim().is_empty() {
            dismiss_keyboard();
            store.submit_free_text(&text);
            draft.set(String::new());
        }
    };

    nav_page()
        .title(move || {
            store
                .view()
                .map(|v| v.story_title)
                .unwrap_or_else(|| "이야기".to_string())
        })
        .header(page_header("이야기"))
        .header_right(session_menu(store, dialog))
        .child(dynamic(move || {
            // A hardware keyboard never raises Android's IME, but this
            // tablet's IME still reports its inset on focus: `pb_keyboard`
            // would then push the composer below the screen for good. With a
            // hardware keyboard the inset is never a real keyboard, so the
            // reading column keeps its plain bottom padding instead.
            let hardware_keyboard = store.settings().hardware_keyboard;
            let column = view().flex_1();
            let column = if hardware_keyboard {
                column
            } else {
                column.pb_keyboard()
            };
            column
                .child(
                    scroll()
                        .flex_1()
                        // Flex items default to `min-height: auto`, so without
                        // this the reading column's content height would push
                        // the composer below the screen.
                        .min_h(px(0.0))
                        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                        .keyboard_taps(KeyboardTaps::Handled)
                        .child(
                            view()
                                .p_4()
                                .pb_safe_area_plus(px(24.0))
                                .gap_6()
                                .max_w(px(620.0))
                                .self_center()
                                .w_full()
                                .child(status_row(store))
                                .child(history_blocks(store))
                                .child(when(
                                    move || store.busy(),
                                    move || {
                                        view()
                                            .items_center()
                                            .gap_3()
                                            .py_2()
                                            .child(spinner_row(move || {
                                                store
                                                    .view()
                                                    .and_then(|v| v.loading.map(|l| l.message_ko))
                                                    .unwrap_or_else(|| "생성 중...".to_string())
                                            }))
                                            .child(ghost_button("그만두기", move || {
                                                store.cancel_generation()
                                            }))
                                    },
                                ))
                                .child(when(
                                    move || store.notice().is_some(),
                                    move || {
                                        notice_banner(store.notice_signal(), move || {
                                            store.dismiss_notice()
                                        })
                                    },
                                ))
                                .child(choices_section(store)),
                        ),
                )
                .child(composer(store, draft, send))
        }))
        .child(when(
            move || dialog.get().is_some(),
            move || save_load_dialog(store, dialog),
        ))
}

/// The folio line: turn and place as a running head, stats beneath it.
fn status_row(store: Store) -> impl IntoElement {
    let place = move || {
        let Some(view) = store.view() else {
            return String::new();
        };
        if view.location_display.is_empty() {
            format!("{}턴", view.status.turn)
        } else {
            format!("{}턴 · {}", view.status.turn, view.location_display)
        }
    };
    view()
        .items_center()
        .gap_2()
        .py_2()
        .child(
            text(place)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .letter_spacing(px(1.5))
                .text_color(move || theme().muted_foreground),
        )
        .child(view().flex_1().h(px(1.0)).bg(move || theme().border))
        .child(when(
            move || store.view().is_some(),
            move || stat_folios(store),
        ))
}

/// The stat folios: label above value, laid out like a book's front matter.
fn stat_folios(store: Store) -> impl IntoElement {
    let stats = move || {
        let Some(view) = store.view() else {
            return vec![];
        };
        let mut stats = Vec::new();
        if let Some(affection) = view.status.affection {
            stats.push(("호감", affection));
        }
        if let Some(trust) = view.status.trust {
            stats.push(("신뢰", trust));
        }
        if let Some(tension) = view.status.tension {
            stats.push(("긴장", tension));
        }
        stats
    };
    view().flex_row().items_center().gap_3().child(each(
        stats,
        |(label, _): &(&'static str, i16)| (*label).to_string(),
        move |entry: ReadSignal<(&'static str, i16)>, _index| {
            let label = entry.get_untracked().0;
            view()
                .flex_row()
                .items_baseline()
                .gap_1()
                .child(
                    text(label)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(move || entry.get().1.to_string())
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .tabular_nums()
                        .text_color(move || theme().foreground),
                )
        },
    ))
}

/// The narration blocks: the opening, then each committed turn.
fn history_blocks(store: Store) -> impl IntoElement {
    each(
        move || store.history(),
        |block: &crate::store::HistoryBlock| block.id.clone(),
        move |block, index| {
            let latest = computed(move || {
                let count = store.history().len();
                index.get() + 1 == count
            });
            let rise = motion().entering(MotionPreset::FadeInUp.spec());
            let block_now = block.get_untracked();
            let player_text = block_now.player_text.clone();
            view()
                .gap_2()
                .bind_motion(&rise)
                .style_when(
                    move || !latest.get() && index.get() > 0,
                    |s| s.opacity(0.72),
                )
                .child(player_text.map(|quoted| {
                    view()
                        .flex_row()
                        .items_stretch()
                        .gap_3()
                        .child(
                            view()
                                .w(px(3.0))
                                .rounded_full()
                                .bg(move || theme().primary.opacity(0.5)),
                        )
                        .child(
                            text(format!("➤ {quoted}"))
                                .text_sm()
                                .italic()
                                .text_color(move || theme().muted_foreground),
                        )
                }))
                .child(
                    text_view()
                        .markdown(move || Some(SharedString::from(block.get().narration)))
                        .selectable(true)
                        .gap_3()
                        .font_family("serif")
                        .text_size(px(16.0))
                        .line_height(px(27.0))
                        .text_color(move || theme().foreground),
                )
        },
    )
}

/// The choices offered this turn: a numbered list, risk at the edge.
fn choices_section(store: Store) -> impl IntoElement {
    view().gap_3().child(when(
        move || !store.busy() && store.view().is_some_and(|v| !v.choices.is_empty()),
        move || {
            view().gap_2().child(section_title("선택지")).child(each(
                move || store.view().map(|v| v.choices).unwrap_or_default(),
                |choice: &ChoiceView| choice.id.clone(),
                move |choice, index| {
                    let store = store;
                    let choice_now = choice.get_untracked();
                    let id = choice_now.id;
                    let preview = choice_now.preview.clone();
                    let number = index.get_untracked() + 1;
                    let risk = choice_now.risk;
                    button()
                        .on_press(move || store.submit_choice(id.clone()))
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().card)
                        .px_4()
                        .py_3()
                        .hover(|s| {
                            s.border_color(move || theme().ring)
                                .bg(move || theme().accent.opacity(0.5))
                        })
                        .active(|s| s.opacity(0.8).scale(0.98))
                        .transition_transform()
                        .duration(150.0)
                        .focus_visible(|s| {
                            s.outline(px(2.0))
                                .outline_offset(px(2.0))
                                .outline_color(move || theme().ring)
                        })
                        .child(
                            text(number.to_string())
                                .font_family("serif")
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .min_w(px(18.0))
                                .text_color(move || theme().primary),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w_0()
                                .items_start()
                                .gap_1()
                                .child(
                                    text(move || choice.get().label)
                                        .text_base()
                                        .text_color(move || theme().foreground),
                                )
                                .child(preview.map(|hint| {
                                    text(hint)
                                        .text_sm()
                                        .text_color(move || theme().muted_foreground)
                                })),
                        )
                        .child(risk_badge(risk))
                },
            ))
        },
    ))
}

/// The composer: a pill field and the brass send.
fn composer(
    store: Store,
    draft: Signal<String>,
    send: impl Fn() + 'static + Copy,
) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .px_4()
        .py_2()
        // `pb_safe_area` alone collapses to the gesture inset (≈0 on a
        // keyboard-cover tablet), which pins the pill to the screen edge;
        // keep a minimum of breathing room under it.
        .pb_safe_area_plus(px(8.0))
        .border_t_1()
        .border_t_color(move || theme().border)
        .bg(move || theme().background)
        .child(
            input()
                .value(move || draft.get())
                .on_change(move |text: &str| draft.set(text.to_owned()))
                .on_submit(move |_: &str| send())
                .placeholder("무엇을 하나요? 자유롭게 써 보세요")
                .placeholder_color(move || color(theme().muted_foreground))
                .caret_color(move || color(theme().primary))
                .flex_1()
                .min_h(px(44.0))
                .px_5()
                .text_base()
                .rounded_full()
                .border_1()
                .border_color(move || theme().input)
                .bg(move || theme().card)
                .focus(|s| s.border_color(move || theme().ring))
                .text_color(move || theme().foreground),
        )
        .child(primary_button(
            "보내기",
            move || store.busy() || draft.with(|d| d.trim().is_empty()),
            send,
        ))
}

/// The session menu (⋯): undo, choice refresh, save/load, leave.
fn session_menu(store: Store, dialog: Signal<Option<SaveLoadMode>>) -> impl IntoElement {
    let can_undo = move || store.view().and_then(|v| v.undo_checkpoint_id).is_some();
    menu()
        .offset(px(4.0))
        .popup_style(|s| {
            s.min_w(px(192.0))
                .p_1()
                .rounded_lg()
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().popover)
                .shadow_lg()
        })
        .trigger(
            button()
                .accessibility_label("이야기 메뉴")
                .min_h(px(44.0))
                .px_3()
                .rounded(move || theme().radius)
                .hover(|s| s.bg(move || theme().accent))
                .active(|s| s.opacity(0.7))
                .child(text("⋯").text_color(move || theme().foreground)),
        )
        .child(menu_row("되돌리기", move || store.undo()).disabled(move || !can_undo()))
        .child(menu_row("선택지 다시 뽑기", move || {
            store.regenerate_choices()
        }))
        .child(
            menu_separator()
                .h(px(1.0))
                .my_1()
                .bg(move || theme().border),
        )
        .child(menu_row("저장…", move || {
            dialog.set(Some(SaveLoadMode::Save))
        }))
        .child(menu_row("불러오기…", move || {
            dialog.set(Some(SaveLoadMode::Load))
        }))
        .child(
            menu_separator()
                .h(px(1.0))
                .my_1()
                .bg(move || theme().border),
        )
        .child(menu_row("홈으로", move || confirm_leave(store)))
}

/// One row of the session menu.
fn menu_row(label: &'static str, on_select: impl Fn() + 'static) -> nsh_base::MenuItemElement {
    menu_item()
        .on_select(on_select)
        .px_3()
        .py_2()
        .rounded(move || theme().radius)
        .hover(|s| s.bg(move || theme().accent))
        .child(text(label).text_sm().text_color(move || theme().foreground))
}

/// Ask before leaving a running session.
fn confirm_leave(store: Store) {
    let answer = nsh_base::alert_dialog()
        .title("이야기를 나갈까요?")
        .description("진행 상태는 자동 저장되어 있어요.")
        .cancel("cancel", "취소")
        .destructive("leave", "나가기")
        .show();
    spawn(async move {
        if answer
            .await
            .is_ok_and(|a| a.action.as_deref() == Some("leave"))
        {
            store.leave_session();
        }
    });
}

/// What the save/load dialog is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveLoadMode {
    Save,
    Load,
}

/// The save/load dialog: three manual slots for this pack.
fn save_load_dialog(store: Store, dialog: Signal<Option<SaveLoadMode>>) -> impl IntoElement {
    let mode = dialog.get_untracked();
    let slots = ["slot-1", "slot-2", "slot-3"];
    nsh_base::dialog()
        .on_cancel(move || dialog.set(None))
        .flex_1()
        .bg(move || theme().background)
        .child(
            view()
                .flex_1()
                .p_safe_area()
                .p_4()
                .gap_3()
                .child(
                    text(match mode {
                        Some(SaveLoadMode::Save) => "저장",
                        _ => "불러오기",
                    })
                    .text_lg()
                    .font_family("serif")
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || theme().foreground),
                )
                .child(each(
                    move || slots.to_vec(),
                    |slot: &&'static str| (*slot).to_string(),
                    move |slot, _index| {
                        let meta = store.slot_meta(slot.get_untracked());
                        let occupied = meta.is_some();
                        let row_label = match (&mode, &meta) {
                            (Some(SaveLoadMode::Save), None) => "빈 칸 — 여기에 저장".to_string(),
                            (_, Some(m)) => format!(
                                "{}\n{}",
                                m.description.as_deref().unwrap_or(&m.slot_id),
                                m.scene_label
                            ),
                            (_, None) => "빈 칸".to_string(),
                        };
                        button()
                            .on_press(move || {
                                match mode {
                                    Some(SaveLoadMode::Save) => {
                                        store.save_to_slot(slot.get_untracked().to_string())
                                    }
                                    _ => store.load_slot(slot.get_untracked().to_string()),
                                }
                                dialog.set(None);
                            })
                            .disabled(mode == Some(SaveLoadMode::Load) && !occupied)
                            .items_start()
                            .rounded_lg()
                            .border_1()
                            .border_color(move || theme().border)
                            .bg(move || theme().card)
                            .px_4()
                            .py_3()
                            .gap_1()
                            .hover(|s| {
                                s.border_color(move || theme().ring)
                                    .bg(move || theme().accent.opacity(0.5))
                            })
                            .active(|s| s.opacity(0.8))
                            .focus_visible(|s| {
                                s.outline(px(2.0))
                                    .outline_offset(px(2.0))
                                    .outline_color(move || theme().ring)
                            })
                            .disabled_style(|s| s.opacity(0.5))
                            .child(
                                text(row_label)
                                    .text_sm()
                                    .text_color(move || theme().foreground),
                            )
                    },
                ))
                .child(ghost_button("닫기", move || dialog.set(None))),
        )
}
