//! The character edit form: the name and description, written into the
//! pack's files, and the creator, folder and tags kept in the library.

use nsh_base::theme;
use nsh_core::prelude::*;

use crate::store::{CharacterEdit, Store, description_of, parse_tags};
use crate::ui::{field, ghost_button, modal_page, primary_button, text_input, textarea};

pub(super) fn dialog(store: Store) -> AnyElement {
    let Some(meta) = store.details().and_then(|dir| store.pack_of(&dir)) else {
        return view().into_element();
    };
    let character = store.character_meta(&meta.dir_name);
    let name = signal(meta.title.clone());
    let description = signal(description_of(&meta));
    let creator = signal(character.creator.unwrap_or_default());
    let folder = signal(character.folder.unwrap_or_default());
    let tags = signal(character.tags.join(", "));
    let error = signal(String::new());
    let saving = signal(false);
    let close = move || {
        if !saving.get_untracked() {
            store.edit_character(false);
        }
    };

    modal_page(
        "캐릭터 편집",
        "취소",
        close,
        view()
            .gap_3()
            .child(field(
                "이름",
                Some("서재와 대화에 표시되는 이름이에요."),
                text_input(
                    "이름",
                    move || name.get(),
                    move |text| name.set(text.to_owned()),
                )
                .test_id("edit-name"),
            ))
            .child(field(
                "설명",
                Some("캐릭터의 성격과 배경. 대화를 만들 때 함께 쓰여요."),
                textarea(
                    "설명",
                    move || description.get(),
                    move |text| description.set(text.to_owned()),
                )
                .test_id("edit-description"),
            ))
            .child(field(
                "만든 사람",
                None,
                text_input(
                    "만든 사람",
                    move || creator.get(),
                    move |text| creator.set(text.to_owned()),
                )
                .test_id("edit-creator"),
            ))
            .child(field(
                "폴더",
                Some("비워 두면 폴더 없음"),
                text_input(
                    "폴더",
                    move || folder.get(),
                    move |text| folder.set(text.to_owned()),
                )
                .test_id("edit-folder"),
            ))
            .child(field(
                "태그 (쉼표로 구분)",
                None,
                text_input(
                    "태그",
                    move || tags.get(),
                    move |text| tags.set(text.to_owned()),
                )
                .test_id("edit-tags"),
            ))
            .child(when(
                move || !error.get().is_empty(),
                move || {
                    text(move || error.get())
                        .role(AccessibilityRole::Alert)
                        .text_sm()
                        .text_color(move || theme().destructive)
                },
            ))
            .child(
                view()
                    .flex_row()
                    .gap_2()
                    .justify_end()
                    .child(ghost_button("취소", close))
                    .child(primary_button(
                        move || {
                            if saving.get() {
                                "저장 중..."
                            } else {
                                "저장"
                            }
                        },
                        move || saving.get(),
                        move || {
                            saving.set(true);
                            error.set(String::new());
                            let edit = CharacterEdit {
                                name: name.get_untracked(),
                                description: description.get_untracked(),
                                creator: non_empty(creator.get_untracked()),
                                tags: parse_tags(&tags.get_untracked()),
                                folder: non_empty(folder.get_untracked()),
                            };
                            let meta = meta.clone();
                            store.spawn_session(async move {
                                match store.save_character(&meta, edit).await {
                                    Ok(()) => store.edit_character(false),
                                    Err(message) => {
                                        error.set(message);
                                        saving.set(false);
                                    }
                                }
                            });
                        },
                    )),
            ),
    )
    .into_element()
}

fn non_empty(text: String) -> Option<String> {
    let text = text.trim().to_owned();
    (!text.is_empty()).then_some(text)
}
