use crate::{dirs, nav, pages, shell, store};

use nsh_base::theme;
use nsh_core::{
    desktop::{TitleBarOptions, TitleBarStyle, WindowAttributes},
    element::desktop,
    platform::Idiom,
    prelude::*,
};

/// The app's root: one surface on the theme's background, providing the
/// store every page reads.
#[component]
pub fn App() -> impl IntoElement {
    dirs::pin_engine_data_dir();
    let app = store::Store::new();
    let palette = computed(move || app.view().map(|_| app.layout()));
    effect(move || pages::story::palette(palette.get()));
    provide_context(app);

    effect(move || app.refresh_packs());
    desktop::window()
        .id("main")
        .title("StoryTUI")
        .default_size(Size::new(px(880.0), px(760.0)))
        .content(move || app_surface(app))
}

fn app_surface(app: store::Store) -> impl IntoElement {
    if os().is_desktop() && idiom() != Idiom::Terminal {
        if matches!(
            os(),
            nsh_core::platform::Os::MacOs | nsh_core::platform::Os::Windows
        ) {
            let mut attrs = WindowAttributes::default();
            let mut title_bar = TitleBarOptions::default();
            title_bar.style = TitleBarStyle::Hidden;
            title_bar.height = Some(px(52.0));
            attrs.title_bar = Some(title_bar);
            desktop::current_window().set(attrs);
        }
        on_key("mod+,", |_| nav::push(nav::Route::Settings));
    }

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
    view()
        .flex_1()
        .bg(move || theme().background)
        .child(shell::shell())
}
