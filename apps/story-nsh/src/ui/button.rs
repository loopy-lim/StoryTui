//! Buttons: one press feedback, focus ring and disabled look everywhere.

use nsh_base::{button, theme};
use nsh_core::prelude::*;

/// The app's primary button: the brass commit, the surface's one emphasis.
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
        .active(|s| s.brightness(0.92).scale(0.97))
        .transition_transform()
        .duration(150.0)
        .focus_visible(|s| {
            s.outline(px(2.0))
                .outline_offset(px(2.0))
                .outline_color(move || theme().ring)
        })
        .disabled_style(|s| s.opacity(0.45).shadow_none())
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().primary_foreground),
        )
}

/// The app's ghost button: quiet toolbar and inline actions.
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
        .active(|s| s.bg(move || theme().accent).opacity(0.75))
        .focus_visible(|s| {
            s.outline(px(2.0))
                .outline_offset(px(2.0))
                .outline_color(move || theme().ring)
        })
        .disabled_style(|s| s.opacity(0.45))
        .child(text(label).text_sm().text_color(move || theme().foreground))
}
