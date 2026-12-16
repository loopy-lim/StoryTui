//! Menus: shared popup surface, section labels, items, and dividers.

use nsh_base::{MenuItemElement, button, menu, menu_item, menu_separator, theme};
use nsh_core::{color::black, prelude::*};

use crate::ui::controls::popup_surface;
use crate::ui::motion::{BUTTON_PRESS_SCALE, FAST, popup_edge_style};

/// An overflow `⋯` menu trigger + styled popup/sheet container.
pub fn overflow_menu(label: &'static str) -> nsh_base::MenuElement {
    menu()
        .offset(px(4.0))
        .popup_style(popup_surface)
        .popup_starting_style(popup_edge_style)
        .popup_ending_style(popup_edge_style)
        .backdrop_style(|s| s.bg(black().opacity(0.45)))
        .trigger(
            button()
                .accessibility_label(label)
                .size(px(44.0))
                .items_center()
                .justify_center()
                .rounded(move || theme().radius)
                .hover(|s| s.bg(move || theme().accent))
                .active(|s| {
                    let s = s.bg(move || theme().accent).opacity(0.75);
                    if reduce_motion() {
                        s
                    } else {
                        s.scale(BUTTON_PRESS_SCALE)
                    }
                })
                .transition_transform()
                .duration(FAST)
                .focus_visible(|s| {
                    s.outline(px(2.0))
                        .outline_offset(px(2.0))
                        .outline_color(move || theme().ring)
                })
                .child(text("⋯").text_lg().text_color(move || theme().foreground)),
        )
}

/// One standard menu command row.
pub fn menu_row(label: &'static str, on_select: impl Fn() + 'static) -> MenuItemElement {
    menu_item()
        .on_select(on_select)
        .min_h(px(36.0))
        .px_3()
        .py_2()
        .justify_center()
        .rounded_md()
        .hover(|s| s.bg(move || theme().accent))
        .active(|s| s.bg(move || theme().accent))
        .disabled_style(|s| s.opacity(0.45))
        .child(text(label).text_sm().text_color(move || theme().foreground))
}

/// A destructive menu command row (restart / leave / delete).
pub fn menu_danger_row(label: &'static str, on_select: impl Fn() + 'static) -> MenuItemElement {
    menu_item()
        .on_select(on_select)
        .min_h(px(36.0))
        .px_3()
        .py_2()
        .justify_center()
        .rounded_md()
        .hover(|s| s.bg(move || theme().destructive.opacity(0.10)))
        .active(|s| s.bg(move || theme().destructive.opacity(0.18)))
        .disabled_style(|s| s.opacity(0.45))
        .child(
            text(label)
                .text_sm()
                .text_color(move || theme().destructive),
        )
}

/// Quiet non-interactive group label inside a menu.
pub fn menu_section_label(label: &'static str) -> impl IntoElement {
    view().px_3().pt_1p5().pb_0p5().child(
        text(label)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || theme().muted_foreground),
    )
}

/// Hairline menu separator.
pub fn menu_divider() -> impl IntoElement {
    menu_separator()
        .h(px(1.0))
        .my_1()
        .bg(move || theme().border)
}
