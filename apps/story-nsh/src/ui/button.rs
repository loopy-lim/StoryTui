//! Buttons: one press feedback, focus ring and disabled look everywhere.

use nsh_base::{button, theme};
use nsh_core::{element::StyleRefinement, prelude::*};

use crate::ui::motion::{BUTTON_PRESS_SCALE, FAST};

fn focus_ring(s: StyleRefinement) -> StyleRefinement {
    s.outline(px(2.0))
        .outline_offset(px(2.0))
        .outline_color(move || theme().ring)
}

/// Primary button: the brass commit, reserved for the one default commitment in a surface.
pub fn primary_button(
    label: impl IntoReactive<SharedString>,
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .disabled(disabled)
        .min_h(px(44.0))
        .px_5()
        .py_2()
        .items_center()
        .justify_center()
        .rounded(move || theme().radius)
        .bg(move || theme().primary)
        .shadow_sm()
        .hover(|s| s.brightness(1.06))
        .active(|s| {
            let s = s.brightness(0.92);
            if reduce_motion() {
                s
            } else {
                s.scale(BUTTON_PRESS_SCALE)
            }
        })
        .transition_transform()
        .duration(FAST)
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.45).shadow_none())
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().primary_foreground),
        )
}

/// Secondary button: clear outlined action with lower emphasis than primary.
pub fn secondary_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .min_h(px(44.0))
        .px_4()
        .py_2()
        .items_center()
        .justify_center()
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .hover(|s| {
            s.border_color(move || theme().ring)
                .bg(move || theme().accent.opacity(0.6))
        })
        .active(|s| {
            let s = s.bg(move || theme().accent);
            if reduce_motion() {
                s
            } else {
                s.scale(BUTTON_PRESS_SCALE)
            }
        })
        .transition_transform()
        .duration(FAST)
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.45))
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
}

/// Ghost button: quiet toolbar, header, and inline actions.
pub fn ghost_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .min_h(px(44.0))
        .px_3()
        .py_2()
        .items_center()
        .justify_center()
        .rounded(move || theme().radius)
        .hover(|s| s.bg(move || theme().accent))
        .active(|s| {
            let s = s.bg(move || theme().accent).opacity(0.78);
            if reduce_motion() {
                s
            } else {
                s.scale(BUTTON_PRESS_SCALE)
            }
        })
        .transition_transform()
        .duration(FAST)
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.45))
        .child(text(label).text_sm().text_color(move || theme().foreground))
}

/// Quiet destructive button for delete/discard actions.
pub fn danger_ghost_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .min_h(px(44.0))
        .px_3()
        .py_2()
        .items_center()
        .justify_center()
        .rounded(move || theme().radius)
        .hover(|s| s.bg(move || theme().destructive.opacity(0.10)))
        .active(|s| {
            let s = s.bg(move || theme().destructive.opacity(0.18));
            if reduce_motion() {
                s
            } else {
                s.scale(BUTTON_PRESS_SCALE)
            }
        })
        .transition_transform()
        .duration(FAST)
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.45))
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().destructive),
        )
}

/// Compact selectable chip/pill button (e.g. discovered model IDs).
pub fn choice_chip(
    label: impl IntoReactive<SharedString>,
    selected: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let selected = computed(selected);
    button()
        .on_press(on_press)
        .selected(selected)
        .min_h(px(36.0))
        .px_3()
        .py_1p5()
        .items_center()
        .justify_center()
        .rounded_lg()
        .border_1()
        .border_color(move || {
            if selected.get() {
                theme().primary
            } else {
                theme().border
            }
        })
        .bg(move || {
            if selected.get() {
                theme().primary.opacity(0.12)
            } else {
                theme().background
            }
        })
        .hover(|s| {
            s.border_color(move || theme().ring)
                .bg(move || theme().accent.opacity(0.6))
        })
        .active(|s| s.opacity(0.8))
        .focus_visible(focus_ring)
        .child(text(label).text_sm().text_color(move || {
            if selected.get() {
                theme().primary
            } else {
                theme().foreground
            }
        }))
}
