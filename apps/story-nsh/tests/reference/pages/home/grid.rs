//! The character grid: rows of portrait cards, as wide as the window allows.
//!
//! A card's main press is the character: it continues the room played last.
//! The star on the portrait files it as a favorite, and **상세** opens the
//! details (the rooms, the edit form, a new chat).

use nsh_base::{button, theme};
use nsh_core::element::{ImageSrc, StyleRefinement};
use nsh_core::prelude::*;

use crate::dirs::PackMeta;
use crate::store::{Store, relative_time};
use crate::ui::motion::{CARD_PRESS_SCALE, FAST, stagger_enter};

/// Cards per row by the window's width.
fn columns(width: f32) -> usize {
    if width < 560.0 {
        2
    } else if width < 800.0 {
        3
    } else if width < 1040.0 {
        4
    } else {
        5
    }
}

/// The visible characters in rows, the last one padded so every card keeps
/// its width.
fn rows(packs: Vec<PackMeta>, columns: usize) -> Vec<Vec<Option<PackMeta>>> {
    let mut rows: Vec<Vec<Option<PackMeta>>> = packs
        .chunks(columns)
        .map(|chunk| chunk.iter().cloned().map(Some).collect())
        .collect();
    if let Some(last) = rows.last_mut()
        && last.len() < columns
    {
        last.resize_with(columns, || None);
    }
    rows
}

pub(super) fn grid(store: Store) -> impl IntoElement {
    let columns = columns(window().width.0);
    each(
        move || rows(store.visible_packs(), columns),
        |row: &Vec<Option<PackMeta>>| {
            row.iter()
                .flatten()
                .map(|meta| meta.dir_name.clone())
                .next()
                .unwrap_or_default()
        },
        move |row: ReadSignal<Vec<Option<PackMeta>>>, index| {
            let enter = stagger_enter(index.get_untracked());
            view()
                .flex_row()
                .items_start()
                .gap_3()
                .bind_motion(&enter)
                // The row keeps its key as cards join it, so its cards are
                // read tracked.
                .child(dynamic(move || {
                    row.get()
                        .into_iter()
                        .map(|meta| match meta {
                            Some(meta) => card(store, meta).into_element(),
                            None => view().flex_1().into_element(),
                        })
                        .collect::<Vec<AnyElement>>()
                }))
        },
    )
}

/// The language tag as a reader knows it, for a card without a creator.
fn friendly_language(code: &str) -> String {
    match code.trim().to_ascii_lowercase().as_str() {
        "ko" | "ko-kr" => "한국어".to_string(),
        "en" | "en-us" | "en-gb" => "English".to_string(),
        "ja" | "ja-jp" => "日本語".to_string(),
        "" => "이야기 팩".to_string(),
        other => other.to_string(),
    }
}

fn press_feedback(style: StyleRefinement) -> StyleRefinement {
    if reduce_motion() {
        style.opacity(0.85)
    } else {
        style.scale(CARD_PRESS_SCALE)
    }
}

fn focus_ring(style: StyleRefinement) -> StyleRefinement {
    style
        .outline(px(2.0))
        .outline_offset(px(2.0))
        .outline_color(move || theme().ring)
}

/// One character: the portrait with the favorite star, then the name, who
/// made it, the room played last and the way to its details.
fn card(store: Store, meta: PackMeta) -> impl IntoElement {
    let story_id = meta.story_id.clone();
    let title: SharedString = meta.title.clone().into();
    let initial: SharedString = meta
        .title
        .chars()
        .next()
        .map(String::from)
        .unwrap_or_default()
        .into();
    let cover = meta
        .cover
        .as_ref()
        .map(|path| ImageSrc::from(path.to_string_lossy().into_owned()));
    let language = friendly_language(&meta.language);
    let card = meta.card.clone();
    let character = {
        let dir_name = meta.dir_name.clone();
        move || store.character_meta(&dir_name)
    };

    let star = {
        let dir_name = meta.dir_name.clone();
        let star_title = title.clone();
        let favorite = {
            let character = character.clone();
            move || character().favorite
        };
        let label = favorite.clone();
        button()
            .on_press(move || store.toggle_favorite(&dir_name))
            .test_id(&format!("card-favorite-{}", meta.dir_name))
            .accessibility_label(move || {
                if label() {
                    SharedString::from(format!("{star_title} 즐겨찾기 해제"))
                } else {
                    SharedString::from(format!("{star_title} 즐겨찾기"))
                }
            })
            .selected(favorite)
            .size(px(36.0))
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(move || theme().background.opacity(0.82))
            .hover(|s| s.bg(move || theme().background))
            .active(press_feedback)
            .focus_visible(focus_ring)
            .child(
                text({
                    let character = character.clone();
                    move || {
                        if character().favorite {
                            "★".to_string()
                        } else {
                            "☆".to_string()
                        }
                    }
                })
                .text_lg()
                .text_color(move || theme().primary),
            )
    };

    let details = {
        let dir_name = meta.dir_name.clone();
        let details_title = title.clone();
        button()
            .on_press(move || store.show_details(Some(dir_name.clone())))
            .test_id(&format!("card-details-{}", meta.dir_name))
            .accessibility_label(move || SharedString::from(format!("{details_title} 상세")))
            .min_h(px(32.0))
            .px_2()
            .items_center()
            .justify_center()
            .rounded(move || theme().radius)
            .hover(|s| s.bg(move || theme().accent))
            .active(press_feedback)
            .focus_visible(focus_ring)
            .child(
                text("상세")
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || theme().primary),
            )
    };

    let open = meta.clone();
    button()
        .on_press(move || store.open_pack(open.clone()))
        .test_id(&format!("card-{}", meta.dir_name))
        .flex_1()
        .min_w_0()
        .items_start()
        .p_0()
        .rounded_xl()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .overflow_hidden()
        .hover(|s| {
            s.border_color(move || theme().ring)
                .bg(move || theme().accent.opacity(0.35))
        })
        .active(press_feedback)
        .transition_transform()
        .duration(FAST)
        .focus_visible(focus_ring)
        .child(
            view()
                .w_full()
                .aspect_ratio(0.75)
                .relative()
                .overflow_hidden()
                .bg(move || theme().primary.opacity(0.09))
                .child(
                    cover
                        .clone()
                        .map(|cover| image(cover).object_fit(ResizeMode::Cover).w_full().h_full()),
                )
                .child(when(cover.is_none(), move || {
                    view()
                        .absolute()
                        .inset_0()
                        .items_center()
                        .justify_center()
                        .child(
                            text(initial.clone())
                                .font_family("serif")
                                .text_4xl()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().primary),
                        )
                }))
                .child(view().absolute().top_1p5().right_1p5().child(star)),
        )
        .child(
            view()
                .w_full()
                .p_3()
                .gap_1()
                .items_start()
                .child(
                    text(title)
                        .w_full()
                        .truncate()
                        .text_base()
                        .font_family("serif")
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().foreground),
                )
                .child({
                    let character = character.clone();
                    text(move || {
                        let creator = character()
                            .creator
                            .or_else(|| card.as_ref().and_then(|card| card.creator.clone()));
                        creator
                            .map(|creator| format!("만든 사람 · {creator}"))
                            .unwrap_or_else(|| language.clone())
                    })
                    .w_full()
                    .truncate()
                    .text_xs()
                    .text_color(move || theme().muted_foreground)
                })
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text(move || {
                                store
                                    .rooms(&story_id)
                                    .first()
                                    .map(|room| {
                                        format!("{} · {}", room.name, relative_time(room.saved_at))
                                    })
                                    .unwrap_or_else(|| "아직 대화 없음".to_string())
                            })
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(move || theme().muted_foreground),
                        )
                        .child(details),
                ),
        )
}
