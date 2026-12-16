//! One module per page of the stack.

mod home;
mod settings;
pub(crate) mod story;

pub(crate) use home::home_page;
pub(crate) use settings::settings_page;
pub(crate) use story::story_page;
