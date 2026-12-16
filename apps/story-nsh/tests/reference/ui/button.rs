//! Buttons: one press feedback, focus ring and disabled look everywhere.

use nsh_base::{button, theme};
use nsh_core::{element::StyleRefinement, prelude::*};

use crate::ui::motion::{BUTTON_PRESS_SCALE, FAST};
use crate::ui::parts::{is_touch_platform, surface_subtle};

fn focus_ring(s: StyleRefinement) -> StyleRefinement {
    s.outline(px(2.0))
        .outline_offset(px(2.0))
        .outline_color(move || theme().ring)
}

fn control_height() -> Points {
    if is_touch_platform() {
        px(44.0)
    } else {
        px(36.0)
    }
}

fn quiet_height() -> Points {
    if is_touch_platform() {
        px(40.0)
    } else {
        px(32.0)
    }
}

fn chip_height() -> Points {
    if is_touch_platform() {
        px(38.0)
    } else {
        px(30.0)
    }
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
        .min_h(control_height())
        .px_4()
        .py_1p5()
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
        .disabled_style(|s| s.opacity(0.42).shadow_none())
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().primary_foreground),
        )
}

/// Tinted accent button: clear affirmative local action without competing with the page's primary commit.
pub fn accent_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .min_h(control_height())
        .px_3p5()
        .py_1p5()
        .items_center()
        .justify_center()
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || theme().primary.opacity(0.42))
        .bg(move || theme().primary.opacity(0.13))
        .hover(|s| {
            s.border_color(move || theme().primary.opacity(0.7))
                .bg(move || theme().primary.opacity(0.20))
        })
        .active(|s| {
            let s = s.bg(move || theme().primary.opacity(0.28));
            if reduce_motion() {
                s
            } else {
                s.scale(BUTTON_PRESS_SCALE)
            }
        })
        .transition_transform()
        .duration(FAST)
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.42))
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().primary),
        )
}

/// Secondary button: clear outlined action with lower emphasis than primary.
pub fn secondary_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .min_h(control_height())
        .px_3p5()
        .py_1p5()
        .items_center()
        .justify_center()
        .rounded(move || theme().radius)
        .border_1()
        .border_color(move || theme().input)
        .bg(move || theme().card)
        .hover(|s| {
            s.border_color(move || theme().ring)
                .bg(move || theme().accent.opacity(0.65))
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
        .disabled_style(|s| s.opacity(0.42))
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
        .min_h(quiet_height())
        .px_3()
        .py_1()
        .items_center()
        .justify_center()
        .rounded(move || theme().radius)
        .hover(|s| s.bg(move || theme().accent.opacity(0.75)))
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
        .disabled_style(|s| s.opacity(0.42))
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
}

/// Compact ghost button: subtle secondary action inside dense rows and section headers.
pub fn compact_ghost_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .min_h(chip_height())
        .px_2p5()
        .py_1()
        .items_center()
        .justify_center()
        .rounded(move || theme().radius)
        .hover(|s| s.bg(move || theme().accent.opacity(0.75)))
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
        .disabled_style(|s| s.opacity(0.42))
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().muted_foreground),
        )
}

/// Quiet destructive button for delete/discard actions.
pub fn danger_ghost_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .min_h(quiet_height())
        .px_3()
        .py_1()
        .items_center()
        .justify_center()
        .rounded(move || theme().radius)
        .hover(|s| s.bg(move || theme().destructive.opacity(0.11)))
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
        .disabled_style(|s| s.opacity(0.42))
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().destructive),
        )
}

/// Compact selectable chip/pill button (e.g. filters, scope pickers, discovered model IDs).
pub fn choice_chip(
    label: impl IntoReactive<SharedString>,
    selected: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let selected = computed(selected);
    button()
        .on_press(on_press)
        .selected(selected)
        .min_h(chip_height())
        .px_3()
        .py_1()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(move || {
            if selected.get() {
                theme().primary.opacity(0.75)
            } else {
                theme().border
            }
        })
        .bg(move || {
            if selected.get() {
                theme().primary.opacity(0.15)
            } else {
                surface_subtle()
            }
        })
        .hover(|s| {
            s.border_color(move || theme().ring)
                .bg(move || theme().accent.opacity(0.65))
        })
        .active(|s| s.opacity(0.82))
        .focus_visible(focus_ring)
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if selected.get() {
                        theme().primary
                    } else {
                        theme().foreground
                    }
                }),
        )
}
