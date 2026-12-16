//! Shared modal page shell: top bar with serif title and close button,
//! centered 640pt column, safe area and keyboard handling.

use nsh_base::{dialog, theme};
use nsh_core::prelude::*;

use crate::ui::{ghost_button, surface_subtle};

/// Full-height modal sheet with a consistent header bar and scrollable centered body.
pub fn modal_page(
    title: impl IntoReactive<SharedString>,
    close_label: &'static str,
    on_close: impl Fn() + Copy + 'static,
    body: impl IntoElement,
) -> impl IntoElement {
    dialog()
        .on_cancel(on_close)
        .flex_1()
        .bg(move || theme().background)
        .child(
            view()
                .flex_1()
                .bg(move || theme().background)
                .pt_safe_area()
                .pb_keyboard()
                .child(
                    view()
                        .border_b_1()
                        .border_b_color(move || theme().border)
                        .bg(surface_subtle)
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .max_w(px(652.0))
                                .w_full()
                                .self_center()
                                .px_4()
                                .py_1p5()
                                .min_h(px(48.0))
                                .child(
                                    text(title)
                                        .role(AccessibilityRole::Header)
                                        .flex_1()
                                        .min_w_0()
                                        .text_lg()
                                        .font_family("serif")
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().foreground),
                                )
                                .child(
                                    view()
                                        .flex_shrink_0()
                                        .child(ghost_button(close_label, on_close)),
                                ),
                        ),
                )
                .child(
                    scroll()
                        .flex_1()
                        .min_h(px(0.0))
                        .bg(move || theme().background)
                        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                        .keyboard_taps(KeyboardTaps::Handled)
                        .child(
                            view()
                                .flex_shrink_0()
                                .p_4()
                                .pb_safe_area_plus(px(28.0))
                                .gap_4()
                                .max_w(px(652.0))
                                .w_full()
                                .self_center()
                                .child(body),
                        ),
                ),
        )
}
