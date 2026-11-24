//! The app's `ui` layer: styled controls composed from `nsh_base`, one look
//! for every screen (see DESIGN.md). Pages import from here and never style
//! base controls themselves.

mod button;
mod parts;

pub use button::{ghost_button, primary_button};
pub use parts::{
    card, empty_state, notice_banner, page_header, risk_badge, section_title, spinner_row,
};
