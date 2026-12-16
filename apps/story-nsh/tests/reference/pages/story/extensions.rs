//! Play mode, module manager, and live state/inventory panels.

use super::*;
use crate::extensions::{Extensions, Mode, Play, Scope};
use crate::ui::{
    Tone, accent_button, border_subtle, callout, choice_chip, compact_ghost_button, field,
    segmented_tabs, separator, status_badge, subtle_card, surface_subtle, textarea, toggle_switch,
};

fn hint(value: impl IntoReactive<SharedString>) -> impl IntoElement {
    text(value)
        .text_xs()
        .line_height(px(18.0))
        .text_color(move || theme().muted_foreground)
}

fn row() -> View {
    view().flex_row().flex_wrap().items_center().gap_2()
}

fn toggle(
    play: Signal<Play>,
    label: &'static str,
    get: fn(&Play) -> bool,
    set: fn(&mut Play, bool),
) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .py_0p5()
        .child(
            text(label)
                .flex_1()
                .min_w_0()
                .text_sm()
                .text_color(move || theme().foreground),
        )
        .child(toggle_switch(
            move || play.with(get),
            move |value| play.update(|p| set(p, *value)),
        ))
}

fn modes(play: Signal<Play>) -> impl IntoElement {
    let mut count = row();
    for n in 1..=5 {
        count = count.child(choice_chip(
            format!("{n}개"),
            move || play.get().count == n,
            move || play.update(|p| p.count = n),
        ));
    }
    card()
        .gap_4()
        .child(section_title("이 캐릭터의 진행 방식"))
        .child(
            view()
                .gap_2()
                .child(segmented_tabs(
                    vec![
                        (Mode::Chat, "자유 채팅"),
                        (Mode::Mixed, "선택지 혼합"),
                        (Mode::Novel, "인터랙티브 소설"),
                    ],
                    move || play.get().mode,
                    move |mode| play.update(|p| p.mode = mode),
                ))
                .child(callout(
                    Tone::Neutral,
                    move || match play.get().mode {
                        Mode::Chat => {
                            "직접 입력으로 진행합니다. 선택지와 관계 수치는 숨깁니다."
                        }
                        Mode::Mixed => "선택지를 누르거나 직접 행동을 입력할 수 있어요.",
                        Mode::Novel => {
                            "선택지가 있을 때는 본문과 선택지에 집중합니다. 편집할 때는 입력창도 표시합니다."
                        }
                    },
                )),
        )
        .child(when(
            move || play.get().mode != Mode::Chat,
            move || {
                view()
                    .gap_3()
                    .child(separator())
                    .child(
                        view()
                            .gap_1p5()
                            .child(toggle(
                                play,
                                "추천 선택지 자동 표시",
                                |p| p.automatic,
                                |p, v| p.automatic = v,
                            ))
                            .child(toggle(
                                play,
                                "선택 후 문장 편집",
                                |p| p.edit,
                                |p, v| p.edit = v,
                            ))
                            .child(toggle(
                                play,
                                "위험도 표시",
                                |p| p.risk,
                                |p, v| p.risk = v,
                            )),
                    )
                    .child(separator())
                    .child(field(
                        "추천 개수",
                        Some(
                            "모델이 반환한 범위에서 표시합니다. 다시 생성 모델은 설정에서 지정하세요.",
                        ),
                        count.clone(),
                    ))
                    .child(field(
                        "선택지 작성 지침",
                        None,
                        textarea(
                            "예: 대사 하나와 서로 다른 행동 두 개",
                            move || play.get().prompt,
                            move |v: &str| play.update(|p| p.prompt = v.into()),
                        )
                        .min_h(px(88.0)),
                    ))
                    .child(field(
                        "고정 행동",
                        Some("한 줄에 하나씩, 최대 12개. 추천을 꺼도 유지됩니다."),
                        textarea(
                            "주변을 살핀다",
                            move || play.get().fixed,
                            move |v: &str| play.update(|p| p.fixed = v.into()),
                        )
                        .min_h(px(88.0)),
                    ))
            },
        ))
}

fn module_list(store: Store, list: Signal<Extensions>, status: Signal<String>) -> impl IntoElement {
    let (story, room) = store.identity();
    let edit = signal(None::<usize>);
    let note = signal(String::new());
    let filter = signal(0usize);
    let mut filters = row();
    for (i, label) in ["모두", "적용 중", "호환성 확인"].into_iter().enumerate() {
        filters = filters.child(choice_chip(
            label,
            move || filter.get() == i,
            move || filter.set(i),
        ));
    }
    let cards = move || {
        let items = list.get().items;
        let mut body = view().gap_3();
        if items.is_empty() {
            return body.child(subtle_card().child(hint(
                "설치된 모듈이 없습니다. 캐릭터에 포함된 모듈도 직접 켜야 적용됩니다.",
            )));
        }
        for (i, item) in items.iter().enumerate() {
            let package = &item.package;
            let module = &package.module;
            let applies = |entry: &crate::extensions::Installed| {
                entry.enabled
                    && (entry.package.ui.script.is_none() || entry.permission)
                    && match &entry.scope {
                        Scope::Global => true,
                        Scope::Story(id) => id == &story,
                        Scope::Room(id) => id == &room,
                    }
            };
            let collision = applies(item)
                && items[..i].iter().any(|other| {
                    applies(other)
                        && other.package.module.scripts.iter().any(|a| {
                            module
                                .scripts
                                .iter()
                                .any(|b| a.stage == b.stage && a.pattern == b.pattern)
                        })
                });
            if (filter.get() == 1 && !applies(item))
                || (filter.get() == 2 && module.warnings.is_empty() && !collision)
            {
                continue;
            }
            let on = item.enabled && (package.ui.script.is_none() || item.permission);
            let active_here = applies(item);
            let badge = if active_here {
                status_badge("실행 중", Tone::Success)
            } else if on {
                status_badge("다른 범위", Tone::Neutral)
            } else if package.ui.script.is_some() {
                status_badge("권한 필요", Tone::Warning)
            } else {
                status_badge("꺼짐", Tone::Neutral)
            };

            let mut panel = card()
                .gap_3()
                .style_when(
                    move || active_here,
                    |s| s.border_color(move || theme().primary.opacity(0.32)),
                )
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            text(format!("{}. {} {}", i + 1, module.name, package.ui.version))
                                .flex_1()
                                .min_w(px(140.0))
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().foreground),
                        )
                        .child(badge),
                )
                .child(hint(format!(
                    "로어 {}개 · 정규식 {}개 · 트리거 {}개 · 고정 행동 {}개",
                    module.lore.len(),
                    module.scripts.len(),
                    module.triggers.len(),
                    package.ui.choices.len()
                )));

            if collision {
                panel = panel.child(callout(
                    Tone::Warning,
                    "앞선 모듈과 같은 정규식이 있습니다. 순서에 따라 결과가 달라집니다.",
                ));
            }
            if !module.warnings.is_empty() {
                let mut warnings = view().gap_1().child(
                    text(format!("호환성 확인 {}건", module.warnings.len()))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || {
                            theme().color("warning").unwrap_or(theme().muted_foreground)
                        }),
                );
                for warning in module.warnings.iter().take(6) {
                    warnings = warnings.child(hint(warning.clone()));
                }
                panel = panel.child(
                    subtle_card()
                        .border_color(move || {
                            theme()
                                .color("warning")
                                .unwrap_or(theme().border)
                                .opacity(0.30)
                        })
                        .px_3()
                        .py_2()
                        .child(warnings),
                );
            }
            if !module.prompt.is_empty() {
                panel = panel.child(callout(
                    Tone::Neutral,
                    format!(
                        "프롬프트 · {}",
                        module.prompt.chars().take(200).collect::<String>()
                    ),
                ));
            }
            if let Some(script) = &package.ui.script {
                panel = panel.child(callout(
                    Tone::Neutral,
                    format!(
                        "{:?} · 이 실행에서만 본문·변수 읽기와 수정 허용. 파일·네트워크 접근 없음. 변경된 본문은 다음 모델 요청에 포함될 수 있어요.",
                        script.language
                    ),
                ));
            }

            let label = if on {
                "끄기"
            } else if package.ui.script.is_some() {
                "권한 허용하고 켜기"
            } else {
                "켜기"
            };
            let toggle_btn = move || {
                list.update(|l| {
                    let m = &mut l.items[i];
                    m.enabled = !on;
                    m.permission = !on;
                })
            };
            let mut scope_group = row().gap_1p5();
            for (scope_label, scope) in [
                ("전체", Scope::Global),
                ("이 캐릭터", Scope::Story(story.clone())),
                ("이 대화", Scope::Room(room.clone())),
            ] {
                let selected = item.scope == scope;
                scope_group = scope_group.child(choice_chip(
                    scope_label,
                    move || selected,
                    move || list.update(|l| l.items[i].scope = scope.clone()),
                ));
            }
            let actions = view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2p5()
                .child(if on {
                    view().child(secondary_button(label, toggle_btn))
                } else {
                    view().child(accent_button(label, toggle_btn))
                })
                .child(scope_group);

            let mut left_controls = row().gap_1();
            if i > 0 {
                left_controls = left_controls.child(compact_ghost_button("위로", move || {
                    edit.set(None);
                    list.update(|l| l.items.swap(i, i - 1));
                }));
            }
            if i + 1 < items.len() {
                left_controls = left_controls.child(compact_ghost_button("아래로", move || {
                    edit.set(None);
                    list.update(|l| l.items.swap(i, i + 1));
                }));
            }
            left_controls = left_controls
                .child(compact_ghost_button("설정", move || {
                    note.set(list.get_untracked().items[i].note.clone());
                    edit.set(Some(i));
                }))
                .child(compact_ghost_button("내보내기…", move || {
                    export(list.get_untracked().items[i].package.clone(), status)
                }));

            let footer_controls = view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(left_controls)
                .child(danger_ghost_button("제거", move || {
                    edit.set(None);
                    list.update(|l| {
                        l.items.remove(i);
                    });
                }));

            panel = panel
                .child(actions)
                .child(separator())
                .child(footer_controls);

            if edit.get() == Some(i) {
                let mut editor_box = subtle_card().gap_2p5();
                if let Some(script) = &package.ui.script {
                    editor_box = editor_box.child(
                        text(script.code.clone())
                            .text_xs()
                            .line_height(px(18.0))
                            .text_color(move || theme().muted_foreground),
                    );
                }
                editor_box = editor_box
                    .child(
                        textarea(
                            "추가 지침",
                            move || note.get(),
                            move |v: &str| note.set(v.to_owned()),
                        )
                        .min_h(px(84.0)),
                    )
                    .child(view().self_start().child(secondary_button(
                        "지침 반영",
                        move || {
                            list.update(|l| l.items[i].note = note.get_untracked());
                            edit.set(None);
                        },
                    )));
                panel = panel.child(editor_box);
            }
            body = body.child(panel);
        }
        body
    };
    view()
        .gap_3()
        .child(
            subtle_card()
                .gap_2p5()
                .child(
                    row()
                        .child(secondary_button("모듈 설치·업데이트…", move || {
                            store.install_module(list, status, false)
                        }))
                        .child(ghost_button("카드 내장 모듈", move || {
                            store.install_module(list, status, true)
                        })),
                )
                .child(hint(
                    ".risum 또는 JSON · 위에서 아래로 실행됩니다. 같은 이름이나 ID는 교체 전 미리 볼 수 있어요.",
                )),
        )
        .child(filters)
        .child(dynamic(cards))
}

fn export(package: crate::extensions::Package, status: Signal<String>) {
    use std::io::Write;
    let filename = if package.bytes.starts_with(&[111]) {
        "module.risum"
    } else {
        "module.json"
    };
    let pick = pick_save_path(nsh_core::file_dialog::SaveDialog::new().file_name(filename));
    spawn(async move {
        let message = match pick.await {
            Ok(Some(path)) => {
                blocking(move || std::fs::File::create_new(path)?.write_all(&package.bytes))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()))
                    .map(|_| "모듈 파일을 저장했습니다.".into())
                    .unwrap_or_else(|e| e)
            }
            Ok(None) => return,
            Err(e) => e,
        };
        status.set(message);
    });
}

pub(super) fn dialog(store: Store, open: Signal<bool>) -> impl IntoElement {
    let play = signal(store.play());
    let list = signal(store.settings().extensions);
    let status = signal(String::new());
    let tab = signal(0usize);

    modal_page(
        "진행·모듈",
        "닫기",
        move || open.set(false),
        view()
            .gap_4()
            .child(segmented_tabs(
                vec![
                    (0usize, "진행 방식"),
                    (1usize, "모듈 관리"),
                    (2usize, "상태·인벤토리"),
                ],
                move || tab.get(),
                move |index| tab.set(index),
            ))
            .child(when(move || tab.get() == 0, move || modes(play)))
            .child(when(
                move || tab.get() == 1,
                move || module_list(store, list, status),
            ))
            .child(when(
                move || tab.get() == 2,
                move || {
                    let (vars, inventory, _) = store.state_panel();
                    let mut inv_card = card().gap_2p5().child(section_title("인벤토리"));
                    if inventory.is_empty() {
                        inv_card = inv_card.child(hint("아직 소지품이 없어요."));
                    } else {
                        for (k, v) in inventory {
                            inv_card = inv_card.child(
                                view()
                                    .rounded_lg()
                                    .bg(surface_subtle)
                                    .border_1()
                                    .border_color(border_subtle)
                                    .px_3()
                                    .py_2()
                                    .child(
                                        text(format!("{k} × {v}"))
                                            .text_sm()
                                            .tabular_nums()
                                            .text_color(move || theme().foreground),
                                    ),
                            );
                        }
                    }

                    let mut var_card = card().gap_2p5().child(section_title("대화 변수"));
                    if vars.is_empty() {
                        var_card = var_card.child(hint("모듈에서 저장한 변수가 없습니다."));
                    } else {
                        for (k, v) in vars {
                            var_card = var_card.child(
                                view()
                                    .rounded_lg()
                                    .bg(surface_subtle)
                                    .border_1()
                                    .border_color(border_subtle)
                                    .px_3()
                                    .py_2()
                                    .child(
                                        text(format!("{k} · {v}"))
                                            .text_sm()
                                            .text_color(move || theme().foreground),
                                    ),
                            );
                        }
                    }

                    view().gap_3().child(inv_card).child(var_card)
                },
            ))
            .child(when(
                move || !status.with(String::is_empty),
                move || callout(Tone::Neutral, move || status.get()),
            ))
            .child(
                view()
                    .flex_row()
                    .justify_end()
                    .pt_1p5()
                    .child(primary_button(
                        "변경 사항 적용",
                        move || store.busy() || store.retryable(),
                        move || {
                            let mut extras = list.get_untracked();
                            extras.play.insert(store.identity().0, play.get_untracked());
                            match store.save_extensions(extras) {
                                Ok(()) => open.set(false),
                                Err(err) => status.set(err),
                            }
                        },
                    )),
            ),
    )
}

fn panel_content(source: &str) -> View {
    let mut rows = view().flex_1().min_w_0().gap_1();
    let mut bold = false;
    let mut italic = false;
    let mut hidden = false;
    let mut line = row().gap_1p5();
    for (i, fragment) in source.split('<').take(128).enumerate() {
        let value = if i == 0 {
            fragment
        } else if let Some((tag, tail)) = fragment.split_once('>') {
            let tag = tag.to_ascii_lowercase();
            let key = tag
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/');
            match key {
                "style" | "script" | "iframe" => hidden = true,
                "/style" | "/script" | "/iframe" => hidden = false,
                "b" | "strong" | "h3" => bold = true,
                "i" | "em" => italic = true,
                "span" | "div" | "p" => {
                    let css = tag.replace(' ', "");
                    bold = css.contains("font-weight:bold") || css.contains("font-weight:700");
                    italic = css.contains("font-style:italic");
                }
                "/b" | "/strong" | "/i" | "/em" | "/span" => {
                    bold = false;
                    italic = false;
                }
                "br" | "/p" | "/h3" | "/div" => {
                    rows = rows.child(line);
                    line = row().gap_1p5();
                    bold = false;
                    italic = false;
                }
                _ => {}
            }
            tail
        } else {
            fragment
        };
        if !hidden && !value.trim().is_empty() {
            let value = value
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&");
            line = line.child(
                text(value)
                    .text_sm()
                    .style_when(move || bold, |s| s.font_weight(FontWeight::SEMIBOLD))
                    .style_when(move || italic, |s| s.italic())
                    .text_color(move || {
                        if bold {
                            theme().foreground
                        } else {
                            theme().muted_foreground
                        }
                    }),
            );
        }
    }
    rows = rows.child(line);

    subtle_card()
        .flex_row()
        .items_stretch()
        .gap_3()
        .px_3p5()
        .py_2p5()
        .border_color(move || theme().border)
        .child(
            view()
                .w(px(2.5))
                .rounded_full()
                .bg(move || theme().primary.opacity(0.55)),
        )
        .child(rows)
}

pub(super) fn live_panel(store: Store) -> impl IntoElement {
    dynamic(move || {
        let mut panel = view().gap_2p5();
        if let Some(ch) = store.view().and_then(|v| v.cast.into_iter().next()) {
            let emotion = format!("{:?}", ch.current_emotion).to_lowercase();
            if let Some(asset) = store.catalog().assets.iter().find(|a| {
                a.kind == story_assets::AssetKind::Sprite
                    && a.metadata.characters.contains(&ch.id)
                    && (a.name.eq_ignore_ascii_case(&emotion)
                        || a.metadata.emotion.as_deref() == Some(&emotion))
            }) {
                panel = panel.child(gallery::illustration(
                    store,
                    asset.content_hash.clone(),
                    format!("{} · {}", ch.name, asset.name),
                ));
            }
        }
        for content in store.state_panel().2 {
            panel = panel.child(panel_content(&content));
        }
        panel
    })
}
