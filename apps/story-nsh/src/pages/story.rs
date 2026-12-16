//! The story page: the reading scroll, the choices, the composer, and the
//! session menu (save/load, undo, writing tools, journal, gallery).

use nsh_base::{button, nav_page, text_view, theme};
use nsh_core::prelude::*;
use story_core::engine_cmd::EngineCommand;
use story_model::ChoiceView;

mod editor;
mod gallery;
mod journal;
mod playback;

use crate::store::Store;
use crate::ui::motion::{CARD_PRESS_SCALE, FAST, content_enter};
use crate::ui::{
    card, composer_input, danger_ghost_button, ghost_button, menu_danger_row, menu_divider,
    menu_row, menu_section_label, modal_page, notice_banner, overflow_menu,
    page_header_with_action, primary_button, risk_badge, secondary_button, section_title,
    spinner_row, uses_custom_header,
};

/// The story session page.
pub(crate) fn story_page() -> NavPage {
    let store = Store::from_context();
    let draft = store.draft;
    let editing = store.editing;
    let browsing = signal(false);
    let reading = element_ref();
    let following = signal(store.history_len() > 1);
    let previous_scroll = stored(None::<(Points, Points)>);
    let journal = signal(false);
    let dialog = signal(None::<SaveLoadMode>);

    let send = move || {
        let text = draft.get_untracked();
        if !store.writing_blocked() && !text.trim().is_empty() {
            dismiss_keyboard();
            following.set(true);
            reading.scroll_to_end(false);
            store.submit_free_text(&text);
            draft.set(String::new());
        }
    };

    let story_title = move || {
        store
            .view()
            .map(|v| v.story_title)
            .unwrap_or_else(|| "이야기".to_string())
    };

    nav_page()
        .title(story_title)
        .header(page_header_with_action(
            story_title,
            Some(session_menu(store, dialog, browsing, journal)),
        ))
        .when(!uses_custom_header(), |page| {
            page.header_right(session_menu(store, dialog, browsing, journal))
        })
        .child(dynamic(move || {
            // A hardware keyboard never raises Android's IME, but some tablets
            // still report its inset on focus: `pb_keyboard` would push the
            // composer below the screen. With a hardware keyboard the reading
            // column keeps its plain bottom padding instead.
            let hardware_keyboard = store.settings().hardware_keyboard;
            let column = view().flex_1().min_h(px(0.0));
            let column = if hardware_keyboard {
                column
            } else {
                column.pb_keyboard()
            };
            column
                .child(
                    scroll()
                        .test_id("reading-scroll")
                        .element_ref(&reading)
                        .on_scroll(move |event: &ScrollEvent| {
                            let bottom = event.content_size.height - event.size.height;
                            let offset = event.offset.y;
                            let previous =
                                previous_scroll.with(|last| last.replace((offset, bottom)));
                            if offset + px(24.0) >= bottom {
                                following.set(true);
                            } else if previous.is_some_and(|(y, end)| end == bottom && offset < y) {
                                following.set(false);
                            }
                        })
                        .flex_1()
                        // Flex items default to `min-height: auto`, so without
                        // this the reading column's content height would push
                        // the composer below the screen.
                        .min_h(px(0.0))
                        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                        .keyboard_taps(KeyboardTaps::Handled)
                        .child(
                            view()
                                .flex_shrink_0()
                                .on_layout(move |_: &Bounds<Points>| {
                                    if following.get_untracked() {
                                        reading.scroll_to_end(false);
                                    }
                                })
                                .p_4()
                                .pb_safe_area_plus(px(24.0))
                                .gap_6()
                                .max_w(px(620.0))
                                .self_center()
                                .w_full()
                                .child(status_row(store))
                                .child(history_blocks(store))
                                .child(when(
                                    move || {
                                        !store.writing_blocked()
                                            && store.view().is_some_and(|v| {
                                                v.truncation
                                                    == story_model::TruncationStatus::ManualOnly
                                            })
                                    },
                                    move || {
                                        view().self_start().child(secondary_button(
                                            "본문이 끊겼다면 이어쓰기",
                                            move || {
                                                store.dispatch(EngineCommand::ContinueNarration)
                                            },
                                        ))
                                    },
                                ))
                                .child(when(
                                    move || {
                                        !store.writing_blocked()
                                            && store
                                                .view()
                                                .is_some_and(|v| v.variant_label.is_some())
                                    },
                                    move || variant_controls(store),
                                ))
                                .child(when(
                                    move || !store.preview().is_empty(),
                                    move || {
                                        text(move || store.preview())
                                            .font_family("serif")
                                            .text_base()
                                            .line_height(px(27.0))
                                            .text_color(move || theme().foreground)
                                    },
                                ))
                                .child(when(
                                    move || store.busy(),
                                    move || {
                                        card()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .py_2p5()
                                            .child(spinner_row(move || {
                                                store
                                                    .view()
                                                    .and_then(|v| v.loading.map(|l| l.message_ko))
                                                    .unwrap_or_else(|| "생성 중...".to_string())
                                            }))
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(ghost_button(
                                                        "다시 생성",
                                                        move || store.regenerate(),
                                                    ))
                                                    .child(danger_ghost_button(
                                                        "그만두기",
                                                        move || store.cancel_generation(),
                                                    )),
                                            )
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
                                .child(when(
                                    move || store.retryable(),
                                    move || {
                                        view()
                                            .self_start()
                                            .child(secondary_button("다시 시도", move || {
                                                store.regenerate()
                                            }))
                                    },
                                ))
                                .child(when(
                                    move || {
                                        !store.busy()
                                            && !store.retryable()
                                            && store.history_len() == 1
                                    },
                                    move || {
                                        card()
                                            .gap_3()
                                            .child(
                                                text(
                                                    "이전 기록을 복구하거나 새로 시작할 수 있어요.",
                                                )
                                                .text_sm()
                                                .text_color(move || theme().muted_foreground),
                                            )
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .flex_wrap()
                                                    .gap_2()
                                                    .child(secondary_button(
                                                        "최근 자동 저장 백업 열기",
                                                        move || store.recover_autosave(),
                                                    ))
                                                    .child(secondary_button(
                                                        "다른 저장 불러오기",
                                                        move || {
                                                            dialog.set(Some(SaveLoadMode::Load))
                                                        },
                                                    ))
                                                    .child(danger_ghost_button(
                                                        "처음부터 다시 시작",
                                                        move || confirm_restart(store),
                                                    )),
                                            )
                                    },
                                ))
                                .child(choices_section(store, following)),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .justify_center()
                        .gap_2()
                        .child(ghost_button("이미지", move || browsing.set(true)))
                        .child(ghost_button("맨 아래로 ↓", move || {
                            following.set(true);
                            reading.scroll_to_end(false);
                        })),
                )
                .child(composer(store, draft, send))
        }))
        .child(when(
            move || journal.get(),
            move || journal::dialog(store, journal),
        ))
        .child(when(
            move || browsing.get(),
            move || gallery::dialog(store, browsing),
        ))
        .child(when(move || editing.get(), move || editor::dialog(store)))
        .child(when(
            move || dialog.get().is_some(),
            move || save_load_dialog(store, dialog),
        ))
}

/// The folio line: turn and place as a running head, hairline across, tabular stats aligned right.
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
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_3()
        .py_1()
        .child(
            text(place)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .letter_spacing(px(1.2))
                .text_color(move || theme().muted_foreground),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(16.0))
                .h(px(1.0))
                .bg(move || theme().border),
        )
        .child(when(
            move || store.view().is_some(),
            move || stat_folios(store),
        ))
}

/// The stat folios: label + tabular figure, laid out like a book's running head.
fn stat_folios(store: Store) -> impl IntoElement {
    let stats = move || {
        let Some(view) = store.view() else {
            return vec![];
        };
        let mut stats = Vec::new();
        if let Some(affection) = view.status.affection {
            stats.push(("호감", affection, view.status.affection_delta));
        }
        if let Some(trust) = view.status.trust {
            stats.push(("신뢰", trust, view.status.trust_delta));
        }
        if let Some(tension) = view.status.tension {
            stats.push(("긴장", tension, view.status.tension_delta));
        }
        stats
    };
    view().flex_row().items_center().gap_3().child(each(
        stats,
        |(label, _, _): &(&'static str, i16, Option<i16>)| (*label).to_string(),
        move |entry: ReadSignal<(&'static str, i16, Option<i16>)>, _index| {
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
                    text(move || {
                        let (_, value, delta) = entry.get();
                        match delta {
                            Some(d) if d != 0 => format!("{value} ({d:+})"),
                            _ => value.to_string(),
                        }
                    })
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
    use crate::settings::ReadingMode;
    let mode = store.settings().reading;
    let backlog = signal(false);
    let mut column = view().gap_4();
    if mode == ReadingMode::VisualNovel {
        column = column
            .child(dynamic(move || {
                let catalog = store.catalog();
                let mut stage = view().gap_2();
                if let Some(bg) = catalog
                    .assets
                    .iter()
                    .find(|a| a.kind == story_assets::AssetKind::Background)
                {
                    stage = stage.child(gallery::illustration(
                        store,
                        bg.content_hash.clone(),
                        bg.alt().into(),
                    ));
                }
                stage
            }))
            .child(view().self_start().child(secondary_button(
                "이전 장면 보기 / 접기",
                move || backlog.update(|show| *show = !*show),
            )));
    }
    column.child(each(
        move || {
            let mut entries = store.history();
            if mode == ReadingMode::VisualNovel && !backlog.get() {
                return entries.pop().into_iter().collect();
            }
            entries
        },
        |block: &crate::store::HistoryBlock| {
            block
                .id
                .map_or_else(|| "opening".into(), |id| id.to_string())
        },
        move |block, index| {
            let latest = computed(move || {
                let count = store.history_len();
                (mode == ReadingMode::VisualNovel && !backlog.get()) || index.get() + 1 == count
            });
            let rise = content_enter();
            let block_now = block.get_untracked();
            let player_text = block_now.player_text.clone();
            view()
                .gap_2p5()
                .bind_motion(&rise)
                .style_when(
                    move || !latest.get() && index.get() > 0,
                    |s| s.opacity(0.72),
                )
                .child(player_text.map(|quoted| {
                    view()
                        .flex_row()
                        .items_stretch()
                        .style_when(
                            move || mode == ReadingMode::Chat,
                            |s| {
                                s.self_end()
                                    .rounded_xl()
                                    .border_1()
                                    .border_color(move || theme().border)
                                    .px_3p5()
                                    .py_2p5()
                                    .bg(move || theme().accent)
                            },
                        )
                        .gap_3()
                        .child(
                            view()
                                .w(px(3.0))
                                .rounded_full()
                                .bg(move || theme().primary.opacity(0.55)),
                        )
                        .child(
                            text(format!("➤ {quoted}"))
                                .text_sm()
                                .italic()
                                .text_color(move || theme().muted_foreground),
                        )
                }))
                .child(dynamic(move || {
                    let entry = block.get();
                    let prose = |value: &str| {
                        text_view()
                            .style_when(
                                move || mode != ReadingMode::Reader,
                                |s| {
                                    s.rounded_xl()
                                        .border_1()
                                        .border_color(move || theme().border)
                                        .p_4()
                                        .bg(move || theme().card)
                                },
                            )
                            .markdown(Some(SharedString::from(value.to_owned())))
                            .selectable(true)
                            .gap_3()
                            .font_family("serif")
                            .text_size(px(16.0))
                            .line_height(px(27.0))
                            .text_color(move || theme().foreground)
                    };
                    let mut body = view().gap_3();
                    if entry.media.is_empty() {
                        return body.child(prose(&entry.narration));
                    }
                    for (index, paragraph) in story_model::timeline::paragraphs(&entry.narration)
                        .into_iter()
                        .enumerate()
                    {
                        body = body.child(prose(paragraph));
                        if let Some(cue) =
                            entry.media.iter().find(|c| c.paragraph as usize == index)
                        {
                            if !cue.hidden {
                                body = body.child(gallery::illustration(
                                    store,
                                    cue.content_hash.clone(),
                                    cue.alt.clone(),
                                ));
                            }
                            if latest.get() && !store.writing_blocked() {
                                let id = entry.id;
                                body = body.child(view().self_start().child(ghost_button(
                                    if cue.hidden {
                                        "삽화 다시 보기"
                                    } else {
                                        "삽화 숨기기"
                                    },
                                    move || store.toggle_media(id, index as u32),
                                )));
                            }
                        }
                    }
                    body
                }))
        },
    ))
}

/// The choices offered this turn: a numbered list, risk badge at the edge.
fn choices_section(store: Store, following: Signal<bool>) -> impl IntoElement {
    view().gap_3().child(when(
        move || {
            !store.busy()
                && !store.retryable()
                && store.view().is_some_and(|v| !v.choices.is_empty())
        },
        move || {
            view().gap_2p5().child(section_title("선택지")).child(each(
                move || store.view().map(|v| v.choices).unwrap_or_default(),
                |choice: &ChoiceView| choice.id.clone(),
                move |choice, index| {
                    let choice_now = choice.get_untracked();
                    let id = choice_now.id;
                    let preview = choice_now.preview.clone();
                    let number = index.get_untracked() + 1;
                    let risk = choice_now.risk;
                    button()
                        .on_press(move || {
                            following.set(true);
                            store.submit_choice(id.clone());
                        })
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .min_h(px(52.0))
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
                            view().w(px(24.0)).items_center().justify_center().child(
                                text(number.to_string())
                                    .font_family("serif")
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .tabular_nums()
                                    .text_color(move || theme().primary),
                            ),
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
                                        .font_weight(FontWeight::MEDIUM)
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

/// The composer: centered to match the 620pt reading spine, pill field + brass send.
fn composer(
    store: Store,
    draft: Signal<String>,
    send: impl Fn() + 'static + Copy,
) -> impl IntoElement {
    view()
        .border_t_1()
        .border_t_color(move || theme().border)
        .bg(move || theme().background)
        .px_4()
        .py_2()
        // Keep a minimum of breathing room under the pill even when the safe
        // area collapses to zero on a keyboard-cover tablet.
        .pb_safe_area_plus(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .max_w(px(620.0))
                .w_full()
                .self_center()
                .child(composer_input(
                    "무엇을 하나요? 자유롭게 써 보세요",
                    move || draft.get(),
                    move |text: &str| draft.set(text.to_owned()),
                    move |_: &str| send(),
                ))
                .child(primary_button(
                    "보내기",
                    move || store.writing_blocked() || draft.with(|d| d.trim().is_empty()),
                    send,
                )),
        )
}

fn variant_controls(store: Store) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_center()
        .gap_2()
        .child(ghost_button("이전 버전", move || {
            store.dispatch(EngineCommand::CycleTurnVariant { delta: -1 })
        }))
        .child(
            text(move || {
                store
                    .view()
                    .and_then(|v| v.variant_label)
                    .unwrap_or_default()
            })
            .text_xs()
            .tabular_nums()
            .text_color(move || theme().muted_foreground),
        )
        .child(ghost_button("다음 버전", move || {
            store.dispatch(EngineCommand::CycleTurnVariant { delta: 1 })
        }))
}

fn session_menu(
    store: Store,
    dialog: Signal<Option<SaveLoadMode>>,
    browsing: Signal<bool>,
    journal: Signal<bool>,
) -> impl IntoElement {
    let can_undo = move || store.view().and_then(|v| v.undo_checkpoint_id).is_some();
    overflow_menu("이야기 메뉴")
        .child(menu_section_label("진행"))
        .child(
            menu_row("되돌리기", move || store.undo())
                .disabled(move || store.writing_blocked() || !can_undo()),
        )
        .child(
            menu_row("선택지 다시 뽑기", move || {
                store.regenerate_choices()
            })
            .disabled(move || store.writing_blocked()),
        )
        .child(menu_divider())
        .child(menu_section_label("집필 도구"))
        .child(
            menu_row("이어쓰기", move || {
                store.dispatch(EngineCommand::ContinueNarration)
            })
            .disabled(move || store.writing_blocked()),
        )
        .child(
            menu_row("인물끼리 대화", move || {
                store.dispatch(EngineCommand::GroupScene)
            })
            .disabled(move || store.writing_blocked()),
        )
        .child(
            menu_row("행동 제안", move || {
                store.dispatch(EngineCommand::SuggestAction)
            })
            .disabled(move || store.busy() || store.retryable()),
        )
        .child(
            menu_row("본문 편집…", move || store.set_editor(true))
                .disabled(move || store.writing_blocked()),
        )
        .child(menu_divider())
        .child(menu_section_label("기록 · 미디어"))
        .child(menu_row("인물·기억·로어북…", move || {
            journal.set(true)
        }))
        .child(menu_row("에셋 갤러리…", move || browsing.set(true)))
        .child(menu_divider())
        .child(menu_section_label("저장"))
        .child(
            menu_row("저장…", move || dialog.set(Some(SaveLoadMode::Save)))
                .disabled(move || store.writing_blocked()),
        )
        .child(
            menu_row("불러오기…", move || {
                dialog.set(Some(SaveLoadMode::Load))
            })
            .disabled(move || store.busy() || store.retryable()),
        )
        .child(menu_divider())
        .child(
            menu_danger_row("처음부터 다시…", move || confirm_restart(store))
                .disabled(move || store.busy()),
        )
        .child(menu_danger_row("홈으로", move || confirm_leave(store)))
}

fn confirm_restart(store: Store) {
    let answer = nsh_base::alert_dialog()
        .title("처음부터 다시 시작할까요?")
        .description("첫 턴이 확정되면 이 이야기의 자동 저장을 덮어씁니다. 수동 저장은 유지돼요.")
        .cancel("cancel", "취소")
        .destructive("restart", "다시 시작")
        .show();
    spawn(async move {
        if answer
            .await
            .is_ok_and(|reply| reply.action.as_deref() == Some("restart"))
        {
            store.restart();
        }
    });
}

/// Ask before leaving a running session.
fn confirm_leave(store: Store) {
    let answer = nsh_base::alert_dialog()
        .title("이야기를 나갈까요?")
        .description("생성 중인 내용은 취소됩니다. 확정된 턴까지만 자동 저장 대상이에요.")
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

/// The save/load dialog: clean slot cards inside the shared modal shell.
fn save_load_dialog(store: Store, dialog: Signal<Option<SaveLoadMode>>) -> impl IntoElement {
    let mode = dialog.get_untracked();
    let writing = mode == Some(SaveLoadMode::Save);
    let slots = signal(Vec::<story_persistence::SlotMeta>::new());
    let message = signal(String::from("저장 목록을 읽고 있어요…"));
    let loading = signal(false);
    spawn(async move {
        match store.save_slots(writing).await {
            Ok(rows) => {
                message.set(if rows.is_empty() {
                    "이 이야기의 저장 기록이 없어요.".into()
                } else {
                    String::new()
                });
                slots.set(rows);
            }
            Err(error) => message.set(error),
        }
    });

    let title = match mode {
        Some(SaveLoadMode::Save) => "저장",
        _ => "불러오기",
    };

    modal_page(
        title,
        "닫기",
        move || dialog.set(None),
        view()
            .gap_3()
            .child(when(
                move || !message.with(String::is_empty),
                move || {
                    text(move || message.get())
                        .text_sm()
                        .text_color(move || theme().muted_foreground)
                },
            ))
            .child(each(
                move || slots.get(),
                |slot: &story_persistence::SlotMeta| slot.slot_id.clone(),
                move |slot, _index| {
                    let meta = slot.get_untracked();
                    let occupied = !meta.story_id.is_empty();
                    let slot_label = if meta.slot_id.starts_with("autosave") {
                        "자동 저장"
                    } else {
                        &meta.slot_id
                    };
                    let primary_line = if occupied {
                        meta.description
                            .as_deref()
                            .unwrap_or(&meta.scene_label)
                            .to_string()
                    } else {
                        "빈 칸 — 여기에 저장".to_string()
                    };
                    let secondary_line = if occupied {
                        Some(format!("{} · {slot_label}", meta.story_id))
                    } else {
                        None
                    };
                    button()
                        .on_press(move || {
                            let meta = slot.get_untracked();
                            if !writing {
                                loading.set(true);
                                spawn(async move {
                                    store.load_slot(meta.slot_id).await;
                                    dialog.set(None);
                                });
                            } else if occupied {
                                let answer = nsh_base::alert_dialog()
                                    .title("저장 기록을 덮어쓸까요?")
                                    .description(format!(
                                        "{}의 {} 기록을 현재 이야기로 바꿉니다.",
                                        meta.story_id, meta.slot_id
                                    ))
                                    .cancel("cancel", "취소")
                                    .destructive("overwrite", "덮어쓰기")
                                    .show();
                                spawn(async move {
                                    if answer.await.is_ok_and(|reply| {
                                        reply.action.as_deref() == Some("overwrite")
                                    }) {
                                        store.save_to_slot(meta.slot_id, None, true);
                                        dialog.set(None);
                                    }
                                });
                            } else {
                                store.save_to_slot(meta.slot_id, None, false);
                                dialog.set(None);
                            }
                        })
                        .disabled(move || loading.get())
                        .w_full()
                        .min_h(px(56.0))
                        .items_start()
                        .rounded_xl()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || theme().card)
                        .px_4()
                        .py_3()
                        .gap_1()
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
                        .disabled_style(|s| s.opacity(0.45))
                        .child(
                            text(primary_line)
                                .text_base()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || {
                                    if occupied {
                                        theme().foreground
                                    } else {
                                        theme().muted_foreground
                                    }
                                }),
                        )
                        .child(secondary_line.map(|meta_text| {
                            text(meta_text)
                                .text_xs()
                                .text_color(move || theme().muted_foreground)
                        }))
                },
            )),
    )
}
