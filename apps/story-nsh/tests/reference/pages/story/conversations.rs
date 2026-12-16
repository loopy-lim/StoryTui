use super::*;

pub(super) fn rail(store: Store) -> impl IntoElement {
    let current = store.identity().0;
    let active = store.layout_keys().1;
    let mut list = view().gap_2().p_3().child(
        text("대화")
            .text_size(px(21.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || theme().foreground)
            .p_2(),
    );
    let mut packs = store.packs();
    packs.sort_by_key(|p| p.story_id != current);
    for meta in packs {
        let selected = meta.story_id == current;
        let art = meta.cover.clone().map(|path| {
            image(ImageSrc::from(path.to_string_lossy().into_owned()))
                .size(px(38.0))
                .rounded_full()
                .object_fit(ResizeMode::Cover)
        });
        let title = meta.title.clone();
        let next = meta.clone();
        list = list.child(
            button()
                .flex_row()
                .gap_2()
                .items_center()
                .rounded_lg()
                .p_2()
                .style_when(move || selected, |s| s.bg(move || theme().background))
                .hover(|s| s.bg(move || theme().primary.opacity(0.12)))
                .disabled(move || {
                    selected
                        || store.writing_blocked()
                        || !store.draft.get().is_empty()
                        || store.asset_busy()
                })
                .on_press(move || {
                    store.leave_session();
                    store.open_pack(next.clone())
                })
                .child(art)
                .child(
                    text(title)
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(move || theme().foreground),
                ),
        );
        if selected {
            for room in store.rooms(&meta.story_id) {
                let here = format!("room:{}", room.slot_id) == active;
                let next = meta.clone();
                list = list.child(
                    button()
                        .pl_4()
                        .py_2()
                        .items_start()
                        .disabled(move || {
                            here || store.writing_blocked()
                                || !store.draft.get().is_empty()
                                || store.asset_busy()
                        })
                        .on_press(move || {
                            store.leave_session();
                            store.open_room(next.clone(), room.slot_id.clone())
                        })
                        .child(text(room.name).text_sm().text_color(move || {
                            if here {
                                theme().primary
                            } else {
                                theme().muted_foreground
                            }
                        })),
                );
            }
        }
    }
    scroll()
        .w(px(194.0))
        .flex_shrink_0()
        .bg(surface_subtle)
        .child(list)
}
