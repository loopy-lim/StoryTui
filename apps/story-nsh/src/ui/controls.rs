//! Form & selection controls: styled Switch, Select, and Segmented Tabs.

use nsh_base::{SelectItem, select, switch, tab, tabs, theme};
use nsh_core::{color::black, element::StyleRefinement, prelude::*};

use crate::ui::motion::{BASE, FAST, INSTANT, popup_edge_style};

/// Shared popup surface styling used by Select and Menu so overlays never drift.
pub fn popup_surface(s: StyleRefinement) -> StyleRefinement {
    s.min_w(px(210.0))
        .p_1()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().popover)
        .shadow_lg()
        .transition_all()
        .duration(BASE)
}

/// Styled toggle switch with visible track and sliding thumb.
pub fn toggle_switch(
    checked: impl Fn() -> bool + 'static,
    on_change: impl Fn(&bool) + 'static,
) -> impl IntoElement {
    switch()
        .checked(checked)
        .on_change(on_change)
        .min_h(px(44.0))
        .items_center()
        .justify_center()
        .focus_visible(|s| {
            s.outline(px(2.0))
                .outline_offset(px(2.0))
                .outline_color(move || theme().ring)
                .rounded_full()
        })
        .track_style(|s| {
            s.w(px(46.0))
                .h(px(26.0))
                .p(px(3.0))
                .rounded_full()
                .border_1()
                .border_color(move || theme().input)
                .bg(move || theme().muted)
                .transition_colors()
                .duration(INSTANT)
                .checked(|s| {
                    s.bg(move || theme().primary)
                        .border_color(move || theme().primary)
                })
        })
        .thumb_style(|s| {
            s.size(px(18.0))
                .rounded_full()
                .bg(move || theme().card)
                .shadow_sm()
                .transition_transform()
                .duration(FAST)
                .checked(|s| s.translate_x(px(20.0)))
        })
}

/// Styled dropdown select sharing the app's field border, focus ring, and popup surface.
pub fn select_control(
    accessibility_label: &'static str,
    items: Vec<(&'static str, &'static str)>,
    current_value: impl Fn() -> String + Copy + 'static,
    on_select: impl Fn(&str) + 'static,
) -> impl IntoElement {
    let select_items = items
        .iter()
        .map(|(value, title)| SelectItem::new(*value, *title))
        .collect::<Vec<_>>();
    let trigger_items = items.clone();
    select()
        .accessibility_label(accessibility_label)
        .items(select_items)
        .value(move || Some(SharedString::from(current_value())))
        .on_change(move |next: &Option<SharedString>| {
            if let Some(next) = next {
                on_select(next.as_ref());
            }
        })
        .offset(px(4.0))
        .when(idiom() != nsh_core::platform::Idiom::Terminal, |s| {
            s.trigger(
                view()
                    .w_full()
                    .min_h(px(44.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(move || theme().input)
                    .bg(move || theme().background)
                    .hover(|s| {
                        s.border_color(move || theme().ring)
                            .bg(move || theme().accent.opacity(0.4))
                    })
                    .focus_visible(|s| {
                        s.outline(px(2.0))
                            .outline_offset(px(2.0))
                            .outline_color(move || theme().ring)
                    })
                    .child(
                        text(move || {
                            let current = current_value();
                            trigger_items
                                .iter()
                                .find(|(item_value, _)| *item_value == current)
                                .map(|(_, title)| *title)
                                .unwrap_or(current.as_str())
                                .to_string()
                        })
                        .text_base()
                        .text_color(move || theme().foreground),
                    )
                    .child(
                        text("▾")
                            .text_sm()
                            .text_color(move || theme().muted_foreground),
                    ),
            )
        })
        .popup_style(popup_surface)
        .popup_starting_style(popup_edge_style)
        .popup_ending_style(popup_edge_style)
        .backdrop_style(|s| s.bg(black().opacity(0.45)))
        .item_class("rounded-md px-3 py-2 text-sm data-focus:bg-accent selected:font-medium")
        .item_style(|s| s.text_color(move || theme().foreground))
}

/// A segmented tab bar with a native sliding selection indicator.
pub fn segmented_tabs<T: Copy + PartialEq + 'static>(
    options: Vec<(T, &'static str)>,
    current: impl Fn() -> T + Copy + 'static,
    on_select: impl Fn(T) + Copy + 'static,
) -> impl IntoElement {
    let mut bar = tabs()
        .flex_row()
        .w_full()
        .gap_1()
        .p_1()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().muted)
        .indicator_style(|s| {
            s.top_1()
                .bottom_1()
                .rounded_md()
                .bg(move || theme().card)
                .shadow_sm()
        });

    for (value, label) in options {
        let is_selected = move || current() == value;
        bar = bar.child(
            tab()
                .selected(is_selected)
                .on_press(move |_: &()| on_select(value))
                .flex_1()
                .min_h(px(36.0))
                .px_3()
                .py_1p5()
                .items_center()
                .justify_center()
                .rounded_md()
                .focus_visible(|s| {
                    s.outline(px(2.0))
                        .outline_offset(px(2.0))
                        .outline_color(move || theme().ring)
                })
                .child(
                    text(label)
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            if is_selected() {
                                theme().foreground
                            } else {
                                theme().muted_foreground
                            }
                        }),
                ),
        );
    }
    bar
}
