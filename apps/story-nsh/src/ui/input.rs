//! Text inputs, textareas, composer pill, and labeled field containers.

use nsh_base::{input, theme};
use nsh_core::prelude::*;

/// A single-line text input styled with the app's border, radius, caret, and focus ring.
pub fn text_input(
    placeholder: impl IntoReactive<String>,
    value: impl IntoReactive<String>,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    input()
        .value(value)
        .on_change(on_change)
        .placeholder(placeholder)
        .placeholder_color(move || color(theme().muted_foreground))
        .caret_color(move || color(theme().primary))
        .min_h(px(44.0))
        .px_4()
        .text_base()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().input)
        .bg(move || theme().background)
        .focus(|s| {
            s.border_color(move || theme().ring)
                .outline(px(2.0))
                .outline_offset(px(1.0))
                .outline_color(move || theme().ring.opacity(0.35))
        })
        .text_color(move || theme().foreground)
}

/// A multi-line prose editor input with consistent frame, inset, and focus state.
pub fn textarea(
    placeholder: impl IntoReactive<String>,
    value: impl IntoReactive<String>,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    input()
        .multiline(true)
        .value(value)
        .on_change(on_change)
        .placeholder(placeholder)
        .placeholder_color(move || color(theme().muted_foreground))
        .caret_color(move || color(theme().primary))
        .min_h(px(120.0))
        .p_3()
        .text_base()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().input)
        .bg(move || theme().card)
        .focus(|s| {
            s.border_color(move || theme().ring)
                .outline(px(2.0))
                .outline_offset(px(1.0))
                .outline_color(move || theme().ring.opacity(0.35))
        })
        .text_color(move || theme().foreground)
}

/// The story composer pill input.
pub fn composer_input(
    placeholder: impl IntoReactive<String>,
    value: impl IntoReactive<String>,
    on_change: impl Fn(&str) + 'static,
    on_submit: impl Fn(&str) + 'static,
) -> Input {
    input()
        .value(value)
        .on_change(on_change)
        .on_submit(on_submit)
        .placeholder(placeholder)
        .placeholder_color(move || color(theme().muted_foreground))
        .caret_color(move || color(theme().primary))
        .flex_1()
        .min_h(px(44.0))
        .px_5()
        .text_base()
        .rounded_full()
        .border_1()
        .border_color(move || theme().input)
        .bg(move || theme().card)
        .focus(|s| s.border_color(move || theme().ring))
        .text_color(move || theme().foreground)
}

/// A labeled form field with optional helper text underneath.
pub fn field(
    label: impl IntoReactive<SharedString>,
    hint: Option<&'static str>,
    control: impl IntoElement,
) -> impl IntoElement {
    view()
        .gap_1p5()
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
        .child(control)
        .child(hint.map(|h| {
            text(h)
                .text_xs()
                .text_color(move || theme().muted_foreground)
        }))
}
