//! The app shell: the navigation stack and its pages, no page logic.

use nsh_base::nav_stack;
use nsh_core::prelude::*;

use crate::nav;
use crate::pages::{home_page, settings_page, story_page};

/// The whole app below the window: a stack whose root is the library.
pub(crate) fn shell() -> impl IntoElement {
    let store = crate::store::Store::from_context();
    nav_stack().flex_1().child(each(
        nav::open_routes,
        |route: &nav::Route| route_label(route),
        move |route, depth| {
            let page = match route.get_untracked() {
                nav::Route::Home => home_page(),
                nav::Route::Story => story_page(),
                nav::Route::Settings => settings_page(),
            };
            page.key(route_label(&route.get_untracked()))
                .on_dismiss(move || store.dismiss_page(depth.get_untracked()))
        },
    ))
}

fn route_label(route: &nav::Route) -> String {
    match route {
        nav::Route::Home => "home".to_string(),
        nav::Route::Story => "story".to_string(),
        nav::Route::Settings => "settings".to_string(),
    }
}
