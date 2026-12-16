//! The navigation stack's state: the library is the root, the story and the
//! settings open over it, bottom to top.

use nsh_core::prelude::*;

/// Where the user is: the library page, one running story, or settings.
#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    /// The pack library (stack root, always present).
    Home,
    /// A story session is being played.
    Story,
    /// Provider and generation settings.
    Settings,
}

#[derive(Clone)]
struct Routes(Vec<Route>);

impl Default for Routes {
    fn default() -> Self {
        Routes(vec![Route::Home])
    }
}

fn routes() -> Signal<Routes> {
    global::<Routes>()
}

/// The routes, bottom to top (tracked where it is read).
pub fn open_routes() -> Vec<Route> {
    routes().with(|routes| routes.0.clone())
}

/// Whether a page can be popped (tracked where it is read).
pub fn can_go_back() -> bool {
    routes().with(|routes| routes.0.len() > 1)
}

/// Push a route (refused when it is already on the stack, so a double tap
/// cannot push twice).
pub fn push(route: Route) {
    routes().update(|routes| {
        if !routes.0.contains(&route) {
            routes.0.push(route);
        }
    });
}

pub fn truncate(count: usize) {
    routes().update(|routes| routes.0.truncate(count.max(1)));
}
