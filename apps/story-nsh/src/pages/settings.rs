//! The settings page: simple defaults up front, advanced per-role overrides tucked away.

use nsh_base::{nav_page, theme};
use nsh_core::prelude::*;

use crate::settings::{Pipeline, ReadingMode, Settings, TEMPERATURE_PRESETS};
use crate::store::Store;
use crate::ui::{
    Tone, card, choice_chip, field, ghost_button, page_header, primary_button, section_title,
    segmented_tabs, select_control, separator, spinner_row, status_badge, text_input,
    toggle_switch,
};

/// The settings page. Changes apply immediately and persist to disk.
pub(crate) fn settings_page() -> NavPage {
    let store = Store::from_context();
    nav_page().title("설정").header(page_header("설정")).child(
        scroll().flex_1().min_h(px(0.0)).child(
            view()
                .p_4()
                .pb_safe_area_plus(px(24.0))
                .gap_6()
                .max_w(px(620.0))
                .w_full()
                .self_center()
                .child(
                    view()
                        .gap_3()
                        .child(section_title("이야기 엔진"))
                        .child(
                            card()
                                .gap_4()
                                .child(select_setting(
                                    store,
                                    "생성 방식",
                                    Some("기본 내장 엔진으로 바로 시작하거나, OpenAI 호환 서버를 연결할 수 있어요."),
                                    vec![
                                        ("builtin", "오프라인 내장 엔진"),
                                        ("server", "OpenAI 호환 서버"),
                                    ],
                                    |settings| settings.mode.clone(),
                                    |settings, mode| settings.mode = mode.to_string(),
                                ))
                                .child(separator())
                                .child(dynamic(move || pipeline_field(store))),
                        )
                        .child(when(
                            move || store.settings().mode == "server",
                            move || {
                                card()
                                    .gap_4()
                                    .child(server_fields(store))
                                    .child(
                                        text("선택한 서버에 이야기 설정, 캐릭터 정보, 기억, 최근 대화와 입력을 보냅니다. 번역 시 영어 초안도 보냅니다.")
                                            .text_xs()
                                            .text_color(move || theme().muted_foreground),
                                    )
                            },
                        )),
                )
                .child(
                    view()
                        .gap_3()
                        .child(section_title("읽기와 문체"))
                        .child(
                            card()
                                .gap_4()
                                .child(field(
                                    "읽기 방식",
                                    Some("같은 이야기 기록을 책처럼 읽거나, 채팅·비주얼 노벨로 바꿔 볼 수 있어요."),
                                    segmented_tabs(
                                        vec![
                                            (ReadingMode::Reader, "독서"),
                                            (ReadingMode::Chat, "채팅"),
                                            (ReadingMode::VisualNovel, "비주얼 노벨"),
                                        ],
                                        move || store.settings().reading,
                                        move |mode| {
                                            let mut settings = store.settings();
                                            settings.reading = mode;
                                            store.apply_settings(settings);
                                        },
                                    ),
                                ))
                                .child(separator())
                                .child(select_setting(
                                    store,
                                    "온도",
                                    Some("문장의 자유도와 변주 폭을 고릅니다."),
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
                        ),
                )
                .child(
                    view()
                        .gap_3()
                        .child(section_title("기기"))
                        .child(
                            card().child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap_4()
                                    .min_h(px(44.0))
                                    .child(
                                        view()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_1()
                                            .child(
                                                text("하드웨어 키보드 사용")
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(move || theme().foreground),
                                            )
                                            .child(
                                                text("키보드 커버·외장 키보드를 쓸 때 켜 주세요. 화면 키보드 여백을 없애요.")
                                                    .text_xs()
                                                    .text_color(move || theme().muted_foreground),
                                            ),
                                    )
                                    .child(toggle_switch(
                                        move || store.settings().hardware_keyboard,
                                        move |on: &bool| {
                                            let mut settings = store.settings();
                                            settings.hardware_keyboard = *on;
                                            store.apply_settings(settings);
                                        },
                                    )),
                            ),
                        ),
                )
                .child(
                    text("생성 중에 바꾼 설정은 이야기를 다시 열 때 적용돼요.")
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                ),
        ),
    )
}

fn pipeline_field(store: Store) -> impl IntoElement {
    let mut items = vec![
        ("single", "한국어 단일 생성"),
        ("director", "감독 계획 후 집필"),
    ];
    if store.settings().mode == "server" {
        items.push(("translate", "영어 집필 후 한국어 번역"));
    }
    select_setting(
        store,
        "집필 과정",
        None,
        items,
        |settings| {
            match settings.active_pipeline() {
                Pipeline::Single => "single",
                Pipeline::DirectorWriter => "director",
                Pipeline::Translate => "translate",
            }
            .to_string()
        },
        |settings, value| {
            settings.pipeline = match value {
                "director" => Pipeline::DirectorWriter,
                "translate" => Pipeline::Translate,
                _ => Pipeline::Single,
            }
        },
    )
}

/// A labeled select bound to one settings field. Changes apply immediately.
fn select_setting(
    store: Store,
    label: &'static str,
    hint: Option<&'static str>,
    items: Vec<(&'static str, &'static str)>,
    value: impl Fn(&Settings) -> String + Copy + 'static,
    on_change: impl Fn(&mut Settings, &str) + Copy + 'static,
) -> impl IntoElement {
    field(
        label,
        hint,
        select_control(
            label,
            items,
            move || value(&store.settings()),
            move |next| {
                let mut settings = store.settings();
                on_change(&mut settings, next);
                store.apply_settings(settings);
            },
        ),
    )
}

/// The server-mode endpoint and model fields, with advanced per-role overrides tucked behind a toggle.
fn server_fields(store: Store) -> impl IntoElement {
    let has_role_models = {
        let m = &store.settings().models;
        !m.director.is_empty()
            || !m.writer.is_empty()
            || !m.choice.is_empty()
            || !m.translator.is_empty()
    };
    let show_roles = signal(has_role_models);

    view()
        .gap_4()
        .child(text_setting(
            store,
            "서버 주소",
            "http://127.0.0.1:8080",
            |settings| settings.base_url.clone(),
            |settings, url| settings.base_url = url,
        ))
        .child(text_setting(
            store,
            "모델",
            "서버의 기본 모델 ID",
            |settings| settings.model.clone(),
            |settings, model| settings.model = model,
        ))
        .child(server_diagnostics(store))
        .child(separator())
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    view()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            text("역할별 모델 세부 설정")
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            text("비워 두면 위 기본 모델을 사용해요.")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(ghost_button(
                    move || if show_roles.get() { "접기" } else { "열기" },
                    move || show_roles.update(|open| *open = !*open),
                )),
        )
        .child(when(
            move || show_roles.get(),
            move || {
                view()
                    .gap_3()
                    .child(text_setting(
                        store,
                        "감독",
                        "기본 모델로 계획",
                        |s| s.models.director.clone(),
                        |s, model| s.models.director = model,
                    ))
                    .child(text_setting(
                        store,
                        "집필",
                        "기본 모델로 집필",
                        |s| s.models.writer.clone(),
                        |s, model| s.models.writer = model,
                    ))
                    .child(text_setting(
                        store,
                        "선택지 재생성",
                        "기본 모델로 선택지 생성",
                        |s| s.models.choice.clone(),
                        |s, model| s.models.choice = model,
                    ))
                    .child(text_setting(
                        store,
                        "번역",
                        "기본 모델로 번역",
                        |s| s.models.translator.clone(),
                        |s, model| s.models.translator = model,
                    ))
            },
        ))
}

fn server_diagnostics(store: Store) -> impl IntoElement {
    use story_model::ProviderHealth;
    let busy = signal(false);
    let report = signal(None::<(String, Tone, String, Vec<String>)>);

    view()
        .gap_3()
        .child(view().self_start().child(primary_button(
            "연결 확인·모델 목록",
            move || busy.get(),
            move || {
                let settings = store.settings();
                let config = crate::settings::provider_config(&settings);
                let endpoint = config.base_url.clone();
                let provider = crate::settings::build_provider(&config);
                busy.set(true);
                report.set(None);
                spawn(async move {
                    let (tone, message, models) = match provider {
                        Err(_) => (Tone::Danger, "서버 주소와 설정을 확인해 주세요.", vec![]),
                        Ok(provider) => {
                            let (health, models) =
                                tokio::join!(provider.health(), provider.list_models());
                            let (tone, message) = match health {
                                Ok(ProviderHealth::Ready) => (Tone::Success, "서버가 응답했어요."),
                                Ok(ProviderHealth::Loading) => {
                                    (Tone::Warning, "모델을 불러오는 중이에요.")
                                }
                                Ok(ProviderHealth::Degraded) => {
                                    (Tone::Warning, "응답이 늦거나 서버가 혼잡해요.")
                                }
                                Ok(ProviderHealth::Misconfigured) => {
                                    (Tone::Danger, "주소와 인증 설정을 확인해 주세요.")
                                }
                                _ => (Tone::Danger, "서버 상태를 확인할 수 없어요."),
                            };
                            let models = models
                                .unwrap_or_default()
                                .into_iter()
                                .filter(|id| {
                                    !id.is_empty()
                                        && id.len() <= 256
                                        && !id.chars().any(char::is_control)
                                })
                                .take(40)
                                .collect();
                            (tone, message, models)
                        }
                    };
                    report.set(Some((endpoint, tone, message.into(), models)));
                    busy.set(false);
                });
            },
        )))
        .child(dynamic(move || {
            let mut list = view().gap_2();
            if busy.get() {
                return list.child(spinner_row(|| "서버 확인 중…"));
            }
            if let Some((endpoint, tone, message, models)) = report.get()
                && endpoint == crate::settings::provider_config(&store.settings()).base_url
            {
                list = list.child(status_badge(message, tone));
                if models.is_empty() {
                    return list.child(
                        text("모델 목록이 없으면 ID를 직접 입력하세요.")
                            .text_xs()
                            .text_color(move || theme().muted_foreground),
                    );
                }
                list = list.child(
                    text("기본 모델 선택")
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().muted_foreground),
                );
                let mut chips = view().flex_row().flex_wrap().gap_2();
                for id in models {
                    let selected_id = id.clone();
                    let click_id = id.clone();
                    chips = chips.child(choice_chip(
                        id,
                        move || store.settings().model == selected_id,
                        move || {
                            let mut settings = store.settings();
                            settings.model = click_id.clone();
                            store.apply_settings(settings);
                        },
                    ));
                }
                list = list.child(chips);
            }
            list
        }))
}

/// A labeled single-line text field bound to a settings field. Applies on submit or blur.
fn text_setting(
    store: Store,
    label: &'static str,
    placeholder: &'static str,
    get: impl Fn(&Settings) -> String + Copy + 'static,
    set: impl Fn(&mut Settings, String) + Copy + 'static,
) -> impl IntoElement {
    let draft = signal(None::<String>);
    field(
        label,
        None,
        text_input(
            placeholder,
            move || {
                if let Some(text) = draft.get() {
                    return text;
                }
                get(&store.settings())
            },
            move |text: &str| draft.set(Some(text.to_owned())),
        )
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
        }),
    )
}
