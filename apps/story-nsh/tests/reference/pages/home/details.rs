//! The character's details: who made it, what it shows, its description
//! and counts, the rooms played in, and the ways to continue one, start a
//! new chat or edit the character.

use nsh_base::{button, theme};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use crate::dirs::PackMeta;
use crate::store::{RoomMeta, Store, description_of, parse_tags, relative_time};
use crate::ui::motion::{CARD_PRESS_SCALE, FAST};
use crate::ui::{
    card, choice_chip, empty_state, ghost_button, menu_danger_row, menu_row, modal_page,
    overflow_menu, primary_button, secondary_button, section_title, text_input, toggle_switch,
};

/// The character the open details show.
pub(super) fn shown(store: &Store) -> Option<PackMeta> {
    store.details().and_then(|dir| store.pack_of(&dir))
}

/// The details of the open character, rebuilt when the library rescans (an
/// edit changes what they show).
pub(super) fn dialog(store: Store) -> AnyElement {
    view()
        .child(dynamic(move || {
            store.packs();
            content(store)
        }))
        .into_element()
}

fn content(store: Store) -> AnyElement {
    let Some(meta) = shown(&store) else {
        return view().into_element();
    };
    let story_id = meta.story_id.clone();
    let busy = move || store.opening() || store.loading_packs();
    let continue_latest = {
        move || {
            if let Some(meta) = shown(&store) {
                store.open_pack(meta);
            }
        }
    };
    let new_chat = {
        move || {
            if let Some(meta) = shown(&store) {
                store.new_chat(meta);
            }
        }
    };

    modal_page(
        meta.title.clone(),
        "닫기",
        move || store.show_details(None),
        view()
            .gap_4()
            .child(header(store, meta.clone()))
            .child(counts(store, meta.clone()))
            .child(
                view()
                    .gap_2()
                    .child(section_title("설명"))
                    .child(description(meta.clone())),
            )
            .child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .gap_2()
                    .child(primary_button("이어하기", busy, continue_latest))
                    .child(secondary_button("새 대화…", new_chat))
                    .child(ghost_button("편집…", move || {
                        store.edit_character(true)
                    })),
            )
            .child(filing(store, meta.dir_name.clone()))
            .child(rooms(store, story_id)),
    )
    .into_element()
}

/// The portrait, the name, who made it, its folder and tags.
fn header(store: Store, meta: PackMeta) -> impl IntoElement {
    let character = {
        let dir_name = meta.dir_name.clone();
        move || store.character_meta(&dir_name)
    };
    let creator = {
        let character = character.clone();
        let card = meta.card.clone();
        move || {
            character()
                .creator
                .or_else(|| card.as_ref().and_then(|card| card.creator.clone()))
                .map(|creator| format!("만든 사람 · {creator}"))
                .unwrap_or_else(|| "만든 사람 없음".to_string())
        }
    };
    let folder = {
        let character = character.clone();
        move || {
            character()
                .folder
                .map(|folder| format!("폴더 · {folder}"))
                .unwrap_or_default()
        }
    };
    let tags = {
        let character = character.clone();
        move || character().tags
    };
    view()
        .flex_row()
        .items_start()
        .gap_4()
        .child(portrait(&meta, px(112.0), px(150.0)))
        .child(
            view()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    text(meta.title.clone())
                        .text_xl()
                        .font_family("serif")
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(creator)
                        .text_sm()
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(folder)
                        .text_sm()
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap_1p5()
                        .child(each(
                            tags,
                            |tag: &String| tag.clone(),
                            move |tag: ReadSignal<String>, _| {
                                chip(move || format!("#{}", tag.get()), move || theme().muted)
                            },
                        ))
                        .child(each(
                            move || meta.genres.clone(),
                            |genre: &String| genre.clone(),
                            move |genre: ReadSignal<String>, _| {
                                chip(move || genre.get(), move || theme().primary.opacity(0.12))
                            },
                        )),
                ),
        )
}

/// The character's portrait at a given size, or its initial when the pack
/// has no image.
fn portrait(meta: &PackMeta, width: Points, height: Points) -> impl IntoElement {
    let cover = meta
        .cover
        .as_ref()
        .map(|path| ImageSrc::from(path.to_string_lossy().into_owned()));
    let initial: SharedString = meta
        .title
        .chars()
        .next()
        .map(String::from)
        .unwrap_or_default()
        .into();
    view()
        .w(width)
        .h(height)
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded_xl()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().primary.opacity(0.09))
        .child(
            cover
                .clone()
                .map(|cover| image(cover).object_fit(ResizeMode::Cover).w_full().h_full()),
        )
        .child(when(cover.is_none(), move || {
            text(initial.clone())
                .font_family("serif")
                .text_4xl()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().primary)
        }))
}

fn chip(
    label: impl IntoReactive<SharedString>,
    bg: impl Fn() -> AdaptiveColor + 'static,
) -> impl IntoElement {
    view()
        .px_2()
        .py_0p5()
        .rounded_full()
        .bg(bg)
        .child(text(label).text_xs().text_color(move || theme().foreground))
}

fn stat(label: &'static str, value: impl IntoReactive<SharedString>) -> impl IntoElement {
    view()
        .gap_0p5()
        .items_start()
        .child(
            text(value)
                .text_lg()
                .font_family("serif")
                .tabular_nums()
                .text_color(move || theme().foreground),
        )
        .child(
            text(label)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
}

/// Portrait and image counts, greetings, lorebook entries and rooms.
fn counts(store: Store, meta: PackMeta) -> impl IntoElement {
    let room_count = {
        let story_id = meta.story_id.clone();
        move || {
            store.library.rooms.get();
            format!("{}개", store.rooms(&story_id).len())
        }
    };
    card()
        .flex_row()
        .flex_wrap()
        .gap_6()
        .child(stat("초상화", format!("{}장", meta.portraits)))
        .child(stat("장면 이미지", format!("{}개", meta.images)))
        .child(stat("인사말", format!("{}개", meta.greetings + 1)))
        .child(stat("로어북", format!("{}항목", meta.lorebook)))
        .child(stat("대화 방", room_count))
}

fn is_long(text: &str) -> bool {
    text.lines().count() > 8 || text.chars().count() > 360
}

/// The description, cut to eight lines until asked for all of it.
fn description(meta: PackMeta) -> impl IntoElement {
    let expanded = signal(false);
    let current = {
        let meta = meta.clone();
        move || description_of(&meta)
    };
    let long = {
        let current = current.clone();
        move || is_long(&current())
    };
    view()
        .gap_2()
        .items_start()
        .child(dynamic(move || {
            let text_value = current();
            let lines = if expanded.get() || !is_long(&text_value) {
                0
            } else {
                8
            };
            text(text_value)
                .number_of_lines(lines)
                .text_sm()
                .line_height(px(22.0))
                .text_color(move || theme().foreground)
        }))
        .child(when(long, move || {
            ghost_button(
                move || {
                    if expanded.get() {
                        "접기"
                    } else {
                        "더 보기"
                    }
                },
                move || expanded.update(|expanded| *expanded = !*expanded),
            )
        }))
}

/// The user's own filing: the favorite switch, the folder and the tags.
fn filing(store: Store, dir_name: String) -> impl IntoElement {
    let new_tag = signal(String::new());
    let new_folder = signal(String::new());
    let character = {
        let dir_name = dir_name.clone();
        move || store.character_meta(&dir_name)
    };
    let favorite = {
        let character = character.clone();
        move || character().favorite
    };
    let set_favorite = {
        let dir_name = dir_name.clone();
        move |favorite: &bool| store.set_favorite(&dir_name, *favorite)
    };
    let set_folder = {
        let dir_name = dir_name.clone();
        move |folder: Option<String>| store.set_folder(&dir_name, folder)
    };
    let set_tags = {
        let dir_name = dir_name.clone();
        move |tags: Vec<String>| store.set_tags(&dir_name, tags)
    };
    let folders = {
        move || {
            store
                .folders_and_tags()
                .0
                .into_iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
        }
    };
    view()
        .gap_3()
        .child(section_title("정리"))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    text("즐겨찾기")
                        .flex_1()
                        .text_sm()
                        .text_color(move || theme().foreground),
                )
                .child(toggle_switch(favorite, set_favorite)),
        )
        .child(
            view()
                .gap_2()
                .child(
                    text("폴더")
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().foreground),
                )
                .child(each(folders, |name: &String| name.clone(), {
                    let character = character.clone();
                    let set_folder = set_folder.clone();
                    move |folder: ReadSignal<String>, _| {
                        let selected = {
                            let character = character.clone();
                            move || character().folder.as_deref() == Some(folder.get().as_str())
                        };
                        let assign = {
                            let selected = selected.clone();
                            let set_folder = set_folder.clone();
                            move || {
                                let next = if selected() {
                                    None
                                } else {
                                    Some(folder.get_untracked())
                                };
                                set_folder(next)
                            }
                        };
                        choice_chip(move || folder.get(), selected, assign)
                    }
                }))
                .child(
                    text_input(
                        "새 폴더 이름을 쓰고 Enter",
                        move || new_folder.get(),
                        move |text| new_folder.set(text.to_owned()),
                    )
                    .test_id("filing-folder")
                    .on_submit({
                        let set_folder = set_folder.clone();
                        move |text: &str| {
                            set_folder(Some(text.to_owned()));
                            new_folder.set(String::new());
                        }
                    }),
                ),
        )
        .child(
            view()
                .gap_2()
                .child(
                    text("태그")
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().foreground),
                )
                .child(each(
                    {
                        let character = character.clone();
                        move || character().tags
                    },
                    |tag: &String| tag.clone(),
                    {
                        let set_tags = set_tags.clone();
                        let character = character.clone();
                        move |tag: ReadSignal<String>, _| {
                            let set_tags = set_tags.clone();
                            let character = character.clone();
                            button()
                                .on_press(move || {
                                    let kept = character()
                                        .tags
                                        .into_iter()
                                        .filter(|current| *current != tag.get_untracked())
                                        .collect();
                                    set_tags(kept);
                                })
                                .accessibility_label(move || {
                                    SharedString::from(format!("태그 {} 지우기", tag.get()))
                                })
                                .min_h(px(32.0))
                                .px_2()
                                .py_0p5()
                                .rounded_full()
                                .bg(move || theme().muted)
                                .hover(|s| s.bg(move || theme().accent))
                                .focus_visible(|s| {
                                    s.outline(px(2.0))
                                        .outline_offset(px(2.0))
                                        .outline_color(move || theme().ring)
                                })
                                .child(
                                    text(move || format!("#{} ×", tag.get()))
                                        .text_xs()
                                        .text_color(move || theme().foreground),
                                )
                        }
                    },
                ))
                .child(
                    text_input(
                        "태그 추가 (쉼표로 구분) · Enter",
                        move || new_tag.get(),
                        move |text| new_tag.set(text.to_owned()),
                    )
                    .test_id("filing-tag")
                    .on_submit({
                        let set_tags = set_tags.clone();
                        let character = character.clone();
                        move |text: &str| {
                            let mut tags = character().tags;
                            tags.extend(parse_tags(text));
                            set_tags(tags);
                            new_tag.set(String::new());
                        }
                    }),
                ),
        )
}

/// The rooms played in: tap one to continue it; a named one can be renamed
/// or deleted from its menu.
fn rooms(store: Store, story_id: String) -> impl IntoElement {
    let renaming = signal(None::<String>);
    let name = signal(String::new());
    let list = {
        let story_id = story_id.clone();
        move || store.rooms(&story_id)
    };
    view()
        .gap_3()
        .child(section_title("대화 방"))
        .child(
            text("방마다 진행이 따로 저장돼요. 방을 골라 이어하거나 새 대화를 시작하세요.")
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .child(when(
            {
                let list = list.clone();
                move || list().is_empty()
            },
            move || empty_state("아직 대화가 없어요", "이어하기로 첫 장면부터 시작해 보세요"),
        ))
        .child(each(
            list,
            |room: &RoomMeta| room.slot_id.clone(),
            move |room: ReadSignal<RoomMeta>, _| {
                let slot = room.get_untracked().slot_id;
                let editing = {
                    let renaming = renaming;
                    let slot = slot.clone();
                    move || renaming.get().as_deref() == Some(slot.as_str())
                };
                let open = {
                    move || {
                        if let Some(meta) = shown(&store) {
                            store.open_room(meta, room.get_untracked().slot_id);
                        }
                    }
                };
                let start_rename = {
                    let renaming = renaming;
                    let name = name;
                    move || {
                        name.set(room.get_untracked().name);
                        renaming.set(Some(room.get_untracked().slot_id));
                    }
                };
                let save = {
                    let renaming = renaming;
                    let name = name;
                    move || {
                        store.rename_room(&room.get_untracked(), &name.get_untracked());
                        renaming.set(None);
                    }
                };
                let menu = {
                    let editing = editing.clone();
                    move || !editing() && !room.get().default
                };
                view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(when(
                        {
                            let editing = editing.clone();
                            move || !editing()
                        },
                        move || {
                            button()
                                .on_press(open)
                                .flex_1()
                                .min_w_0()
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
                                    text(move || room.get().name)
                                        .text_base()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().foreground),
                                )
                                .child(
                                    text(move || {
                                        let room = room.get();
                                        format!("{} · {}", relative_time(room.saved_at), room.scene)
                                    })
                                    .text_xs()
                                    .text_color(move || theme().muted_foreground),
                                )
                        },
                    ))
                    .child(when(editing.clone(), move || {
                        view()
                            .flex_1()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                text_input(
                                    "대화 방 이름",
                                    move || name.get(),
                                    move |text| name.set(text.to_owned()),
                                )
                                .test_id("room-name")
                                .flex_1()
                                .on_submit(move |_: &str| save()),
                            )
                            .child(ghost_button("저장", save))
                            .child(ghost_button("취소", move || renaming.set(None)))
                    }))
                    .child(when(menu, move || {
                        overflow_menu("대화 방 메뉴")
                            .child(menu_row("이름 변경…", start_rename))
                            .child(menu_danger_row("삭제…", move || {
                                confirm_delete(store, room.get_untracked())
                            }))
                    }))
            },
        ))
}

fn confirm_delete(store: Store, room: RoomMeta) {
    let answer = nsh_base::alert_dialog()
        .title("대화 방을 지울까요?")
        .description(format!(
            "'{}'의 저장을 지워요. 다른 방과 수동 저장은 그대로예요.",
            room.name
        ))
        .cancel("cancel", "취소")
        .destructive("delete", "삭제")
        .show();
    spawn(async move {
        if answer
            .await
            .is_ok_and(|reply| reply.action.as_deref() == Some("delete"))
        {
            store.delete_room(&room);
        }
    });
}
