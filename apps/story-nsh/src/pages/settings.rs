//! The settings page: provider mode, endpoint, model, and temperature.

use nsh_base::{SelectItem, nav_page, select, theme};
use nsh_core::{element::Screen, prelude::*};

use crate::settings::{Settings, TEMPERATURE_PRESETS};
use crate::store::Store;
use crate::ui::{card, page_header, section_title};

/// The settings page. Changes apply immediately and persist to disk.
pub(crate) fn settings_page() -> Screen {
    let store = Store::from_context();
    nav_page().title("설정").header(page_header("설정")).child(
        scroll().flex_1().min_h(px(0.0)).child(
            view()
                .p_4()
                .pb_safe_area_plus(px(16.0))
                .gap_5()
                .child(section_title("이야기 엔진"))
                .child(card().gap_4().child(select_field(
                    store,
                    "생성 방식",
                    vec![
                        ("builtin", "오프라인 내장 엔진"),
                        ("server", "로컬 서버 (OpenAI 호환)"),
                    ],
                    |settings| settings.mode.clone(),
                    |settings, mode| settings.mode = mode.to_string(),
                )))
                .child(when(
                    move || store.settings().mode == "server",
                    move || card().gap_4().child(server_fields(store)),
                ))
                .child(section_title("문체"))
                .child(
                    card().gap_4().child(select_field(
                        store,
                        "온도",
                        TEMPERATURE_PRESETS
                            .iter()
                            .map(|preset| (preset.0, preset.2))
                            .collect(),
                        |settings| format!("{}", settings.temperature),
                        |settings, temperature| {
                            if let Ok(value) = temperature.parse::<f32>() {
                                settings.temperature = value;
                            }
                        },
                    )),
                )
                .child(section_title("화면과 키보드"))
                .child(
                    card().gap_2().child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .min_h(px(44.0))
                            .child(
                                view().gap_1().child(
                                    text("하드웨어 키보드 사용")
                                        .text_base()
                                        .text_color(move || theme().foreground),
                                ).child(
                                    text("키보드 커버·외장 키보드를 쓸 때 켜 주세요. 화면 키보드를 위한 여백을 없애요.")
                                        .text_sm()
                                        .text_color(move || theme().muted_foreground),
                                ),
                            )
                            .child(
                                nsh_base::switch()
                                    .checked(move || store.settings().hardware_keyboard)
                                    .on_change(move |on: &bool| {
                                        let mut settings = store.settings();
                                        settings.hardware_keyboard = *on;
                                        store.apply_settings(settings);
                                    }),
                            ),
                    ),
                )
                .child(
                    text("설정은 바로 적용돼요. 진행 중인 생성이 있으면 끝난 뒤에 바뀌어요.")
                        .text_sm()
                        .text_color(move || theme().muted_foreground),
                ),
        ),
    )
}

/// A labeled select bound to one settings field. Changes apply immediately.
fn select_field(
    store: Store,
    label: &'static str,
    items: Vec<(&'static str, &'static str)>,
    value: impl Fn(&Settings) -> String + Copy + 'static,
    on_change: impl Fn(&mut Settings, &str) + Copy + 'static,
) -> impl IntoElement {
    let select_items = items
        .iter()
        .map(|(value, title)| SelectItem::new(*value, *title))
        .collect::<Vec<_>>();
    view().gap_2().child(section_title(label)).child(
        select()
            .items(select_items)
            .value(move || Some(SharedString::from(value(&store.settings()))))
            .on_change(move |next: &Option<SharedString>| {
                if let Some(next) = next {
                    let mut settings = store.settings();
                    on_change(&mut settings, next.as_ref());
                    store.apply_settings(settings);
                }
            })
            .trigger(trigger_field(move || {
                let current = value(&store.settings());
                items
                    .iter()
                    .find(|(item_value, _)| *item_value == current)
                    .map(|(_, title)| *title)
                    .unwrap_or(current.as_str())
                    .to_string()
            }))
            .popup_style(|s| {
                s.min_w(px(240.0))
                    .p_1()
                    .rounded_lg()
                    .border_1()
                    .border_color(move || theme().border)
                    .bg(move || theme().popover)
                    .shadow_lg()
            })
            .item_class("rounded px-3 py-2 text-sm data-focus:bg-accent"),
    )
}

/// The server-mode endpoint and model fields.
fn server_fields(store: Store) -> impl IntoElement {
    view()
        .gap_4()
        .child(text_field(
            store,
            "서버 주소",
            "http://127.0.0.1:8080",
            |settings| settings.base_url.clone(),
            |settings, url| settings.base_url = url,
        ))
        .child(text_field(
            store,
            "모델",
            "mlx-community/Llama-3.2-3B-Instruct",
            |settings| settings.model.clone(),
            |settings, model| settings.model = model,
        ))
}

/// A labeled single-line text field bound to a settings field. The change
/// applies on submit (return key) or when the field loses focus.
fn text_field(
    store: Store,
    label: &'static str,
    placeholder: &'static str,
    get: impl Fn(&Settings) -> String + Copy + 'static,
    set: impl Fn(&mut Settings, String) + Copy + 'static,
) -> impl IntoElement {
    let draft = signal(None::<String>);
    view().gap_2().child(section_title(label)).child(
        nsh_base::input()
            .value(move || {
                if let Some(text) = draft.get() {
                    return text;
                }
                get(&store.settings())
            })
            .on_change(move |text: &str| draft.set(Some(text.to_owned())))
            .on_submit(move |text: &str| {
                let mut settings = store.settings();
                set(&mut settings, text.to_string());
                store.apply_settings(settings);
                draft.set(None);
            })
            .on_blur(move || {
                if let Some(text) = draft.get_untracked() {
                    let mut settings = store.settings();
                    set(&mut settings, text);
                    store.apply_settings(settings);
                    draft.set(None);
                }
            })
            .placeholder(placeholder)
            .placeholder_color(move || color(theme().muted_foreground))
            .caret_color(move || color(theme().primary))
            .min_h(px(44.0))
            .px_4()
            .text_base()
            .rounded_lg()
            .border_1()
            .border_color(move || theme().input)
            .bg(move || theme().card)
            .focus(|s| s.border_color(move || theme().ring))
            .text_color(move || theme().foreground),
    )
}

/// A select's trigger, matching the text fields' look.
fn trigger_field(label: impl Fn() -> String + 'static) -> impl IntoElement {
    view()
        .min_h(px(44.0))
        .flex_1()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .px_4()
        .rounded_lg()
        .border_1()
        .border_color(move || theme().input)
        .bg(move || theme().card)
        .child(
            text(label)
                .text_base()
                .text_color(move || theme().foreground),
        )
        .child(
            text("▾")
                .text_sm()
                .text_color(move || theme().muted_foreground),
        )
}
