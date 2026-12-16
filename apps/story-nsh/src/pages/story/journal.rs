//! Story journal modal: cast relationships, memories, lorebook, and narration speech.

use nsh_base::theme;
use nsh_core::prelude::*;
use story_core::engine_cmd::EngineCommand;

use crate::store::Store;
use crate::ui::{
    card, ghost_button, modal_page, primary_button, secondary_button, section_title, textarea,
};

fn lore_editor(store: Store, lore: Signal<Vec<story_model::LorebookEntry>>) -> impl IntoElement {
    let saving = signal(false);
    let status = signal(String::new());
    let selected = signal(None::<usize>);
    let mut section = view().gap_3().child(section_title("로어북"));
    if lore.get_untracked().is_empty() {
        return section.child(
            card().child(
                text("등록된 항목이 없어요.")
                    .text_sm()
                    .text_color(move || theme().muted_foreground),
            ),
        );
    }
    section = section.child(
        text("항목을 바꾸면 다음 생성부터 적용됩니다. 팩에 저장하면 서재에서 다시 열 때도 유지됩니다.")
            .text_xs()
            .text_color(move || theme().muted_foreground),
    );
    let apply = move || {
        store.dispatch(EngineCommand::SetLorebookEntries {
            entries: lore.get_untracked(),
        });
        status.set("현재 세션에 적용했어요.".into());
    };
    section
        .child(dynamic(move || {
            let mut list = view().gap_3();
            for (index, entry) in lore.get().into_iter().enumerate() {
                let label = entry.comment.filter(|s| !s.is_empty()).unwrap_or(entry.id);
                let action = if entry.enabled { "끄기" } else { "켜기" };
                let mut item_card = card().gap_3().child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(secondary_button(
                            format!("{label} · {action}"),
                            move || {
                                if store.writing_blocked()
                                    || saving.get_untracked()
                                    || selected.get_untracked().is_some()
                                {
                                    return;
                                }
                                lore.update(|items| items[index].enabled = !items[index].enabled);
                                apply();
                            },
                        )),
                );
                if selected.get() == Some(index) {
                    let draft = signal(entry.content);
                    item_card = item_card
                        .child(textarea(
                            "로어북 내용",
                            move || draft.get(),
                            move |v: &str| draft.set(v.to_owned()),
                        ))
                        .child(
                            view()
                                .flex_row()
                                .gap_2()
                                .child(primary_button(
                                    "항목 적용",
                                    move || {
                                        store.writing_blocked()
                                            || draft
                                                .with(|v| v.trim().is_empty() || v.len() > 65536)
                                    },
                                    move || {
                                        lore.update(|items| {
                                            items[index].content =
                                                draft.get_untracked().trim().to_owned()
                                        });
                                        selected.set(None);
                                        apply();
                                    },
                                ))
                                .child(ghost_button("편집 취소", move || selected.set(None))),
                        );
                } else {
                    item_card = item_card
                        .child(
                            text(entry.content)
                                .text_sm()
                                .text_color(move || theme().foreground),
                        )
                        .child(view().self_start().child(ghost_button(
                            "내용 편집",
                            move || {
                                if !saving.get_untracked() && selected.get_untracked().is_none() {
                                    selected.set(Some(index));
                                }
                            },
                        )));
                }
                list = list.child(item_card);
            }
            list
        }))
        .child(view().self_start().child(primary_button(
            "이 팩에 로어북 저장",
            move || saving.get() || store.writing_blocked() || selected.get().is_some(),
            move || {
                saving.set(true);
                let entries = lore.get_untracked();
                spawn(async move {
                    let result = store.save_lorebook(entries).await;
                    status.set(match result {
                        Ok(()) => "팩에 저장했어요. 다시 열면 새 기본값을 사용해요.".into(),
                        Err(error) => error,
                    });
                    saving.set(false);
                });
            },
        )))
        .child(when(
            move || !status.with(String::is_empty),
            move || {
                text(move || status.get())
                    .text_sm()
                    .text_color(move || theme().muted_foreground)
            },
        ))
}

pub(super) fn dialog(store: Store, open: Signal<bool>) -> impl IntoElement {
    let (memories, entries) = store.journal();
    let lore = signal(entries);

    let mut cast_section = view().gap_2p5().child(section_title("등장인물"));
    if let Some(view_model) = store.view() {
        if view_model.cast.is_empty() {
            cast_section = cast_section.child(
                card().child(
                    text("아직 등장인물 정보가 없어요.")
                        .text_sm()
                        .text_color(move || theme().muted_foreground),
                ),
            );
        } else {
            let mut cast_list = card().gap_2p5();
            for actor in view_model.cast {
                cast_list = cast_list.child(
                    text(format!(
                        "{} · 호감 {} · 신뢰 {} · 긴장 {}",
                        actor.name, actor.affection, actor.trust, actor.tension
                    ))
                    .text_sm()
                    .tabular_nums()
                    .text_color(move || theme().foreground),
                );
            }
            cast_section = cast_section.child(cast_list);
        }
    }

    let mut memory_section = view()
        .gap_2p5()
        .child(section_title(format!("기억 {}개", memories.len())));
    if memories.is_empty() {
        memory_section = memory_section.child(
            card().child(
                text("아직 쌓인 기억이 없어요.")
                    .text_sm()
                    .text_color(move || theme().muted_foreground),
            ),
        );
    } else {
        for memory in memories.into_iter().rev() {
            let mut lines = vec![format!(
                "{}턴 · 중요도 {}",
                memory.created_turn, memory.importance
            )];
            lines.extend(memory.interpretation);
            for fact in memory.facts {
                lines.push(format!(
                    "{} · {} · {}",
                    fact.subject, fact.predicate, fact.object
                ));
            }
            memory_section = memory_section.child(
                card().child(
                    text(lines.join("\n"))
                        .text_sm()
                        .text_color(move || theme().foreground),
                ),
            );
        }
    }

    modal_page(
        "이야기 기록",
        "닫기",
        move || open.set(false),
        view()
            .gap_6()
            .child(cast_section)
            .child(memory_section)
            .child(lore_editor(store, lore))
            .child(super::playback::speech(store)),
    )
}
