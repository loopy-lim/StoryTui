use super::*;
use crate::extensions::{self as ext, Extensions, Installed, Mode, Package, Play, Scope};
use story_core::engine::Transition;
use story_model::{ChoiceView, GameState};

type Panel = (Vec<(String, String)>, Vec<(String, String)>, Vec<String>);

impl Session {
    pub(super) fn reduce_with_extensions(
        &mut self,
        mut cmd: EngineCommand,
        extras: &Extensions,
    ) -> Result<Transition, String> {
        let game = &self.engine.game;
        let mut active = extras.active(game);
        if matches!(cmd, EngineCommand::StartNewGame) {
            active.retain(|m| !matches!(m.scope, Scope::Room(_)));
        }
        let policy = extras.policy(game);
        let mut vars = ext::variables(game);
        let cycle = matches!(cmd, EngineCommand::CycleTurnVariant { .. });
        let side = self
            .engine
            .pending
            .as_ref()
            .is_some_and(|p| p.side_kind.is_some());
        if matches!(cmd, EngineCommand::StartNewGame) {
            self.variant_vars.clear();
            self.pending_vars = None;
        }
        vars.insert("chat_index".into(), game.turn.to_string());
        let name = ext::character(&self.pack);
        let mut input = None;
        let submitted = match &cmd {
            EngineCommand::SubmitFreeAction { action } => Some(action.original_text.clone()),
            EngineCommand::SubmitChoice { choice_id } => game
                .history
                .last()
                .and_then(|h| h.choices.iter().find(|c| &c.id == choice_id))
                .map(|c| c.label.clone()),
            _ => None,
        };
        if matches!(cmd, EngineCommand::StartNewGame) {
            vars.clear();
            for item in &active {
                item.package.module.run_triggers(
                    story_import::modules::TriggerStage::Start,
                    &self.pack.opening_md,
                    &mut vars,
                    name,
                );
            }
            input = Some(vars.clone());
        }
        if let Some(original) = submitted
            && !active.is_empty()
        {
            let mut text = original.clone();
            for item in &active {
                text = item.package.module.input(&text, &mut vars, name);
            }
            if text.trim().is_empty() || text.len() > 65536 {
                return Err("모듈이 비어 있거나 너무 긴 입력을 반환했습니다.".into());
            }
            if text != original {
                let view = build_view(&self.engine, &self.pack, None, None);
                cmd = EngineCommand::SubmitFreeAction {
                    action: Box::new(player_input(&text, &view.cast)),
                };
            }
            input = Some(vars.clone());
        }
        let decorated;
        let pack = if !active.is_empty() || extras.play.contains_key(&game.story_id) {
            decorated = ext::decorate(
                &self.pack,
                &active,
                &policy,
                self.pending_vars.as_ref().unwrap_or(&vars),
            );
            &decorated
        } else {
            &self.pack
        };
        let mut engine = std::borrow::Cow::Borrowed(&self.engine);
        if let Some(entries) = &self.engine.lorebook_override
            && pack.lorebook.entries.len() > self.pack.lorebook.entries.len()
            && !matches!(
                cmd,
                EngineCommand::SetLorebookEntries { .. } | EngineCommand::StartNewGame
            )
        {
            let mut combined = entries.clone();
            combined.extend_from_slice(&pack.lorebook.entries[self.pack.lorebook.entries.len()..]);
            engine.to_mut().lorebook_override = Some(combined);
        }
        let mut next = reduce(&engine, cmd, pack).map_err(|e| e.to_string())?;
        if matches!(engine, std::borrow::Cow::Owned(_)) {
            next.state.lorebook_override = self.engine.lorebook_override.clone();
        }
        if input.is_some() && next.state.pending.is_some() {
            self.pending_vars = input;
        }
        let advanced = next.state.game.history.len() > game.history.len()
            && next.state.game.stable_generation_id != game.stable_generation_id;
        let extension = if side && next.state.pending.is_none() {
            game.history
                .last()
                .zip(next.state.game.history.last())
                .and_then(|(old, new)| {
                    new.narration
                        .strip_prefix(&old.narration)?
                        .strip_prefix("\n\n")
                        .map(|suffix| (&old.narration, suffix.to_owned()))
                })
        } else {
            None
        };
        if cycle && let Some(entry) = next.state.game.history.last() {
            let digest = story_persistence::checksum::hex_sha256(entry.narration.as_bytes());
            if let Some((_, _, values)) = self
                .variant_vars
                .iter()
                .rev()
                .find(|(turn, key, _)| *turn == entry.turn && *key == digest)
            {
                ext::set_variables(&mut next.state.game, values.clone());
                sync_checkpoint(&mut next.state);
            }
        }
        if advanced || extension.is_some() {
            if let Some(pending) = self.pending_vars.take() {
                vars = pending;
            }
            let mut updated = false;
            if !active.is_empty()
                && let Some(entry) = next.state.game.history.last_mut()
            {
                vars.insert("chat_index".into(), entry.turn.to_string());
                let mut text = extension
                    .as_ref()
                    .map(|(_, suffix)| suffix.clone())
                    .unwrap_or_else(|| entry.narration.clone());
                for item in active {
                    let module = &item.package.module;
                    let result = module.output(&text, &mut vars, name);
                    if !result.trim().is_empty() && result.len() <= 65536 {
                        text = result;
                    }
                    if let Some(script) = &item.package.ui.script {
                        match script.run(&text, &mut vars) {
                            Ok(value) => text = value,
                            Err(reason) => next.effects.push(EngineEffect::ShowRecoverableError(
                                DomainErrorView {
                                    code: "module_script".into(),
                                    title_ko: format!("{} 실행 실패", module.name),
                                    message_ko: reason,
                                    recoverable: true,
                                },
                            )),
                        }
                    }
                }
                entry.narration = if let Some((old, _)) = extension {
                    format!("{old}\n\n{text}")
                } else {
                    text
                };
                if let Some((turn, i, variants)) = &mut next.state.current_variants
                    && *turn == entry.turn
                    && let Some(value) = variants.get_mut(*i)
                {
                    *value = entry.narration.clone();
                }
                let key = story_persistence::checksum::hex_sha256(entry.narration.as_bytes());
                if !ext::set_variables(&mut next.state.game, vars) {
                    next.effects
                        .push(EngineEffect::ShowRecoverableError(DomainErrorView {
                            code: "variable_limit".into(),
                            title_ko: "일부 모듈 변수는 저장되지 않았어요".into(),
                            message_ko: "대화별 최대 128개, 값당 4 KiB, 합계 64 KiB입니다.".into(),
                            recoverable: true,
                        }));
                }
                self.variant_vars.push_back((
                    next.state.game.turn,
                    key,
                    ext::variables(&next.state.game),
                ));
                if self.variant_vars.len() > 64 {
                    self.variant_vars.pop_front();
                }
                sync_checkpoint(&mut next.state);
                updated = true;
            }
            if (!policy.automatic || policy.mode == Mode::Chat)
                && next
                    .state
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.choice_refresh)
            {
                next.state.pending = None;
                next.state.lineage.clear();
                next.effects
                    .retain(|e| !matches!(e, EngineEffect::RequestGeneration { .. }));
                updated = true;
            }
            if updated {
                if let Some(pending) = &mut next.state.pending
                    && pending.choice_refresh
                {
                    pending.checkpoint = next.state.game.clone();
                }
                for effect in &mut next.effects {
                    if let EngineEffect::PublishView(view) = effect {
                        **view =
                            build_view(&next.state, &self.pack, next.state.pending.as_ref(), None);
                    }
                }
            }
        }
        if next.state.pending.is_none() && next.state.retry_pending.is_none() {
            self.pending_vars = None;
        }
        Ok(next)
    }
}

fn sync_checkpoint(state: &mut EngineState) {
    let game = &state.game;
    if let Some(cp) = state.checkpoints.iter_mut().rev().find(|cp| {
        cp.game.session_id == game.session_id
            && cp.game.turn == game.turn
            && cp.game.stable_generation_id == game.stable_generation_id
    }) {
        cp.game = game.clone();
    }
}

impl Store {
    pub fn play(&self) -> Play {
        self.settings.with(|s| {
            self.session.with(|slot| {
                slot.as_ref()
                    .map(|sesh| s.extensions.policy(&sesh.engine.game))
                    .or_else(|| s.extensions.play.get("").cloned())
                    .unwrap_or_default()
            })
        })
    }
    pub fn identity(&self) -> (String, String) {
        self.session.with(|slot| {
            slot.as_ref()
                .map(|s| {
                    (
                        s.engine.game.story_id.clone(),
                        s.engine.game.session_id.to_string(),
                    )
                })
                .unwrap_or_default()
        })
    }
    pub fn save_extensions(&self, extras: Extensions) -> Result<(), String> {
        if self.busy() || self.retryable() {
            return Err("진행 중인 생성을 마치고 적용하세요.".into());
        }
        extras.validate()?;
        let mut settings = self.settings.get_untracked();
        settings.extensions = extras;
        self.apply_settings(settings);
        self.refresh_history();
        Ok(())
    }
    pub fn choice_list(&self) -> Vec<ChoiceView> {
        let Some(view) = self.view() else {
            return vec![];
        };
        let settings = self.settings();
        self.session.with(|slot| {
            let Some(s) = slot.as_ref() else {
                return vec![];
            };
            let game = &s.engine.game;
            let play = settings.extensions.policy(game);
            if play.mode == Mode::Chat {
                return vec![];
            }
            let mut choices = Vec::new();
            let mut lines: Vec<String> = play.fixed.lines().map(str::to_owned).collect();
            let mut vars = ext::variables(game);
            for item in settings.extensions.active(game) {
                for choice in &item.package.ui.choices {
                    lines.push(item.package.module.expand(
                        choice,
                        &mut vars,
                        ext::character(&s.pack),
                    ));
                }
            }
            for line in lines
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .take(12)
            {
                choices.push(ChoiceView {
                    id: format!("fixed:{}", choices.len()),
                    label: line.into(),
                    risk: Default::default(),
                    preview: None,
                });
            }
            if play.automatic
                || self.requested_choices.get() == game.stable_generation_id
                    && game.stable_generation_id.is_some()
            {
                choices.extend(view.choices.into_iter().take(play.count as usize));
            }
            choices
        })
    }
    pub fn run_choice(&self, id: String, label: String) {
        if self.play().edit {
            self.draft.set(label);
        } else if id.starts_with("fixed:") {
            self.submit_free_text(&label);
        } else {
            self.submit_choice(id);
        }
    }
    pub fn state_panel(&self) -> Panel {
        let _ = self.view.get();
        let extras = self.settings().extensions;
        self.session.with(|slot| {
            let Some(s) = slot.as_ref() else {
                return Default::default();
            };
            let game = &s.engine.game;
            let mut vars = ext::variables(game);
            let values = vars.clone().into_iter().collect();
            let inventory = game
                .inventory
                .iter()
                .map(|(k, v)| (k.clone(), v.to_string()))
                .chain(vars.iter().filter_map(|(k, v)| {
                    k.strip_prefix("item.")
                        .map(|name| (name.to_string(), v.clone()))
                }))
                .collect();
            let mut panels = vec![];
            for item in extras.active(game) {
                if !item.package.ui.panel.is_empty() {
                    panels.push(item.package.module.expand(
                        &item.package.ui.panel,
                        &mut vars,
                        ext::character(&s.pack),
                    ));
                }
            }
            (values, inventory, panels)
        })
    }
    pub fn install_module(&self, list: Signal<Extensions>, status: Signal<String>, bundled: bool) {
        let (story, room) = self.identity();
        let path = self.session.with(|s| {
            s.as_ref()
                .map(|s| s.pack.pack_root.join("sources/module.risum"))
        });
        let pick = (!bundled).then(|| {
            pick_files(
                nsh_core::picker::FilePickRequest::default()
                    .filter(nsh_core::file_dialog::FileFilter::new(
                        "RisuAI / StoryTUI",
                        ["risum", "json"],
                    ))
                    .max_size(ext::MAX_MODULE as u64),
            )
        });
        let store = *self;
        spawn(async move {
            let data = if let Some(pick) = pick {
                let Some(file) = pick.await.into_iter().next() else {
                    status.set("선택한 파일이 없어요.".into());
                    return;
                };
                Some(file.data.bytes().to_vec())
            } else {
                None
            };
            let result = blocking(move || {
                use std::io::Read;
                let bytes = if let Some(data) = data {
                    data
                } else {
                    let mut bytes = vec![];
                    std::fs::File::open(path.ok_or("팩이 없습니다.")?)
                        .map_err(|_| "이 카드에 포함된 모듈이 없습니다.")?
                        .take(ext::MAX_MODULE as u64 + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|e| e.to_string())?;
                    bytes
                };
                Package::parse(bytes)
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|v| v);
            if store.identity().1 != room {
                return;
            }
            let package = match result {
                Ok(p) => p,
                Err(e) => {
                    status.set(e);
                    return;
                }
            };
            let mut extras = list.get_untracked();
            let mut install = Installed {
                scope: Scope::Story(story),
                enabled: false,
                permission: false,
                package,
                note: String::new(),
            };
            let message = if let Some(old) = extras.items.iter_mut().find(|it| {
                (!install.package.module.id.is_empty()
                    && it.package.module.id == install.package.module.id)
                    || it.package.module.name == install.package.module.name
            }) {
                if old.package.digest == install.package.digest {
                    status.set("이미 설치된 모듈입니다.".into());
                    return;
                }
                install.scope = old.scope.clone();
                install.note = old.note.clone();
                *old = install;
                "같은 이름 또는 ID의 모듈을 교체할 예정입니다. 적용 전까지 기존 버전이 유지됩니다."
            } else {
                extras.items.push(install);
                "목록에 추가했습니다. 적용 범위와 호환성을 확인하고 켜세요."
            };
            if let Err(e) = extras.validate() {
                status.set(e.into());
                return;
            }
            list.set(extras);
            status.set(message.into());
        });
    }
}

pub(super) fn display(
    text: &str,
    game: &GameState,
    pack: &StoryPack,
    extras: &Extensions,
) -> String {
    let mut value = text.to_owned();
    let mut vars = ext::variables(game);
    for item in extras.active(game) {
        value = item
            .package
            .module
            .display(&value, &mut vars, ext::character(pack));
    }
    value
}
