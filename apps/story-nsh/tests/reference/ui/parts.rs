//! Shared parts: surfaces, headers, badges, banners, callouts, empty states, dividers, and busy states.

use nsh_base::{button, theme};
use nsh_core::{element::desktop, platform::Os, prelude::*};
use story_model::{DomainErrorView, RiskLevel};

use crate::nav;
use crate::ui::ghost_button;
use crate::ui::motion::{BUTTON_PRESS_SCALE, FAST, breathe_lamp};

/// Whether the current platform uses touch-sized targets (iOS / Android).
pub fn is_touch_platform() -> bool {
    matches!(os(), Os::Ios | Os::Android)
}

/// Subtle recessed/chrome surface sitting cleanly between `background` and `card`.
pub fn surface_subtle() -> AdaptiveColor {
    theme().color("surface-subtle").unwrap_or(theme().muted)
}

/// Quiet internal divider border for secondary hairlines.
pub fn border_subtle() -> AdaptiveColor {
    theme().color("border-subtle").unwrap_or(theme().border)
}

/// The semantic tone a badge, callout, or status color carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Neutral metadata.
    Neutral,
    /// Positive / safe.
    Success,
    /// Cautionary.
    Warning,
    /// Destructive / error.
    Danger,
}

fn tone_color(tone: Tone) -> AdaptiveColor {
    match tone {
        Tone::Neutral => theme().muted_foreground,
        Tone::Success => theme().color("success").unwrap_or(theme().muted_foreground),
        Tone::Warning => theme().color("warning").unwrap_or(theme().muted_foreground),
        Tone::Danger => theme().destructive,
    }
}

/// Which tone a choice's risk carries.
pub fn risk_tone(risk: RiskLevel) -> Tone {
    match risk {
        RiskLevel::Safe => Tone::Success,
        RiskLevel::Low => Tone::Neutral,
        RiskLevel::Medium => Tone::Warning,
        RiskLevel::High | RiskLevel::Severe => Tone::Danger,
    }
}

/// The Korean label for a choice's risk.
pub fn risk_label(risk: RiskLevel) -> &'static str {
    match risk {
        RiskLevel::Safe => "안전",
        RiskLevel::Low => "위험 낮음",
        RiskLevel::Medium => "위험 보통",
        RiskLevel::High => "위험 높음",
        RiskLevel::Severe => "매우 위험",
    }
}

/// A compact tonal status pill (dot + text, never color alone).
pub fn status_badge(label: impl IntoReactive<SharedString>, tone: Tone) -> impl IntoElement {
    view()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap_1p5()
        .px_2()
        .py_0p5()
        .rounded_full()
        .border_1()
        .border_color(move || match tone {
            Tone::Neutral => theme().border,
            _ => tone_color(tone).opacity(0.28),
        })
        .bg(move || match tone {
            Tone::Neutral => surface_subtle(),
            _ => tone_color(tone).opacity(0.10),
        })
        .child(
            view()
                .size(px(6.0))
                .rounded_full()
                .bg(move || tone_color(tone)),
        )
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || match tone {
                    Tone::Neutral => theme().muted_foreground,
                    _ => tone_color(tone),
                }),
        )
}

/// A risk shown as a colored dot plus its Korean label inside a subtle pill (never color alone).
pub fn risk_badge(risk: RiskLevel) -> impl IntoElement {
    status_badge(risk_label(risk), risk_tone(risk))
}

/// A grouped surface (a card): hairline edge, soft corner.
pub fn card() -> View {
    view()
        .rounded_xl()
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .p_4()
}

/// A quieter recessed surface for secondary utility bars, disclosures, and in-world folios.
pub fn subtle_card() -> View {
    view()
        .rounded_xl()
        .border_1()
        .border_color(border_subtle)
        .bg(surface_subtle)
        .p_3p5()
}

/// A quiet inline callout with a left semantic accent rule (notices, permissions, warnings).
pub fn callout(tone: Tone, message: impl IntoReactive<SharedString>) -> impl IntoElement {
    view()
        .flex_row()
        .items_stretch()
        .gap_2p5()
        .rounded_lg()
        .border_1()
        .border_color(move || match tone {
            Tone::Neutral => border_subtle(),
            _ => tone_color(tone).opacity(0.28),
        })
        .bg(move || match tone {
            Tone::Neutral => surface_subtle(),
            _ => tone_color(tone).opacity(0.08),
        })
        .px_3()
        .py_2()
        .child(view().w(px(2.5)).rounded_full().bg(move || match tone {
            Tone::Neutral => theme().muted_foreground.opacity(0.5),
            _ => tone_color(tone),
        }))
        .child(
            text(message)
                .flex_1()
                .min_w_0()
                .text_xs()
                .line_height(px(18.0))
                .text_color(move || match tone {
                    Tone::Neutral => theme().muted_foreground,
                    _ => theme().foreground,
                }),
        )
}

/// A collapsible disclosure header row with title, concise description, and toggle button.
pub fn disclosure_row(
    title: impl IntoReactive<SharedString>,
    summary: impl IntoReactive<SharedString>,
    action_label: impl IntoReactive<SharedString>,
    on_toggle: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            view()
                .flex_1()
                .min_w(px(160.0))
                .gap_0p5()
                .child(
                    text(title)
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(summary)
                        .text_xs()
                        .line_height(px(17.0))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            view()
                .flex_shrink_0()
                .child(ghost_button(action_label, on_toggle)),
        )
}

/// A subtle horizontal hairline separator.
pub fn separator() -> View {
    view().w_full().h(px(1.0)).bg(border_subtle)
}

/// A chapter label: small Korean section header (`role="header"`) with a rule to its side.
pub fn section_title(label: impl IntoReactive<SharedString>) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap_3()
        .child(
            text(label)
                .role(AccessibilityRole::Header)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .letter_spacing(px(0.6))
                .text_color(move || theme().muted_foreground),
        )
        .child(view().flex_1().h(px(1.0)).bg(move || theme().border))
}

/// A quiet empty state with a hint about the next action.
pub fn empty_state(
    title: impl IntoReactive<SharedString>,
    hint: impl IntoReactive<SharedString>,
) -> impl IntoElement {
    view()
        .gap_2p5()
        .items_center()
        .py_16()
        .px_4()
        .child(
            text("☂")
                .font_family("serif")
                .text_4xl()
                .text_color(move || theme().primary.opacity(0.55)),
        )
        .child(
            text(title)
                .text_lg()
                .font_family("serif")
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
        .child(
            text(hint)
                .text_sm()
                .text_color(move || theme().muted_foreground),
        )
}

/// The recoverable-error banner: a margin note, not a siren.
pub fn notice_banner(
    notice: Signal<Option<DomainErrorView>>,
    on_dismiss: impl Fn() + 'static,
) -> impl IntoElement {
    let title = move || notice.get().map(|n| n.title_ko);
    let message = move || notice.get().map(|n| n.message_ko);
    let is_info = move || {
        notice
            .get()
            .is_some_and(|n| n.code == "card_imported" || n.code == "info")
    };
    let bar_color = move || {
        if is_info() {
            theme().primary
        } else {
            theme().destructive
        }
    };
    view()
        .role(AccessibilityRole::Alert)
        .flex_row()
        .items_stretch()
        .gap_3()
        .rounded_xl()
        .border_1()
        .border_color(move || bar_color().opacity(0.32))
        .bg(move || bar_color().opacity(0.08))
        .px_3p5()
        .py_3()
        .child(view().w(px(3.0)).rounded_full().bg(bar_color))
        .child(
            view()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    text(move || title().unwrap_or_default())
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bar_color),
                )
                .child(
                    text(move || message().unwrap_or_default())
                        .text_sm()
                        .line_height(px(20.0))
                        .text_color(move || theme().foreground),
                ),
        )
        .child(
            view()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(ghost_button("닫기", on_dismiss)),
        )
}

/// The busy indicator: a breathing brass lamp and the engine's loading label.
pub fn spinner_row(label: impl IntoReactive<SharedString>) -> impl IntoElement {
    let breathe = breathe_lamp();
    view()
        .flex_row()
        .items_center()
        .gap_2p5()
        .py_0p5()
        .child(
            view()
                .size(px(8.0))
                .rounded_full()
                .shadow_sm()
                .bg(move || theme().primary)
                .bind_motion(&breathe),
        )
        .child(
            text(label)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
}

/// Whether this platform uses the app-drawn desktop/web/TUI header bar rather
/// than a system navigation bar (iOS / Android).
pub fn uses_custom_header() -> bool {
    !matches!(os(), Os::Ios | Os::Android)
}

/// The page header shown on desktops, web, and TUI; iOS and Android draw the
/// system header from `nav_page().title(...)` and `header_right(...)`.
///
/// On desktops with `TitleBarStyle::Hidden`, this bar acts as the themed window
/// title bar, reserving space for native window controls via `desktop::title_bar()`.
pub fn page_header(title: impl IntoReactive<SharedString>) -> impl IntoElement {
    page_header_with_action(title, None::<View>)
}

/// Same as [`page_header`], with a trailing action rendered inside the bar on
/// platforms without a system navigation bar.
pub fn page_header_with_action(
    title: impl IntoReactive<SharedString>,
    trailing: Option<impl IntoElement>,
) -> impl IntoElement {
    let store = crate::store::Store::from_context();
    let show_trailing = uses_custom_header();
    let back_h = if is_touch_platform() {
        px(40.0)
    } else {
        px(32.0)
    };
    view()
        .window_drag(true)
        .min_h(move || {
            let h = desktop::title_bar().top.0;
            px(h.max(48.0))
        })
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .ps(move || px(desktop::title_bar().left.0 + 14.0))
        .pe(move || px(desktop::title_bar().right.0 + 14.0))
        .border_b_1()
        .border_b_color(move || theme().border)
        .bg(surface_subtle)
        .child(
            view()
                .flex_row()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(when(nav::can_go_back, move || {
                    view().window_drag(false).flex_shrink_0().child(
                        button()
                            .on_press(move || {
                                store.dismiss_page(nav::open_routes().len().saturating_sub(1))
                            })
                            .min_h(back_h)
                            .px_2p5()
                            .items_center()
                            .justify_center()
                            .rounded(move || theme().radius)
                            .hover(|s| s.bg(move || theme().accent.opacity(0.8)))
                            .active(|s| {
                                let s = s.opacity(0.75);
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
                            .child(
                                text("← 뒤로")
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || theme().primary),
                            ),
                    )
                }))
                .child(
                    text(title)
                        .flex_1()
                        .min_w_0()
                        .text_lg()
                        .font_family("serif")
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().foreground),
                ),
        )
        .child(show_trailing.then_some(trailing).flatten().map(|action| {
            view()
                .window_drag(false)
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap_2()
                .child(action)
        }))
}
