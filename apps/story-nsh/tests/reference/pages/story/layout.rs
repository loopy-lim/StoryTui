use super::*;
use crate::settings::{Layout, ReadingMode::*};
use crate::ui::segmented_tabs;

pub(crate) fn modes() -> Vec<(ReadingMode, &'static str)> {
    vec![(Chat, "채팅"), (Reader, "소설"), (VisualNovel, "시네마")]
}

pub(crate) fn palette(layout: Option<Layout>) {
    let base = include_str!("../../../../theme.json");
    let mut json: serde_json::Value = serde_json::from_str(base).unwrap();
    if let Some(l) = layout {
        let dark = l.light < 0 || (l.light == 0 && l.mode == VisualNovel);
        let mut values = json["cssVars"][if dark { "dark" } else { "light" }].clone();
        let (paper, ink, accent, subtle) = match (l.mode, dark) {
            (Chat, false) => ("#ffffff", "#202942", "#334ecc", "#eff2fa"),
            (Chat, true) => ("#121825", "#edf2ff", "#a7baff", "#1c2639"),
            (Reader, false) => ("#f4efe6", "#28231e", "#a23821", "#eee7db"),
            (Reader, true) => ("#191817", "#f4eadb", "#efa28e", "#211f1c"),
            (VisualNovel, true) => ("#0b0d13", "#faf7f1", "#edbd7c", "#12151d"),
            (VisualNovel, false) => ("#eeeeef", "#161821", "#764012", "#e4e4e8"),
        };
        for (key, val) in [
            ("background", paper),
            ("foreground", ink),
            ("primary", accent),
            ("ring", accent),
            ("surface-subtle", subtle),
            ("accent", subtle),
            ("muted", subtle),
            ("card", paper),
        ] {
            values[key] = val.into();
        }
        json["cssVars"]["light"] = values.clone();
        json["cssVars"]["dark"] = values;
    }
    if let Ok(tokens) = nsh_base::tokens_of(Some(&json.to_string())) {
        nsh_core::element::set_tokens(tokens);
    }
}

pub(super) fn typography(store: Store) -> (f32, f32, &'static str) {
    let l = store.layout();
    let size = if l.mode == Chat { 15.0 } else { 17.0 } + 2.0 * f32::from(l.size.clamp(-1, 1));
    let serif = l.font == 1 || (l.font == 0 && l.mode != Chat);
    (
        size,
        size * (1.75 + 0.24 * f32::from(l.leading.clamp(-1, 1))),
        if serif { "serif" } else { "sans-serif" },
    )
}

pub(super) fn speaker(store: Store) -> String {
    store.speaker()
}
fn artwork(store: Store, background: bool) -> Option<ImageSrc> {
    use story_assets::AssetKind;
    let id = store.identity().0;
    let meta = store.packs().into_iter().find(|p| p.story_id == id)?;
    let path = if background {
        let location = store.location_id();
        meta.backdrops
            .iter()
            .find(|p| p.file_stem().and_then(|v| v.to_str()) == Some(location.as_str()))
            .or_else(|| meta.backdrops.first())
            .cloned()
    } else {
        meta.cover.filter(|p| !meta.backdrops.contains(p))
    };
    if let Some(path) = path {
        return Some(ImageSrc::from(path.to_string_lossy().into_owned()));
    }
    let catalog = store.catalog();
    let asset = catalog.assets.iter().find(|a| {
        if background {
            a.kind == AssetKind::Background
        } else {
            matches!(a.kind, AssetKind::Portrait | AssetKind::Sprite)
        }
    })?;
    store.thumbnail(asset.content_hash.clone()).get()
}
pub(super) fn portrait(store: Store) -> Option<ImageSrc> {
    artwork(store, false)
}
pub(super) fn backdrop(store: Store) -> Option<ImageSrc> {
    artwork(store, true)
}

pub(super) fn bar(store: Store, open: Signal<bool>, following: Signal<bool>) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .self_center()
        .w_full()
        .max_w(px(620.0))
        .px_3()
        .py_1()
        .gap_2()
        .child(view().flex_1().child(segmented_tabs(
            modes(),
            move || store.layout().mode,
            move |mode| {
                let room = store
                    .settings()
                    .layouts
                    .contains_key(&store.layout_keys().1);
                following.set(store.history_len() > 1);
                store.set_layout(
                    Layout {
                        mode,
                        ..store.layout()
                    },
                    room,
                );
            },
        )))
        .child(compact_ghost_button("화면 설정", move || {
            open.set(true)
        }))
}

pub(super) fn dialog(store: Store, open: Signal<bool>) -> impl IntoElement {
    let value = signal(store.layout());
    let room = signal(
        store
            .settings()
            .layouts
            .contains_key(&store.layout_keys().1),
    );
    let row = move |label: &'static str,
                    labels: [&'static str; 3],
                    get: fn(Layout) -> i8,
                    set: fn(&mut Layout, i8)| {
        view()
            .gap_2()
            .child(section_title(label))
            .child(segmented_tabs(
                vec![(-1, labels[0]), (0, labels[1]), (1, labels[2])],
                move || get(value.get()),
                move |x| value.update(|v| set(v, x)),
            ))
    };
    modal_page(
        "화면 설정",
        "취소",
        move || open.set(false),
        view()
            .gap_4()
            .child(segmented_tabs(
                modes(),
                move || value.get().mode,
                move |mode| value.update(|l| l.mode = mode),
            ))
            .child(row(
                "글꼴",
                ["고딕", "화면 기본", "명조"],
                |l| l.font,
                |l, x| l.font = x,
            ))
            .child(row(
                "글자 크기",
                ["작게", "보통", "크게"],
                |l| l.size,
                |l, x| l.size = x,
            ))
            .child(row(
                "줄 간격",
                ["좁게", "보통", "넓게"],
                |l| l.leading,
                |l, x| l.leading = x,
            ))
            .child(row(
                "배경 밝기",
                ["어둡게", "화면 기본", "밝게"],
                |l| l.light,
                |l, x| l.light = x,
            ))
            .child(section_title("적용 범위"))
            .child(segmented_tabs(
                vec![(false, "이 캐릭터 기본값"), (true, "이 대화방만")],
                move || room.get(),
                move |v| room.set(v),
            ))
            .child(primary_button(
                "화면 적용",
                || false,
                move || {
                    store.set_layout(value.get_untracked(), room.get_untracked());
                    open.set(false)
                },
            )),
    )
}
