//! The library: the character grid and where a session starts.
//!
//! The grid shows every pack as a character: its portrait, name, favorite
//! star and the room played last. Pressing the character continues that room
//! (a fresh game picks a greeting first); **상세** opens the details, where
//! the other rooms, the edit form and a new chat live. Favorites, folders,
//! tags and the sort are the user's own filing, kept in `library.json`.

mod backups;
mod details;
mod edit;
mod greetings;
mod grid;

use nsh_base::{nav_page, theme};
use nsh_core::prelude::*;

use crate::store::{Filter, Sort, Store};
use crate::ui::{
    Tone, choice_chip, empty_state, ghost_button, notice_banner, page_header_with_action,
    secondary_button, segmented_tabs, spinner_row, status_badge, text_input, uses_custom_header,
};

/// The library page (the stack's root).
pub(crate) fn home_page() -> NavPage {
    let store = Store::from_context();
    let backups_open = signal(false);
    let settings_btn = || {
        ghost_button("설정…", || {
            crate::nav::push(crate::nav::Route::Settings)
        })
    };

    nav_page()
        .title("서재")
        .bg(move || theme().background)
        .child(page_header_with_action("서재", Some(settings_btn())))
        .when(!uses_custom_header(), |page| {
            page.header_right(settings_btn())
        })
        .child(when(
            move || backups_open.get(),
            move || backups::dialog(store, backups_open),
        ))
        .child(when(
            move || store.greeting_prompt(),
            move || greetings::dialog(store),
        ))
        .child(when(
            move || {
                store.details().is_some() && !store.editing_character() && !store.greeting_prompt()
            },
            move || details::dialog(store),
        ))
        .child(when(
            move || store.editing_character(),
            move || edit::dialog(store),
        ))
        .child(
            scroll()
                .bg(move || theme().background)
                .flex_1()
                .min_h(px(0.0))
                .child(
                    view()
                        .p_4()
                        .pb_safe_area_plus(px(24.0))
                        .gap_4()
                        .max_w(px(960.0))
                        .w_full()
                        .self_center()
                        .child(when(
                            move || store.notice().is_some(),
                            move || {
                                notice_banner(store.notice_signal(), move || store.dismiss_notice())
                            },
                        ))
                        .child(when(
                            move || !store.settings().chose_layout,
                            move || {
                                view()
                                    .gap_2()
                                    .child(crate::ui::section_title(
                                        "어떻게 읽을까요? · 이야기 안에서도 바꿀 수 있어요",
                                    ))
                                    .child(crate::ui::segmented_tabs(
                                        crate::pages::story::modes(),
                                        move || store.settings().reading,
                                        move |mode| {
                                            store.set_layout(
                                                crate::settings::Layout {
                                                    mode,
                                                    ..Default::default()
                                                },
                                                false,
                                            )
                                        },
                                    ))
                            },
                        ))
                        .child(toolbar(store))
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(section_count(store))
                                .child(status_badge(
                                    move || {
                                        if store.settings().mode == "server" {
                                            "서버 모드"
                                        } else {
                                            "오프라인 엔진"
                                        }
                                    },
                                    Tone::Neutral,
                                ))
                                .child(view().flex_1())
                                .child((idiom() != nsh_core::platform::Idiom::Terminal).then(
                                    || {
                                        secondary_button("카드 가져오기…", move || {
                                            store.import_card()
                                        })
                                    },
                                ))
                                .child((idiom() != nsh_core::platform::Idiom::Terminal).then(
                                    || {
                                        secondary_button("백업 · 데이터 이전", move || {
                                            if !store.opening() && !store.loading_packs() {
                                                backups_open.set(true);
                                            }
                                        })
                                    },
                                )),
                        )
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
                                    "아직 캐릭터가 없어요",
                                    "카드를 가져오거나 stories 폴더에 Story Pack을 넣어 보세요",
                                )
                            },
                        ))
                        .child(when(
                            move || {
                                !store.loading_packs()
                                    && !store.packs().is_empty()
                                    && store.visible_packs().is_empty()
                            },
                            move || {
                                empty_state(
                                    "검색 결과가 없어요",
                                    "다른 검색어나 필터를 시도해 보세요",
                                )
                            },
                        ))
                        .child(dynamic(move || grid::grid(store))),
                ),
        )
}

/// The search field, the filter chips and the sort tabs.
fn toolbar(store: Store) -> impl IntoElement {
    view()
        .gap_3()
        .child(
            text_input(
                "이름, 만든 사람, 태그로 찾기",
                move || store.query(),
                move |text| store.set_query(text.to_owned()),
            )
            .test_id("library-search"),
        )
        .child(filter_chips(store))
        .child(segmented_tabs(
            Sort::ALL
                .into_iter()
                .map(|sort| (sort, sort.label()))
                .collect(),
            move || store.library_index().sort,
            move |sort| store.set_sort(sort),
        ))
}

/// 전체, 즐겨찾기, then every folder and tag in use.
fn filter_chips(store: Store) -> impl IntoElement {
    scroll()
        .horizontal()
        .flex_row()
        .gap_2()
        .child(choice_chip(
            "전체",
            move || store.filter() == Filter::All,
            move || store.set_filter(Filter::All),
        ))
        .child(choice_chip(
            "즐겨찾기",
            move || store.filter() == Filter::Favorites,
            move || store.set_filter(Filter::Favorites),
        ))
        .child(each(
            move || {
                store
                    .folders_and_tags()
                    .0
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect::<Vec<_>>()
            },
            |name: &String| format!("folder-{name}"),
            move |name: ReadSignal<String>, _| {
                let selected = move || {
                    matches!(&store.filter(), Filter::Folder(current) if *current == name.get())
                };
                let toggle = move || {
                    let next = if selected() {
                        Filter::All
                    } else {
                        Filter::Folder(name.get_untracked())
                    };
                    store.set_filter(next)
                };
                choice_chip(
                    move || format!("폴더 · {}", name.get()),
                    selected,
                    toggle,
                )
            },
        ))
        .child(each(
            move || {
                store
                    .folders_and_tags()
                    .1
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect::<Vec<_>>()
            },
            |name: &String| format!("tag-{name}"),
            move |name: ReadSignal<String>, _| {
                let selected = move || {
                    matches!(&store.filter(), Filter::Tag(current) if *current == name.get())
                };
                let toggle = move || {
                    let next = if selected() {
                        Filter::All
                    } else {
                        Filter::Tag(name.get_untracked())
                    };
                    store.set_filter(next)
                };
                choice_chip(move || format!("#{}", name.get()), selected, toggle)
            },
        ))
}

fn section_count(store: Store) -> impl IntoElement {
    text(move || format!("캐릭터 {}", store.visible_packs().len()))
        .role(AccessibilityRole::Header)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .letter_spacing(px(1.2))
        .text_color(move || theme().muted_foreground)
}
