//! Motion tokens and reduced-motion helpers (see DESIGN.md Motion inventory).

use nsh_core::{element::StyleRefinement, prelude::*};

/// Hover wash and quick color feedback.
pub const INSTANT: f32 = 120.0;
/// Press feedback and control state transitions.
pub const FAST: f32 = 180.0;
/// Sliding indicators, popup exits, and structural transitions.
pub const BASE: f32 = 240.0;
/// Maximum rows staggered on a list wave so long lists never wait.
pub const STAGGER_CAP: usize = 8;
/// Delay per row in a list entrance wave.
pub const STAGGER_STEP: f32 = 50.0;

/// Press scale for buttons.
pub const BUTTON_PRESS_SCALE: f32 = 0.97;
/// Press scale for larger interactive cards and rows.
pub const CARD_PRESS_SCALE: f32 = 0.985;

/// Staggered entrance motion for list/shelf items, disabled under reduced motion.
pub fn stagger_enter(index: usize) -> Motion {
    if reduce_motion() {
        return motion();
    }
    let delay = index.min(STAGGER_CAP) as f32 * STAGGER_STEP;
    motion().entering(MotionPreset::FadeInUp.spec().timing(|t| t.delay(delay)))
}

/// Single entrance motion for newly arriving content (e.g. a story turn).
pub fn content_enter() -> Motion {
    if reduce_motion() {
        return motion();
    }
    motion().entering(MotionPreset::FadeInUp.spec())
}

/// Breathing motion for the live brass indicator; rests still under reduced motion.
pub fn breathe_lamp() -> Motion {
    let m = motion();
    if !reduce_motion() {
        m.play(MotionPreset::Breathe);
    }
    m
}

/// Shared popup starting/ending style: subtle lift and scale from the trigger.
pub fn popup_edge_style(s: StyleRefinement) -> StyleRefinement {
    if reduce_motion() {
        s
    } else {
        s.opacity(0.0).scale(0.97).translate_y(px(-4.0))
    }
}
