//! Shared parts: surfaces, badges, banners, headers, empty and busy states.

use nsh_base::{button, theme};
use nsh_core::prelude::*;
use story_model::{DomainErrorView, RiskLevel};

use crate::nav;
use crate::ui::ghost_button;

/// The tone a badge or status color carries.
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

/// A risk shown as a colored dot plus its label (never color alone).
pub fn risk_badge(risk: RiskLevel) -> impl IntoElement {
    let tone = risk_tone(risk);
    let label = risk_label(risk);
    view()
        .flex_row()
        .items_center()
        .gap_1p5()
        .child(view().size(px(6.0)).rounded_full().bg(move || match tone {
            Tone::Neutral => theme().muted_foreground,
            other => match other {
                Tone::Success => theme().color("success").unwrap_or(theme().muted_foreground),
                Tone::Warning => theme().color("warning").unwrap_or(theme().muted_foreground),
                Tone::Danger => theme().destructive,
                Tone::Neutral => theme().muted_foreground,
            },
        }))
        .child(
            text(label)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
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

/// A chapter label: small caps-style Korean label with a rule to its side.
pub fn section_title(label: impl IntoReactive<SharedString>) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap_3()
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .letter_spacing(px(1.5))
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
        .gap_3()
        .items_center()
        .py_16()
        .child(
            text("☂")
                .font_family("serif")
                .text_4xl()
                .text_color(move || theme().muted_foreground.opacity(0.6)),
        )
        .child(
            text(title)
                .text_lg()
                .font_family("serif")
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
    view()
        .flex_row()
        .items_stretch()
        .gap_3()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().destructive.opacity(0.35))
        .bg(move || theme().destructive.opacity(0.07))
        .px_4()
        .py_3()
        .child(
            view()
                .w(px(3.0))
                .rounded_full()
                .bg(move || theme().destructive),
        )
        .child(
            view()
                .flex_1()
                .gap_1()
                .child(
                    text(move || title().unwrap_or_default())
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().destructive),
                )
                .child(
                    text(move || message().unwrap_or_default())
                        .text_sm()
                        .text_color(move || theme().foreground),
                )
                .child(ghost_button("닫기", on_dismiss)),
        )
}

/// The busy row: a breathing lamp and the engine's loading label.
pub fn spinner_row(label: impl IntoReactive<SharedString>) -> impl IntoElement {
    let breathe = motion();
    breathe.play(MotionPreset::Breathe);
    view()
        .flex_row()
        .items_center()
        .gap_3()
        .px_4()
        .py_2()
        .child(
            view()
                .size(px(10.0))
                .rounded_full()
                .shadow_sm()
                .bg(move || theme().primary)
                .bind_motion(&breathe),
        )
        .child(
            text(label)
                .text_sm()
                .text_color(move || theme().muted_foreground),
        )
}

/// The page header the desktops and the web show; iOS and Android draw the
/// system's from the page's `title`.
pub fn page_header(title: impl IntoReactive<SharedString>) -> impl IntoElement {
    view()
        .h(px(52.0))
        .flex_row()
        .items_center()
        .gap_3()
        .px_4()
        .border_b_1()
        .border_b_color(move || theme().border)
        .bg(move || theme().background)
        .child(when(nav::can_go_back, || {
            button()
                .on_press(nav::pop)
                .min_h(px(44.0))
                .px_2()
                .rounded(move || theme().radius)
                .hover(|s| s.bg(move || theme().accent))
                .active(|s| s.opacity(0.6))
                .child(text("← 뒤로").text_sm().text_color(move || theme().primary))
        }))
        .child(
            text(title)
                .text_lg()
                .font_family("serif")
                .text_color(move || theme().foreground),
        )
}
