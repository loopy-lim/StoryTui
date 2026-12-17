mod bridge;
pub mod chatgpt;
mod dirs;
mod extensions;
mod images;
mod nav;
mod settings;
mod store;
mod transfer;

pub use dirs::set_root_override;
use nsh_core::prelude::*;

#[native_module("src/native")]
fn native(registry: &mut Registry) {
    registry.register::<bridge::Backend>();
}

#[cfg(feature = "reference-ui")]
#[path = "../tests/reference/pages/mod.rs"]
mod pages;
#[cfg(feature = "reference-ui")]
#[path = "../tests/reference/root.rs"]
mod reference;
#[cfg(feature = "reference-ui")]
#[path = "../tests/reference/shell.rs"]
mod shell;
#[cfg(feature = "reference-ui")]
#[path = "../tests/reference/ui/mod.rs"]
mod ui;
#[cfg(feature = "reference-ui")]
pub use reference::App;
