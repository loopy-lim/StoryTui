//! Backup and data-migration modal: export native ZIP backups or import StoryTUI / RisuAI archives.

use crate::{
    store::Store,
    ui::{
        Tone, callout, card, choice_chip, ghost_button, modal_page, primary_button,
        secondary_button, section_title, separator, subtle_card, toggle_switch,
    },
};
use nsh_base::theme;
use nsh_core::prelude::*;

pub(super) fn dialog(store: Store, open: Signal<bool>) -> impl IntoElement {
    let state = store.transfer;
    let selected = signal(None::<String>);
    let restore_settings = signal(false);
    modal_page(
        "백업 · 데이터 이전",
        "닫기",
        move || {
            if !state.busy.get_untracked() {
                state.clear();
                open.set(false);
            }
        },
        view()
            .gap_4()
            .child(when(
                move || !state.status.with(String::is_empty),
                move || callout(Tone::Neutral, move || state.status.get()),
            ))
            .child(dynamic(move || {
                let Some(preview) = state.preview.get() else {
                    let mut choices = view().flex_row().flex_wrap().gap_1p5().child(choice_chip(
                        "전체",
                        move || selected.get().is_none(),
                        move || selected.set(None),
                    ));
                    for pack in store.packs() {
                        let id = pack.dir_name;
                        let value = id.clone();
                        choices = choices.child(choice_chip(
                            pack.title,
                            move || selected.get().as_ref() == Some(&id),
                            move || selected.set(Some(value.clone())),
                        ));
                    }
                    return view()
                        .gap_4()
                        .child(
                            card()
                                .gap_3()
                                .child(section_title("내보내기"))
                                .child(
                                    text("전체 백업에는 이야기, 에셋, 저장 기록과 설정·프리셋이 들어갑니다. 이야기 하나를 선택하면 그 팩과 저장만 담아요.")
                                        .text_sm()
                                        .line_height(px(21.0))
                                        .text_color(move || theme().foreground),
                                )
                                .child(choices)
                                .child(callout(
                                    Tone::Neutral,
                                    "API 키는 제외됩니다. ZIP 파일에 대화와 이미지가 암호화되지 않은 채 저장되니 안전한 곳을 선택하세요.",
                                ))
                                .child(view().self_start().child(primary_button(
                                    move || {
                                        if selected.get().is_some() {
                                            "선택한 이야기 내보내기"
                                        } else {
                                            "전체 백업 저장"
                                        }
                                    },
                                    move || state.busy.get(),
                                    move || store.export_backup(selected.get_untracked()),
                                ))),
                        )
                        .child(
                            card()
                                .gap_3()
                                .child(section_title("가져오기"))
                                .child(
                                    text("StoryTUI ZIP 또는 RisuAI 로컬 백업(.bin), database.risudat, 데이터베이스 JSON · 최대 32 GiB, 10만 파일. 복원할 때는 압축을 푼 용량의 두 배만큼 여유 공간을 확보하세요.")
                                        .text_sm()
                                        .line_height(px(21.0))
                                        .text_color(move || theme().foreground),
                                )
                                .child(view().self_start().child(secondary_button(
                                    "백업 파일 선택…",
                                    move || {
                                        restore_settings.set(false);
                                        store.pick_backup();
                                    },
                                ))),
                        );
                };

                let mut summary = card()
                    .gap_3()
                    .child(section_title(preview.title))
                    .child(
                        text(preview.details)
                            .text_sm()
                            .line_height(px(21.0))
                            .text_color(move || theme().foreground),
                    )
                    .child(
                        text("기존 이야기와 저장은 덮어쓰지 않습니다.")
                            .text_xs()
                            .text_color(move || theme().muted_foreground),
                    );

                if !preview.warnings.is_empty() {
                    let mut warnings_box = subtle_card()
                        .border_color(move || {
                            theme()
                                .color("warning")
                                .unwrap_or(theme().border)
                                .opacity(0.32)
                        })
                        .gap_1()
                        .px_3()
                        .py_2();
                    for warning in preview.warnings.iter().take(12) {
                        warnings_box = warnings_box.child(
                            text(warning.clone())
                                .text_xs()
                                .line_height(px(18.0))
                                .text_color(move || theme().muted_foreground),
                        );
                    }
                    if preview.warnings.len() > 12 {
                        warnings_box = warnings_box.child(
                            text(format!("외 {}건", preview.warnings.len() - 12))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().foreground),
                        );
                    }
                    summary = summary.child(warnings_box);
                }

                if preview.has_settings {
                    summary = summary.child(separator()).child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                text(if preview.native {
                                    "현재 설정·프리셋·모듈을 백업으로 교체"
                                } else {
                                    "RisuAI 프리셋·모듈 추가 · 같은 이름은 유지"
                                })
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .text_color(move || theme().foreground),
                            )
                            .child(toggle_switch(
                                move || restore_settings.get(),
                                move |value: &bool| restore_settings.set(*value),
                            )),
                    );
                }

                view().gap_3().child(summary).child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .child(ghost_button("취소", move || {
                            if !state.busy.get_untracked() {
                                state.clear();
                            }
                        }))
                        .child(primary_button(
                            "확인하고 가져오기",
                            move || {
                                state.busy.get()
                                    || (preview.additions == 0 && !restore_settings.get())
                            },
                            move || store.restore_backup(restore_settings.get_untracked()),
                        )),
                )
            })),
    )
}
