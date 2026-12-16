//! Visual-novel cinema stage: layered backdrop and character portrait under a
//! dark scrim, speaker nameplate and latest narration paragraph with natural
//! stepping, media cues on the latest turn, and a collapsible scene transcript.

use super::*;
use nsh_core::{Color, ObjectPosition, PositionAxis, TextShadow};
use story_model::TimeSlot;

#[derive(Clone, Copy, PartialEq, Eq)]
struct StepState {
    turn_id: Option<story_model::uuid::Uuid>,
    turn: u32,
    narration_len: usize,
    index: usize,
}

fn resolve_step(
    block: &crate::store::HistoryBlock,
    paragraph_count: usize,
    saved: Option<StepState>,
) -> usize {
    let last = paragraph_count.saturating_sub(1);
    match saved {
        Some(state)
            if state.turn_id == block.id
                && state.turn == block.turn
                && state.narration_len == block.narration.len() =>
        {
            state.index.min(last)
        }
        _ => 0,
    }
}

fn time_slot_label(slot: TimeSlot) -> &'static str {
    match slot {
        TimeSlot::Dawn => "새벽",
        TimeSlot::Morning => "아침",
        TimeSlot::Afternoon => "오후",
        TimeSlot::Evening => "저녁",
        TimeSlot::Night => "밤",
    }
}

fn subtle_shadow() -> TextShadow {
    TextShadow {
        color: Color::from(rgba(0x000000d9)),
        offset_x: px(0.0),
        offset_y: px(1.0),
        radius: px(8.0),
    }
}

fn dialogue_shadow() -> TextShadow {
    TextShadow {
        color: Color::from(rgba(0x000000e6)),
        offset_x: px(0.0),
        offset_y: px(2.0),
        radius: px(14.0),
    }
}

fn cinema_step_button(
    label: &'static str,
    accessible_label: &'static str,
    disabled: bool,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let min_h = if crate::ui::is_touch_platform() {
        px(38.0)
    } else {
        px(30.0)
    };
    button()
        .on_press(on_press)
        .disabled(disabled)
        .accessibility_label(accessible_label)
        .min_h(min_h)
        .px_2p5()
        .py_1()
        .items_center()
        .justify_center()
        .rounded_md()
        .border_1()
        .border_color(rgba(0xf5efe62b))
        .bg(rgba(0x10131abc))
        .hover(|s| s.border_color(rgba(0xe6b87c85)).bg(rgba(0x221c17e0)))
        .active(|s| {
            let s = s.bg(rgba(0x2b231ce8));
            if reduce_motion() {
                s
            } else {
                s.scale(crate::ui::motion::BUTTON_PRESS_SCALE)
            }
        })
        .transition_transform()
        .duration(crate::ui::motion::FAST)
        .focus_visible(|s| {
            s.outline(px(2.0))
                .outline_offset(px(2.0))
                .outline_color(rgb(0xf0c98d))
        })
        .disabled_style(|s| s.opacity(0.32))
        .child(
            text(label)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgba(0xf5efe6eb)),
        )
}

pub(super) fn stage(store: Store) -> impl IntoElement {
    let backlog = signal(false);
    let step = signal(None::<StepState>);
    let measured_width = signal(0.0_f32);
    let stage_width = computed(move || {
        let w = measured_width.get();
        if w > 0.0 { w } else { window().width.0 }
    });
    let compact = computed(move || stage_width.get() <= 520.0);
    let is_terminal = idiom() == nsh_core::platform::Idiom::Terminal;
    let text_only =
        is_terminal || (super::portrait(store).is_none() && super::backdrop(store).is_none());

    let stage_label = move || {
        let location = store.view().map(|v| v.location_display).unwrap_or_default();
        let speaker = super::speaker(store);
        match (location.trim().is_empty(), speaker.trim().is_empty()) {
            (false, false) => format!("{location}, {speaker}"),
            (false, true) => location,
            (true, false) => speaker,
            (true, true) => "장면 무대".to_string(),
        }
    };

    let player_action = dynamic(move || {
        let quoted = store
            .history()
            .into_iter()
            .last()
            .and_then(|entry| entry.player_text)?;
        Some(
            view()
                .flex_row()
                .items_stretch()
                .gap_2p5()
                .rounded_lg()
                .px_3()
                .py_2()
                .bg(crate::ui::surface_subtle)
                .child(
                    view()
                        .w(px(2.5))
                        .rounded_full()
                        .bg(move || theme().primary.opacity(0.65)),
                )
                .child(
                    text(format!("➤ {quoted}"))
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .line_height(px(21.0))
                        .italic()
                        .text_color(move || theme().muted_foreground),
                ),
        )
    });

    let backdrop_layer = dynamic(move || {
        let is_compact = compact.get();
        let frame = view()
            .absolute()
            .inset_0()
            .z_index(1)
            .pointer_events(PointerEvents::None);
        let Some(src) = super::backdrop(store) else {
            return frame
                .bg_linear_to_br()
                .gradient_from(rgb(0x1a1e2a))
                .gradient_via(rgb(0x10131c))
                .gradient_to(rgb(0x090b10));
        };
        let img = image(src)
            .w_full()
            .h_full()
            .object_fit(ResizeMode::Cover)
            .object_position(if is_compact {
                ObjectPosition::new(
                    PositionAxis::start(DefiniteLength::Fraction(percentage(0.18))),
                    PositionAxis::start(DefiniteLength::Fraction(percentage(0.40))),
                )
            } else {
                ObjectPosition::new(
                    PositionAxis::start(DefiniteLength::Fraction(percentage(0.22))),
                    PositionAxis::start(DefiniteLength::Fraction(percentage(0.44))),
                )
            });
        let img = if is_compact {
            img.brightness(0.45).blur(px(2.0)).saturate(0.90)
        } else {
            img.brightness(0.56)
                .contrast(1.06)
                .saturate(0.94)
                .scale(1.02)
        };
        frame.child(img)
    });

    let portrait_layer = dynamic(move || {
        let src = super::portrait(store)?;
        let width = stage_width.get();
        let is_compact = compact.get();
        let art = image(src)
            .w_full()
            .h_full()
            .object_fit(ResizeMode::Cover)
            .object_top()
            .contrast(1.03)
            .saturate(0.96);
        if is_compact {
            Some(
                view()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(width.clamp(260.0, 420.0)))
                    .z_index(2)
                    .pointer_events(PointerEvents::None)
                    .mask_linear(
                        deg(180.0),
                        [
                            (black(), percentage(0.0)),
                            (black(), percentage(0.72)),
                            (transparent_black(), percentage(1.0)),
                        ],
                    )
                    .child(art),
            )
        } else {
            Some(
                view()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(px(-8.0))
                    .w(px((width * 0.72).clamp(320.0, 520.0)))
                    .z_index(2)
                    .pointer_events(PointerEvents::None)
                    .mask_linear(
                        deg(90.0),
                        [
                            (transparent_black(), percentage(0.0)),
                            (black().opacity(0.38), percentage(0.12)),
                            (black(), percentage(0.28)),
                            (black(), percentage(1.0)),
                        ],
                    )
                    .child(art),
            )
        }
    });

    let warm_glow = view()
        .absolute()
        .inset_0()
        .z_index(3)
        .pointer_events(PointerEvents::None)
        .bg_linear_to_br()
        .gradient_from(rgba(0xe8ad6624))
        .gradient_via(transparent_black())
        .gradient_via_position(percentage(0.45))
        .gradient_to(rgba(0x07090e7a));

    let cool_rim = view()
        .absolute()
        .inset_0()
        .z_index(3)
        .pointer_events(PointerEvents::None)
        .bg_linear_to_bl()
        .gradient_from(rgba(0x7aa2c61f))
        .gradient_via(transparent_black())
        .gradient_via_position(percentage(0.42))
        .gradient_to(transparent_black());

    let vignette = view()
        .absolute()
        .inset_0()
        .z_index(3)
        .pointer_events(PointerEvents::None)
        .bg_radial()
        .gradient_from(transparent_black())
        .gradient_via(rgba(0x07090e14))
        .gradient_via_position(percentage(0.54))
        .gradient_to(rgba(0x07090e94));

    let top_scrim = view()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(relative(0.28))
        .z_index(4)
        .pointer_events(PointerEvents::None)
        .bg_linear_to_b()
        .gradient_from(rgba(0x090b10a3))
        .gradient_via(rgba(0x090b102e))
        .gradient_via_position(percentage(0.50))
        .gradient_to(transparent_black());

    let bottom_scrim = view()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(move || {
            if compact.get() {
                relative(0.70)
            } else {
                relative(0.72)
            }
        })
        .z_index(4)
        .pointer_events(PointerEvents::None)
        .bg_linear_to_t()
        .gradient_from(rgba(0x0a0c11f7))
        .gradient_via(rgba(0x0a0c11cc))
        .gradient_via_position(move || {
            if compact.get() {
                percentage(0.50)
            } else {
                percentage(0.42)
            }
        })
        .gradient_to(transparent_black());

    let floor_scrim = view()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(relative(0.34))
        .z_index(4)
        .pointer_events(PointerEvents::None)
        .bg_linear_to_t()
        .gradient_from(rgba(0x0a0c11fa))
        .gradient_via(rgba(0x0a0c11d6))
        .gradient_to(transparent_black());

    let top_meta = view()
        .flex_row()
        .items_center()
        .justify_end()
        .w_full()
        .child(dynamic(move || {
            let current = store.view()?;
            let location = current.location_display.trim().to_owned();
            let slot = time_slot_label(current.time_slot);
            let mut row = view().flex_row().flex_wrap().items_center().gap_2p5();
            if !location.is_empty() {
                row = row
                    .child(
                        text(location)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .letter_spacing(px(0.8))
                            .text_color(rgb(0xf2dfc0))
                            .text_shadow([subtle_shadow()]),
                    )
                    .child(view().w(px(1.0)).h(px(10.0)).bg(rgba(0xf5efe647)));
            }
            Some(
                row.child(
                    text(slot)
                        .text_size(px(11.5))
                        .letter_spacing(px(0.8))
                        .text_color(rgba(0xd6e0ebc7))
                        .text_shadow([subtle_shadow()]),
                ),
            )
        }));

    let dialogue_overlay = dynamic(move || {
        let Some(entry) = store.history().into_iter().last() else {
            return view();
        };
        let paragraphs = story_model::timeline::paragraphs(&entry.narration);
        let fallback = entry.narration.trim();
        let total = if paragraphs.is_empty() {
            usize::from(!fallback.is_empty())
        } else {
            paragraphs.len()
        };
        let current = resolve_step(&entry, total, step.get());
        let active_text = paragraphs.get(current).copied().unwrap_or(fallback);
        let speaker_name = super::speaker(store);
        let active_text = active_text
            .strip_prefix(&format!("{speaker_name}:"))
            .unwrap_or(active_text)
            .trim_start();
        let (size, leading, family) = super::typography(store);
        let rise = crate::ui::motion::content_enter();

        let turn_id = entry.id;
        let turn = entry.turn;
        let narration_len = entry.narration.len();
        let step_to = move |target: usize| {
            step.set(Some(StepState {
                turn_id,
                turn,
                narration_len,
                index: target,
            }));
        };

        let mut dialogue = view()
            .w_full()
            .gap(move || if compact.get() { px(7.0) } else { px(9.0) })
            .pt(move || if compact.get() { px(12.0) } else { px(14.0) })
            .bind_motion(&rise)
            .child(
                view()
                    .w_full()
                    .h(px(1.0))
                    .mb_1()
                    .bg_linear_to_r()
                    .gradient_from(rgba(0xe8b8788c))
                    .gradient_via(rgba(0xf5efe629))
                    .gradient_via_position(percentage(0.52))
                    .gradient_to(transparent_black()),
            );

        if !speaker_name.trim().is_empty() {
            dialogue = dialogue.child(
                view()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(view().w(px(16.0)).h(px(1.0)).bg(rgba(0xe6b87cd9)))
                    .child(
                        text(speaker_name)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .letter_spacing(px(1.8))
                            .text_color(rgb(0xe6b87c))
                            .text_shadow([subtle_shadow()]),
                    ),
            );
        }

        if !active_text.is_empty() {
            let prose = text_view()
                .markdown(Some(SharedString::from(active_text.to_owned())))
                .selectable(true)
                .gap_2()
                .text_size(px(size))
                .line_height(px(leading))
                .text_color(rgb(0xfaf5ec))
                .text_shadow([dialogue_shadow()]);
            let prose = if family.trim().is_empty() {
                prose
            } else {
                prose.font_family(family)
            };
            dialogue = dialogue.child(view().w_full().max_w(px(560.0)).child(prose));
        }

        if total > 1 {
            let mut progress = view().flex_row().items_center().gap_1p5();
            if total <= 8 {
                for index in 0..total {
                    let active = index == current;
                    progress = progress.child(
                        button()
                            .on_press(move || step_to(index))
                            .accessibility_label(format!("{}번째 문단", index + 1))
                            .min_h(px(24.0))
                            .px_0p5()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .focus_visible(|s| {
                                s.outline(px(2.0))
                                    .outline_offset(px(1.0))
                                    .outline_color(rgb(0xf0c98d))
                            })
                            .child(
                                view()
                                    .h(px(4.0))
                                    .w(if active { px(18.0) } else { px(6.0) })
                                    .rounded_full()
                                    .bg(if active {
                                        rgb(0xe6b87c)
                                    } else {
                                        rgba(0xf5efe647)
                                    }),
                            ),
                    );
                }
            }
            progress = progress.child(
                text(format!("{} / {total}", current + 1))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .tabular_nums()
                    .pl_1()
                    .text_color(rgba(0xf5efe6a6)),
            );

            dialogue = dialogue.child(
                view()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pt_2()
                    .child(progress)
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .child(cinema_step_button(
                                "‹ 이전 문단",
                                "이전 문단",
                                current == 0,
                                move || step_to(current.saturating_sub(1)),
                            ))
                            .child(cinema_step_button(
                                "다음 문단 ›",
                                "다음 문단",
                                current + 1 >= total,
                                move || step_to((current + 1).min(total - 1)),
                            )),
                    ),
            );
        }

        dialogue
    });

    let chrome = view()
        .relative()
        .z_index(5)
        .flex_col()
        .justify_between()
        .w_full()
        .min_h(move || {
            if text_only {
                px(0.0)
            } else if compact.get() {
                px(420.0)
            } else {
                px(460.0)
            }
        })
        .px(move || if compact.get() { px(16.0) } else { px(26.0) })
        .pt(move || if compact.get() { px(14.0) } else { px(18.0) })
        .pb(move || if compact.get() { px(18.0) } else { px(22.0) })
        .gap_3()
        .child(top_meta)
        .child((!text_only).then(|| {
            view()
                .flex_1()
                .min_h(move || if compact.get() { px(168.0) } else { px(185.0) })
        }))
        .child(dialogue_overlay);

    let stage_frame = view()
        .relative()
        .w_full()
        .rounded_2xl()
        .border_1()
        .border_color(rgba(0xf5efe626))
        .bg(rgb(0x0c0e13))
        .shadow_md()
        .overflow_hidden()
        .label(stage_label)
        .on_layout(move |bounds: &Bounds<Points>| {
            let width = bounds.size.width.0;
            if width > 0.0 && (measured_width.get_untracked() - width).abs() > 1.0 {
                measured_width.set(width);
            }
        })
        .child(backdrop_layer)
        .child(portrait_layer)
        .child(warm_glow)
        .child(cool_rim)
        .child(vignette)
        .child(top_scrim)
        .child(bottom_scrim)
        .child(floor_scrim)
        .child(chrome);

    let media_cues = dynamic(move || {
        let entry = store.history().into_iter().last()?;
        if entry.media.is_empty() {
            return None;
        }
        let mut stack = view().gap_2p5();
        let can_toggle = !store.writing_blocked();
        for cue in &entry.media {
            if !cue.hidden {
                stack = stack.child(gallery::illustration(
                    store,
                    cue.content_hash.clone(),
                    cue.alt.clone(),
                ));
            }
            if can_toggle {
                let id = entry.id;
                let paragraph = cue.paragraph;
                stack = stack.child(view().self_start().child(crate::ui::compact_ghost_button(
                    if cue.hidden {
                        "삽화 다시 보기"
                    } else {
                        "삽화 숨기기"
                    },
                    move || store.toggle_media(id, paragraph),
                )));
            }
        }
        Some(stack)
    });

    let backlog_bar = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(crate::ui::secondary_button(
            "이전 장면 보기 / 접기",
            move || backlog.update(|show| *show = !*show),
        ))
        .child(when(
            move || store.history_len() > 1,
            move || {
                text(move || {
                    if backlog.get() {
                        "이전 장면 펼쳐짐".to_string()
                    } else {
                        format!("이전 장면 {}개", store.history_len().saturating_sub(1))
                    }
                })
                .text_xs()
                .tabular_nums()
                .text_color(move || theme().muted_foreground)
            },
        ));

    view()
        .w_full()
        .gap_4()
        .child(player_action)
        .child(stage_frame)
        .child(media_cues)
        .child(backlog_bar)
        .child(when(
            move || backlog.get(),
            move || {
                let rise = crate::ui::motion::content_enter();
                view()
                    .w_full()
                    .gap_3()
                    .pt_1()
                    .bind_motion(&rise)
                    .child(super::transcript(store))
            },
        ))
}
