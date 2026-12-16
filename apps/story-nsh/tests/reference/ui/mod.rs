//! The app's `ui` layer: styled controls composed from `nsh_base`, one look
//! for every screen (see DESIGN.md). Pages import from here and never style
//! base controls themselves.

mod button;
mod controls;
mod dialog;
mod input;
mod menu;
pub mod motion;
mod parts;

pub use button::{
    accent_button, choice_chip, compact_ghost_button, danger_ghost_button, ghost_button,
    primary_button, secondary_button,
};
pub use controls::{segmented_tabs, select_control, toggle_switch};
pub use dialog::modal_page;
pub use input::{composer_input, field, text_input, textarea};
pub use menu::{menu_danger_row, menu_divider, menu_row, menu_section_label, overflow_menu};
pub use parts::{
    Tone, border_subtle, callout, card, disclosure_row, empty_state, is_touch_platform,
    notice_banner, page_header, page_header_with_action, risk_badge, section_title, separator,
    spinner_row, status_badge, subtle_card, surface_subtle, uses_custom_header,
};
