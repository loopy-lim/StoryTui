use super::*;
pub(super) fn chapter(store: Store) -> impl IntoElement {
    view().child(backdrop(store).map(image))
}
