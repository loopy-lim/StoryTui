use crate::{
    extensions::{Extensions, Scope as ModuleScope},
    settings::{Layout, Settings},
    store::{Store, library::CharacterEdit},
};
use nsh_core::prelude::*;
use serde_json::{Value, json};
use story_core::engine_cmd::EngineCommand;
use story_runtime::saves::MANUAL_SLOTS;

#[derive(Debug, Clone, PartialEq, Props)]
pub struct BackendProps {
    /// Sequenced JSON command from the TSX controller.
    pub request: Prop<SharedString>,
}
#[derive(Debug, Clone, PartialEq, Event)]
pub enum BackendEvent {
    /// A read-only JSON projection, without credentials or executable module data.
    #[args(snapshot)]
    State(SharedString),
}
#[derive(Clone, Copy)]
struct Bridge {
    store: Store,
    feedback: Signal<String>,
    pending: Signal<Extensions>,
    slots: Signal<Vec<String>>,
    models: Signal<Vec<String>>,
    artwork: Signal<std::sync::Arc<std::collections::BTreeMap<String, String>>>,
    chatgpt: Signal<crate::chatgpt::Connection>,
    signing_in: Signal<bool>,
    sign_in_attempt: Signal<Option<std::sync::Arc<tokio_util::sync::CancellationToken>>>,
    models_engine: Signal<String>,
    models_request: Signal<u64>,
}

/// Keeps the Rust story session alive independently of mounted TSX screens.
#[component]
pub fn Backend(props: BackendProps, cx: Scope<BackendEvent>) -> impl IntoElement {
    crate::dirs::pin_engine_data_dir();
    let store = Store::new();
    let bridge = Bridge {
        store,
        feedback: signal(String::new()),
        pending: signal(Extensions::default()),
        slots: signal(Vec::new()),
        models: signal(Vec::new()),
        artwork: signal(Default::default()),
        chatgpt: signal(crate::chatgpt::current()),
        signing_in: signal(false),
        sign_in_attempt: signal(None),
        models_engine: signal(String::new()),
        models_request: signal(0),
    };
    spawn(async move { store.refresh_packs() });
    effect(move || {
        let catalog = store.catalog();
        let Ok(storage) = store.assets() else { return };
        store.spawn_session(async move {
            let source = catalog.clone();
            let result = blocking(move || {
                source
                    .assets
                    .iter()
                    .filter(|a| a.mime.starts_with("image/"))
                    .filter_map(|a| {
                        let file = storage.verified_path(&a.content_hash).ok()?;
                        Some((a.content_hash.clone(), path(&file)))
                    })
                    .collect::<std::collections::BTreeMap<_, _>>()
            })
            .await;
            if let Ok(paths) = result
                && std::sync::Arc::ptr_eq(&catalog, &store.catalog())
            {
                bridge.artwork.set(std::sync::Arc::new(paths));
            }
        });
    });
    effect(move || {
        let request = props.request.get();
        if let Ok(cmd) = serde_json::from_str::<Value>(&request) {
            spawn(async move {
                bridge.feedback.set(String::new());
                if let Err(e) = bridge.dispatch(&cmd) {
                    bridge.feedback.set(e);
                }
            });
        }
    });
    effect(move || {
        let pending = bridge.pending.get();
        untracked(|| {
            if !pending.items.is_empty() && pending != store.settings().extensions {
                if let Err(err) = store.save_extensions(pending) {
                    bridge.feedback.set(err)
                } else {
                    bridge
                        .feedback
                        .set("모듈을 설치했어요. 내용을 확인한 뒤 켜세요.".into())
                }
            }
        });
    });
    effect(move || cx.emit(BackendEvent::State(bridge.snapshot().to_string().into())));
    view().size(px(0.0)).absolute()
}
fn export(package: crate::extensions::Package, status: Signal<String>) {
    use std::io::Write;
    let filename = if package.bytes.starts_with(&[111]) {
        "module.risum"
    } else {
        "module.json"
    };
    let picker = pick_save_path(nsh_core::file_dialog::SaveDialog::new().file_name(filename));
    spawn(async move {
        let result = match picker.await {
            Ok(Some(path)) => {
                blocking(move || std::fs::File::create_new(path)?.write_all(&package.bytes))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()))
            }
            Ok(None) => return,
            Err(e) => Err(e),
        };
        status.set(
            result
                .err()
                .unwrap_or_else(|| "모듈 파일을 저장했습니다.".into()),
        );
    });
}
fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn decode<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T, String> {
    serde_json::from_value(v.clone()).map_err(|_| "입력 형식이 올바르지 않아요.".to_owned())
}
fn path(p: &std::path::Path) -> String {
    p.to_string_lossy().into_owned()
}
impl Bridge {
    fn snapshot(self) -> Value {
        let s = self.store;
        let packs = s.visible_packs();
        let index = s.library.index.get();
        let all_rooms = s.library.rooms.get();
        let entries: Vec<_> = packs.iter().map(|p| {
            let m = index.characters.get(&p.dir_name).cloned().unwrap_or_default();
            let rooms: Vec<_> = all_rooms.get(&p.story_id).into_iter().flatten().map(|r| json!({
                "id":r.slot_id, "name":r.name, "scene":r.scene, "saved":r.saved_at.timestamp(), "default":r.default
            })).collect();
            json!({"id":p.dir_name,"title":p.title,"cover":p.cover.as_deref().map(path).unwrap_or_default(),
                "backdrop":p.backdrops.first().map(|b|path(b)).unwrap_or_default(),
                "author":m.creator.unwrap_or_default(),"description":crate::store::library::description_of(p),
                "favorite":m.favorite,"folder":m.folder.unwrap_or_default(),"tags":m.tags,"rooms":rooms})
        }).collect();
        let mut settings = s.settings();
        let layout = s.layout();
        let keys = s.layout_keys();
        let room_only = settings.layouts.contains_key(&keys.1);
        let first = !settings.chose_layout;
        let play = s.play();
        let (_, inventory, panels) = s.state_panel();
        let modules:Vec<_>=settings.extensions.items.iter().map(|item|json!({"name":item.package.module.name,"warnings":item.package.module.warnings,"note":item.note,"script":item.package.ui.script.is_some(),"enabled":item.enabled&&(item.package.ui.script.is_none()||item.permission),"scope":match &item.scope{ModuleScope::Global=>"global",ModuleScope::Story(_)=>"story",ModuleScope::Room(_)=>"room"}})).collect();
        let mut assets = Vec::new();
        let story=s.view().map(|v|{
        let (story,_)=s.identity();
        let meta=packs.iter().find(|p|p.story_id==story);
        let location=s.location_id();
        let mut background=meta.and_then(|p|p.backdrops.iter().find(|a|a.file_stem().and_then(|n|n.to_str())==Some(location.as_str())).or_else(||p.backdrops.first())).map(|p|path(p)).unwrap_or_default();
        let mut portrait=meta.and_then(|p|p.cover.as_deref()).map(path).filter(|p|p!=&background).unwrap_or_default();
        let catalog=s.catalog();
        let paths=self.artwork.get();
        for a in &catalog.assets {
                if let Some(src)=paths.get(&a.content_hash) {
                    if portrait.is_empty()&&matches!(a.kind,story_assets::AssetKind::Portrait|story_assets::AssetKind::Sprite){portrait=src.clone();}
                    if background.is_empty()&&a.kind==story_assets::AssetKind::Background{background=src.clone();}
                    assets.push(json!({"src":src,"id":a.id,"name":a.name}));
                }
        }
        let history:Vec<_>=s.history().into_iter().map(|b|{
            let media:Vec<_>=b.media.iter().filter_map(|m|Some(json!({"src":paths.get(&m.content_hash)?,"alt":m.alt,"paragraph":m.paragraph,"hidden":m.hidden}))).collect();
            json!({"id":b.id.map(|v|v.to_string()).unwrap_or_default(),"turn":b.turn,"player":b.player_text.unwrap_or_default(),"text":b.narration,"media":media})
        }).collect();
        let choices:Vec<_>=s.choice_list().into_iter().map(|c|json!({"id":c.id,"label":c.label,"hint":c.preview.unwrap_or_default(),"risk":if !play.risk||c.id.starts_with("fixed:"){""}else{match c.risk{story_model::RiskLevel::Safe=>"안전",story_model::RiskLevel::Low=>"낮음",story_model::RiskLevel::Medium=>"보통",_=>"높음"}}})).collect();
        let stats=v.cast.first().map(|c|format!("호감 {}  신뢰 {}  긴장 {}",c.affection,c.trust,c.tension)).unwrap_or_default();
        json!({"id":meta.map(|p|p.dir_name.as_str()).unwrap_or_default(),"room":keys.1.trim_start_matches("room:"),"title":v.story_title,"speaker":s.speaker(),"location":v.location_display,"turn":v.status.turn,"portrait":portrait,"background":background,"history":history,"choices":choices,"stats":stats,"preview":s.preview(),"busy":s.busy(),"undo":v.undo_checkpoint_id.is_some(),"panels":panels,"play":format!("{:?}",play.mode).to_lowercase(),"edit":play.edit})
    });
        let notice = s
            .notice()
            .map(|n| format!("{} {}", n.title_ko, n.message_ko))
            .unwrap_or_else(|| self.feedback.get());
        let preview=s.transfer.preview.get().map(|p|json!({"title":p.title,"details":p.details,"warnings":p.warnings,"settings":p.has_settings}));
        settings.extensions = Extensions::default();
        settings.layouts.clear();
        let mut ui = json!(settings);
        ui["sort"] = json!(index.sort);
        ui["engines"] = json!(crate::settings::MODES);
        ui["serverPresets"] = json!(crate::settings::server_presets());
        ui["tools"] = json!({"models":self.models.get(),"modules":modules,"play":play,"assets":assets,"imageStatus":s.image_status.get(),"generating":s.image_job.get().is_some(),"backup":preview,"transfer":s.transfer.status.get(),"slots":self.slots.get(),"chatgpt":self.chatgpt.get(),"signingIn":self.signing_in.get(),"modelsEngine":self.models_engine.get(),"inventory":inventory,"journal":s.journal()});
        json!({"packs":entries,"first":first,"loading":s.loading_packs()||s.opening(),"layout":layout,"roomOnly":room_only,"story":story,"notice":notice,"greetings":s.greeting_prompt().then(||s.greetings.get()),"newRoom":s.library.new_room.get(),"settings":ui})
    }
    fn dispatch(self, cmd: &Value) -> Result<(), String> {
        let s = self.store;
        let p = &cmd["payload"];
        let action = string(&cmd["action"]);
        let id = if p.is_string() {
            string(p)
        } else {
            string(&p["id"])
        };
        let pack = || s.pack_of(id).ok_or("캐릭터를 찾을 수 없어요.");
        let room = || {
            s.rooms(&pack()?.story_id)
                .into_iter()
                .find(|r| r.slot_id == string(&p["room"]))
                .ok_or("대화방을 찾을 수 없어요.")
        };
        match action {
            "dismiss" => s.dismiss_notice(),
            "back" => s.leave_session(),
            "import" => s.import_card(),
            "open" | "room" | "newRoom" => {
                let meta = pack()?;
                if s.view().is_some() {
                    if s.writing_blocked() {
                        return Err("생성을 마친 뒤 이동해 주세요.".into());
                    }
                    s.leave_session();
                }
                self.artwork.set(Default::default());
                self.slots.set(vec![]);
                match action {
                    "room" => s.open_room(meta, room()?.slot_id),
                    "newRoom" => s.new_chat(meta),
                    _ => s.open_pack(meta),
                }
            }
            "greeting" => {
                s.set_room_name(string(&p["name"]).into());
                s.choose_greeting(p["index"].as_u64().map(|n| n as usize));
            }
            "sort" => s.set_sort(decode(p)?),
            "favorite" => s.toggle_favorite(id),
            "organize" => {
                s.set_folder(id, Some(string(&p["folder"]).to_owned()));
                s.set_tags(id, decode(&p["tags"])?);
            }
            "rename" => s.rename_room(&room()?, string(&p["name"])),
            "deleteRoom" => {
                let r = room()?;
                if !r.default {
                    s.delete_room(&r)
                }
            }
            "editPack" => {
                let meta = pack()?;
                let m = s.character_meta(id);
                let edit = CharacterEdit {
                    name: string(&p["name"]).into(),
                    description: string(&p["description"]).into(),
                    creator: p["author"]
                        .as_str()
                        .map(|v| v.trim().to_owned())
                        .or(m.creator)
                        .filter(|v| !v.is_empty()),
                    tags: p["tags"]
                        .as_str()
                        .map(crate::store::library::parse_tags)
                        .unwrap_or(m.tags),
                    folder: p["folder"]
                        .as_str()
                        .map(|v| v.trim().chars().take(60).collect::<String>())
                        .or(m.folder)
                        .filter(|v| !v.is_empty()),
                };
                s.spawn_session(async move {
                    if let Err(e) = s.save_character(&meta, edit).await {
                        self.feedback.set(e)
                    }
                });
            }
            "mode" => s.set_layout(
                Layout {
                    mode: decode(p)?,
                    ..s.layout()
                },
                s.settings().layouts.contains_key(&s.layout_keys().1),
            ),
            "appearance" => s.set_layout(decode(p)?, p["roomOnly"] == true),
            "submit" => {
                if !string(p).trim().is_empty() && !s.writing_blocked() {
                    s.submit_free_text(string(p))
                }
            }
            "choice" => {
                if let Some(c) = s.choice_list().into_iter().find(|c| c.id == id) {
                    s.run_choice(c.id, c.label)
                }
            }
            "cancel" => s.cancel_generation(),
            "undo" => s.undo(),
            "refreshChoices" => s.regenerate_choices(),
            "retry" => s.regenerate(),
            "restart" => s.restart(),
            "continue" => s.dispatch(EngineCommand::ContinueNarration),
            "scene" => s.dispatch(EngineCommand::GroupScene),
            "variant" => s.dispatch(EngineCommand::CycleTurnVariant {
                delta: if p == 1 { 1 } else { -1 },
            }),
            "media" => s.toggle_media(id.parse().ok(), decode(&p["paragraph"])?),
            "backup" => s.export_backup(p.as_str().map(str::to_owned)),
            "pickBackup" => s.pick_backup(),
            "restore" => s.restore_backup(p == true),
            "addAsset" => s.add_asset(),
            "generate" => {
                s.image_prompt.set(string(p).into());
                s.generate_image()
            }
            "cancelImage" => s.cancel_image(),
            "place" => {
                if let Some(a) = s.catalog().assets.iter().find(|a| a.id == id)
                    && let Some(turn) = s.history().last().and_then(|b| b.id)
                {
                    s.place_image(turn, 0, a);
                }
            }
            "slots" => s.spawn_session(async move {
                match s.save_slots(false).await {
                    Ok(slots) => self
                        .slots
                        .set(slots.into_iter().map(|s| s.slot_id).collect()),
                    Err(e) => self.feedback.set(e),
                }
            }),
            "save" | "load" if MANUAL_SLOTS.contains(&id) => {
                let slot = id.to_owned();
                if action == "save" {
                    s.save_to_slot(slot, None, p["overwrite"] == true)
                } else {
                    s.spawn_session(async move { s.load_slot(slot).await });
                }
            }
            "play" => {
                let mut extras = s.settings().extensions;
                extras.play.insert(s.identity().0, decode(p)?);
                s.save_extensions(extras)?;
            }
            "module" => {
                let mut extras = s.settings().extensions;
                let i: usize = decode(&p["index"])?;
                let m = extras.items.get_mut(i).ok_or("모듈을 찾지 못했어요.")?;
                match string(&p["op"]) {
                    "export" => {
                        export(m.package.clone(), self.feedback);
                        return Ok(());
                    }
                    "delete" => {
                        extras.items.remove(i);
                    }
                    "up" if i > 0 => extras.items.swap(i, i - 1),
                    "global" => m.scope = ModuleScope::Global,
                    "story" => m.scope = ModuleScope::Story(s.identity().0),
                    "room" => m.scope = ModuleScope::Room(s.identity().1),
                    "enable" | "disable" => {
                        m.enabled = p["op"] == "enable";
                        m.permission = m.enabled;
                    }
                    _ => return Err("지원하지 않는 모듈 작업".into()),
                }
                s.save_extensions(extras)?;
            }
            "install" => {
                self.pending.set(s.settings().extensions);
                s.install_module(self.pending, self.feedback, p == true);
            }
            "lore" => {
                let mut entries = s.journal().1;
                if let Some(e) = entries.iter_mut().find(|e| e.id == id) {
                    e.enabled = !e.enabled;
                    s.dispatch(EngineCommand::SetLorebookEntries { entries })
                }
            }
            "edit" => s.dispatch(EngineCommand::EditHistoryNarration {
                entry_id: decode(&p["id"])?,
                narration: string(&p["text"]).to_owned(),
            }),
            "profile" => {
                let mut settings = s.settings();
                settings.save_profile(string(p))?;
                s.apply_settings(settings)
            }
            "loadProfile" => {
                let mut settings = s.settings();
                let index: usize = decode(p)?;
                let profile = settings.profiles.get(index).ok_or("프리셋 없음")?.clone();
                settings.load_profile(&profile);
                s.apply_settings(settings)
            }
            "chatgptLogin" => {
                // A new attempt replaces a pending one instead of refusing it.
                if let Some(previous) = self.sign_in_attempt.get_untracked() {
                    previous.cancel();
                }
                let cancel = std::sync::Arc::new(tokio_util::sync::CancellationToken::new());
                self.sign_in_attempt.set(Some(cancel.clone()));
                self.signing_in.set(true);
                let view = self.chatgpt;
                let signing_in = self.signing_in;
                let attempt = self.sign_in_attempt;
                let store = self.store;
                // The store outlives request effects; a later command must not
                // drop the loopback listener.
                s.spawn_session(async move {
                    let outcome = crate::chatgpt::sign_in(view, (*cancel).clone()).await;
                    // A replaced attempt no longer owns the screen or the flag.
                    let live = attempt
                        .get_untracked()
                        .is_some_and(|current| std::sync::Arc::ptr_eq(&current, &cancel));
                    if !live {
                        return;
                    }
                    signing_in.set(false);
                    if outcome == crate::chatgpt::SignInOutcome::Cancelled {
                        // A cancelled attempt leaves the stored connection, if
                        // any, as it was.
                        view.set(crate::chatgpt::current());
                        return;
                    }
                    // The live session must hold the new connection now.
                    let settings = store.settings();
                    store.rebuild_provider(&settings);
                });
            }
            "chatgptCancel" => {
                if let Some(attempt) = self.sign_in_attempt.get_untracked() {
                    attempt.cancel();
                }
            }
            "chatgptLogout" => {
                s.cancel_generation();
                // Clearing the handle makes the stopped attempt non-live: it
                // then returns without writing the screen, whatever sign-out does.
                if let Some(attempt) = self.sign_in_attempt.get_untracked() {
                    attempt.cancel();
                }
                self.sign_in_attempt.set(None);
                self.signing_in.set(false);
                let view = self.chatgpt;
                let store = self.store;
                s.spawn_session(async move {
                    match crate::chatgpt::sign_out().await {
                        Ok(()) => view.set(crate::chatgpt::current()),
                        Err(error) => view.set(crate::chatgpt::Connection {
                            status: crate::chatgpt::Status::Error,
                            error: Some(error),
                            ..Default::default()
                        }),
                    }
                    // Sign-out already retired every token source; rebuilding
                    // fails without credentials and keeps that retired provider.
                    let settings = store.settings();
                    store.rebuild_provider(&settings);
                });
            }
            "models" => {
                let settings = s.settings();
                let engine = p
                    .as_str()
                    .filter(|engine| !engine.is_empty())
                    .unwrap_or(&settings.mode)
                    .to_owned();
                // Numbered before the call, and the previous engine's list
                // cleared: an immediate failure (not signed in) still retires
                // every older request and never shows a stale list.
                self.models_request
                    .set(self.models_request.get_untracked().wrapping_add(1));
                let request = self.models_request.get_untracked();
                self.models.set(Vec::new());
                self.models_engine.set(engine.clone());
                let listing = crate::settings::list_models(&settings, &engine)?;
                let (models, models_engine, feedback, models_request) = (
                    self.models,
                    self.models_engine,
                    self.feedback,
                    self.models_request,
                );
                s.spawn_session(async move {
                    let outcome = listing.await;
                    // Only the newest request may change the list or the notice.
                    if request != models_request.get_untracked() {
                        return;
                    }
                    match outcome {
                        Ok(list) => {
                            models.set(list);
                            models_engine.set(engine);
                        }
                        Err(message) => feedback.set(message),
                    }
                });
            }
            "settings" => {
                let mut old = s.settings();
                let mut raw = json!(old);
                for key in [
                    "mode",
                    "pipeline",
                    "base_url",
                    "model",
                    "auxiliary_model",
                    "auxiliary_url",
                    "chatgpt_model",
                    "antigravity_model",
                    "temperature",
                    "sampling",
                    "images",
                    "models",
                    "manual_images",
                    "hardware_keyboard",
                ] {
                    if let Some(v) = p.get(key) {
                        raw[key] = v.clone();
                    }
                }
                let mut next: Settings = decode(&raw)?;
                next.extensions = old.extensions;
                next.main_key = std::mem::take(&mut old.main_key);
                next.auxiliary_key = old.auxiliary_key;
                next.image_key = old.image_key;
                next.validate_transfer()?;
                s.apply_settings(next);
                let mut next = s.settings();
                for (k, key) in [
                    ("mainKey", &mut next.main_key),
                    ("auxKey", &mut next.auxiliary_key),
                    ("imageKey", &mut next.image_key),
                ] {
                    if let Some(value) = p[k].as_str() {
                        key.0 = value.to_owned();
                    }
                }
                s.apply_settings(next);
                self.feedback.set("설정을 저장했어요.".into());
            }
            _ => return Err("지원하지 않는 요청이에요.".into()),
        }
        Ok(())
    }
}
