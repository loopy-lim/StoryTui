//! Narration editor modal: pick a turn, edit prose, or delete from that turn onward.

use nsh_base::{button, theme};
use nsh_core::prelude::*;
use story_core::engine_cmd::EngineCommand;
use story_model::uuid::Uuid;

use crate::store::Store;
use crate::ui::motion::{CARD_PRESS_SCALE, FAST};
use crate::ui::{
    Tone, callout, card, danger_ghost_button, ghost_button, modal_page, primary_button, separator,
    textarea,
};

pub(super) fn dialog(store: Store) -> impl IntoElement {
    let selected = store.editing_entry;
    modal_page(
        "본문 편집",
        "취소",
        move || store.set_editor(false),
        dynamic(move || {
            let entries = store.history();
            let mut body = view().gap_2p5();
            if let Some(id) = selected.get() {
                if let Some(entry) = entries.iter().find(|entry| entry.id == Some(id)) {
                    body = body
                        .child(
                            view()
                                .self_start()
                                .child(ghost_button("← 턴 목록으로", move || {
                                    selected.set(None)
                                })),
                        )
                        .child(edit(store, id, entry.turn, entry.narration.clone()));
                }
            } else {
                body = body.child(
                    text("수정할 턴을 고르세요.")
                        .text_sm()
                        .text_color(move || theme().muted_foreground),
                );
                for entry in entries.iter().rev() {
                    if let Some(id) = entry.id {
                        let preview: String = entry.narration.chars().take(40).collect();
                        let original = entry.narration.clone();
                        body = body.child(
                            button()
                                .on_press(move || {
                                    store.editing_draft.set(original.clone());
                                    selected.set(Some(id));
                                })
                                .w_full()
                                .min_h(px(46.0))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .rounded_xl()
                                .border_1()
                                .border_color(move || theme().border)
                                .bg(move || theme().card)
                                .px_4()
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
                                .child(
                                    text(format!("{}턴 · {preview}", entry.turn))
                                        .flex_1()
                                        .min_w_0()
                                        .text_sm()
                                        .text_color(move || theme().foreground),
                                )
                                .child(
                                    text("›")
                                        .text_base()
                                        .text_color(move || theme().muted_foreground),
                                ),
                        );
                    }
                }
            }
            body
        }),
    )
}

fn edit(store: Store, id: Uuid, turn: u32, original: String) -> impl IntoElement {
    let draft = store.editing_draft;
    let mut actions = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(primary_button(
            "수정 적용",
            move || {
                store.writing_blocked()
                    || draft
                        .with(|value| value.trim().is_empty() || value.trim() == original.trim())
            },
            move || {
                store.dispatch(EngineCommand::EditHistoryNarration {
                    entry_id: id,
                    narration: draft.get_untracked(),
                });
                store.set_editor(false);
            },
        ));
    if store.can_delete_from(id) {
        actions = actions.child(danger_ghost_button("이 턴부터 삭제…", move || {
            let answer = nsh_base::alert_dialog()
                .title("이 턴부터 삭제할까요?")
                .description(format!(
                    "{turn}턴과 이후 기록을 삭제하고 직전 턴으로 돌아갑니다. 자동 저장도 바뀝니다."
                ))
                .cancel("cancel", "취소")
                .destructive("delete", "삭제")
                .show();
            spawn(async move {
                if answer
                    .await
                    .is_ok_and(|reply| reply.action.as_deref() == Some("delete"))
                    && !store.writing_blocked()
                    && store.can_delete_from(id)
                {
                    store.dispatch(EngineCommand::DeleteHistoryFrom { entry_id: id });
                    store.set_editor(false);
                }
            });
        }));
    }

    card()
        .gap_3()
        .child(callout(
            Tone::Neutral,
            format!("{turn}턴 · 본문만 수정하며 선택지와 인물 상태는 바뀌지 않아요."),
        ))
        .child(
            textarea(
                "수정할 본문",
                move || draft.get(),
                move |value: &str| draft.set(value.to_owned()),
            )
            .min_h(px(200.0)),
        )
        .child(separator())
        .child(actions)
}
