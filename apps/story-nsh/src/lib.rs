//! StoryTUI as a native app: the library, the story session, the settings.

mod dirs;
mod nav;
mod pages;
mod settings;
mod shell;
mod store;
mod ui;

pub use dirs::set_root_override;

use nsh_base::theme;
use nsh_core::prelude::*;

/// The app's UI set (`nsh.json` `"rust"`).
#[native_module("src/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

/// The app's root: one surface on the theme's background, providing the
/// store every page reads.
#[component]
pub fn App() -> impl IntoElement {
    dirs::pin_engine_data_dir();
    let app = store::Store::new();
    provide_context(app);
    // An open keyboard eats Back: the first press closes it instead of
    // navigating out of the page the user is typing on. With a hardware
    // keyboard the reported inset is never a real keyboard (Android never
    // raises the IME), so the guard must not eat that press.
    let guard = app;
    on_back_press(move || {
        if keyboard_height() > Points(0.0) && !guard.settings().hardware_keyboard {
            dismiss_keyboard();
            return true;
        }
        false
    });
    effect(move || app.refresh_packs());
    // The root view is the app's screen; the desktop runner puts it in the
    // main window (`main.rs`'s `AppOptions` sizes it). Re-keying on the
    // surface size remounts the tree when the window rotates or resizes,
    // so no stale layout survives the change.
    view().flex_1().child(dynamic(move || {
        let size = window();
        untracked(|| {
            view()
                .flex_1()
                .key(format!("shell-{}x{}", size.width, size.height))
                .bg(move || theme().background)
                .child(shell::shell())
        })
    }))
}
