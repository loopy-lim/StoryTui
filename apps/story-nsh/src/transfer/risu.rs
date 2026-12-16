mod source;
use super::*;
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use source::Source;
use story_import::{card, library, media, risum};
use story_model::{ActionType, HistoryEntry, ParsedAction, chrono::Utc, uuid::Uuid};
use story_runtime::saves::{autosave_slot, snapshot};

const MAGIC: &[u8] = b"RISUSAVE\0";
const MAX_JSON: usize = 64 * 1024 * 1024;

fn take<'a>(data: &mut &'a [u8], len: usize) -> io::Result<&'a [u8]> {
    let (item, rest) = data
        .split_at_checked(len)
        .ok_or_else(|| invalid("RisuAI 백업이 잘렸거나 지원하지 않는 형식입니다."))?;
    *data = rest;
    Ok(item)
}
fn field<'a>(data: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let len = u32::from_le_bytes(take(data, 4)?.try_into().unwrap());
    take(data, len as usize)
}
fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}
fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn database(data: &[u8]) -> io::Result<Value> {
    let Some(mut input) = data.strip_prefix(MAGIC) else {
        if data.len() > MAX_JSON {
            return Err(too_large());
        }
        return serde_json::from_slice(data).map_err(|_| invalid("현재 RISUSAVE 블록이나 RisuAI 데이터베이스 JSON을 선택하세요. 구형 MessagePack은 지원하지 않아요."));
    };
    let mut remaining = MAX_JSON;
    let mut db = json!({});
    let mut characters = Vec::new();
    let mut chats = BTreeMap::new();
    let mut presets = Vec::new();
    let mut modules = Vec::new();
    let mut blocks = 0;
    while !input.is_empty() {
        blocks += 1;
        if blocks > MAX_FILES {
            return Err(too_large());
        }
        let header = take(&mut input, 3)?;
        take(&mut input, header[2] as usize)?;
        let payload = field(&mut input)?;
        if header[0] == 6 {
            return Err(invalid(
                "원격 참조만 있는 백업입니다. RisuAI에서 전체 로컬 백업을 내보내세요.",
            ));
        }
        if !matches!(header[0], 1..=5 | 7) {
            continue;
        }
        let mut decoded = Vec::new();
        let raw = match header[1] {
            0 => payload,
            1 => {
                GzDecoder::new(payload)
                    .take(remaining as u64 + 1)
                    .read_to_end(&mut decoded)?;
                &decoded
            }
            _ => return Err(invalid("지원하지 않는 RisuAI 압축 방식입니다.")),
        };
        remaining = remaining.checked_sub(raw.len()).ok_or_else(too_large)?;
        if raw.is_empty() && matches!(header[0], 4 | 5) {
            continue;
        }
        let mut value: Value = serde_json::from_slice(raw)?;
        match header[0] {
            1 if value.is_object() => db = value,
            2 | 7 => characters.push(value),
            3 => {
                let key = (text(&value, "chaId"), text(&value, "chatId"));
                if chats.insert(key, value["chat"].take()).is_some() {
                    return Err(invalid("중복된 RisuAI 대화 ID입니다."));
                }
            }
            4 => {
                if let Value::Array(items) = value {
                    presets = items;
                }
            }
            5 => {
                if let Value::Array(items) = value {
                    modules = items;
                }
            }
            _ => return Err(invalid("잘못된 RisuAI 블록입니다.")),
        }
    }
    for character in &mut characters {
        if character["chats"]["__risuSplitChats"] == 1 {
            let mut ordered = Vec::new();
            let owner = text(character, "chaId");
            for id in list(&character["chats"]["ids"]) {
                let key = (owner.clone(), id.as_str().unwrap_or_default().to_owned());
                ordered.push(
                    chats
                        .remove(&key)
                        .ok_or_else(|| invalid("분리 저장된 대화 블록이 누락됐어요."))?,
                );
            }
            character["chats"] = Value::Array(ordered);
        }
    }
    db["characters"] = Value::Array(characters);
    db["botPresets"] = Value::Array(presets);
    db["modules"] = Value::Array(modules);
    Ok(db)
}

fn model_settings(db: &Value, warnings: &mut Vec<String>) -> io::Result<Settings> {
    let mut settings = Settings::default();
    for (index, preset) in std::iter::once(db)
        .chain(list(&db["botPresets"]))
        .enumerate()
    {
        if index >= 32 {
            warnings.push("모델 프리셋은 처음 32개까지 가져왔어요.".into());
            break;
        }
        let mut main = text(preset, "aiModel");
        if main.is_empty() {
            continue;
        }
        if main == "reverse_proxy"
            && let Some(v) = preset["proxyRequestModel"].as_str()
        {
            main = v.into();
        }
        settings.mode = "server".into();
        settings.model = main;
        settings.auxiliary_model = text(preset, "subModel");
        settings.temperature =
            (preset["temperature"].as_f64().unwrap_or(80.0) / 100.).clamp(0., 2.) as f32;
        settings.sampling.top_p = preset["top_p"].as_f64().unwrap_or(0.92).clamp(0., 1.) as f32;
        settings.sampling.max_tokens = preset["maxResponse"]
            .as_u64()
            .unwrap_or(1800)
            .clamp(1, 131072) as u32;
        let name: String = text(preset, "name").chars().take(44).collect();
        let label = if index == 0 {
            "RisuAI · 현재 모델".into()
        } else {
            format!("RisuAI {index} · {name}")
        };
        settings.save_profile(&label).map_err(invalid)?;
    }
    Ok(Settings {
        profiles: settings.profiles,
        ..Default::default()
    })
}

fn media_for(
    out: &mut story_import::ImportOutput,
    character: &Value,
    assets: &mut Source<impl Read + Seek>,
    character_id: &str,
) -> io::Result<()> {
    let mut refs = Vec::new();
    for (kind, key) in [
        ("emotion", "emotionImages"),
        ("x-risu-asset", "additionalAssets"),
    ] {
        for item in list(&character[key]) {
            refs.push((kind, item[0].as_str().unwrap_or("에셋"), item[1].as_str()));
        }
    }
    for item in list(&character["ccAssets"]) {
        refs.push((
            item["type"].as_str().unwrap_or("x-risu-asset"),
            item["name"].as_str().unwrap_or("에셋"),
            item["uri"].as_str(),
        ));
    }
    let mut missing = 0;
    if refs.is_empty() {
        return Ok(());
    }
    let store = story_assets::AssetStore::new(&out.pack_dir)?;
    let mut catalog = store.load()?;
    let items = refs.into_iter().filter_map(|(kind, name, path)| {
        let Some(path) = path.filter(|s| !s.is_empty()) else {
            missing += 1;
            return None;
        };
        match assets.media(path, kind, name) {
            Ok(None) => {
                missing += 1;
                None
            }
            result => result
                .transpose()
                .map(|item| item.map_err(|e| e.to_string())),
        }
    });
    library::append_media(&store, &mut catalog, character_id, &mut out.report, items)
        .map_err(invalid)?;
    if missing > 0 {
        out.report.warn(format!(
            "{}: 미포함 또는 지원하지 않는 에셋 {missing}개",
            text(character, "name")
        ));
    }
    Ok(())
}

fn import_chats(
    pack: &story_model::StoryPack,
    character: &Value,
    saves: &SaveStore,
    report: &mut story_import::report::ImportReport,
    warnings: &mut Vec<String>,
) -> io::Result<()> {
    let active = character["chatPage"].as_u64().unwrap_or(0) as usize;
    let mut first = None;
    let mut selected = None;
    if list(&character["chats"]).len() > MAX_FILES {
        return Err(too_large());
    }
    for (index, chat) in list(&character["chats"]).iter().enumerate() {
        if list(&chat["message"]).is_empty() {
            continue;
        }
        let wrapped = json!({"type":"risuChat", "ver":2, "data":{"message":chat["message"]}});
        let turns = match story_import::chat::parse_chat(&wrapped.to_string(), report) {
            Ok(turns) => turns,
            Err(_) => {
                warnings.push(format!(
                    "{}: 대화 {}번에 복원 가능한 답변이 없어요.",
                    pack.metadata.title,
                    index + 1
                ));
                continue;
            }
        };
        let mut engine = story_core::engine::EngineState::initial(pack);
        for turn in turns {
            engine.game.turn += 1;
            engine.game.history.push(HistoryEntry {
                id: Uuid::new_v4(),
                turn: engine.game.turn,
                scene_id: engine.game.current_scene_id.clone(),
                created_at: Utc::now(),
                narration: turn.narration,
                player_action: turn.player_action.map(|content| ParsedAction {
                    action_type: ActionType::GeneralAction,
                    target: None,
                    intent: None,
                    tone: None,
                    original_text: content.clone(),
                    content,
                    confidence: None,
                }),
                choices: Vec::new(),
                applied_patch: Default::default(),
                generation_id: Uuid::new_v4(),
                narration_source_en: None,
                media: None,
            });
        }
        engine.game.revision = engine.game.turn as u64;
        engine.game.stable_generation_id = engine.game.history.last().map(|e| e.generation_id);
        let name = text(chat, "name");
        let id = format!(
            "risu-{}-{index}",
            &hex_sha256(pack.metadata.story_id.as_bytes())[..24]
        );
        let label = format!("RisuAI · {} · {}", index + 1, name);
        let save = snapshot(&engine, id, Some(label.clone()));
        if index == active {
            selected = Some(save.slot_id.clone());
        }
        first.get_or_insert_with(|| save.slot_id.clone());
        saves.save(save)?;
        report
            .mapped
            .push(format!("{label} · {}턴", engine.game.turn));
    }
    if let Some(id) = selected.or(first) {
        let mut save = saves.load(&id).map_err(io::Error::other)?;
        save.slot_id = autosave_slot(&pack.metadata.story_id);
        saves.save(save)?;
    }
    Ok(())
}

fn expand_cold_storage(db: &mut Value, assets: &mut Source<impl Read + Seek>) -> io::Result<()> {
    let mut remaining = MAX_JSON;
    let mut load = |id: &str| assets.cold(id, &mut remaining);
    let Some(characters) = db.get_mut("characters").and_then(Value::as_array_mut) else {
        return Err(invalid("RisuAI 캐릭터 목록이 없어요."));
    };
    for character in characters {
        if let Some(id) = character["coldstorage"]
            .as_str()
            .filter(|id| !id.is_empty())
        {
            let mut record = load(id)?;
            if !record["character"].is_object()
                || record["character"]["chaId"] != character["chaId"]
            {
                return Err(invalid("콜드 스토리지의 캐릭터 정보가 일치하지 않습니다."));
            }
            *character = record["character"].take();
        }
        if let Some(chats) = character.get_mut("chats").and_then(Value::as_array_mut) {
            for chat in chats {
                if let Some(id) = chat["message"][0]["data"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("\u{ef01}COLDSTORAGE\u{ef01}"))
                {
                    let mut record = load(id)?;
                    chat["message"] = if record.is_array() {
                        record
                    } else if record["message"].is_array() {
                        record["message"].take()
                    } else {
                        return Err(invalid("콜드 스토리지의 대화 내용이 손상됐어요."));
                    };
                }
            }
        }
    }
    Ok(())
}

pub(super) fn convert(
    stage: &Path,
    reader: impl Read + Seek,
    len: u64,
    warnings: &mut Vec<String>,
) -> io::Result<()> {
    let (mut assets, mut db) = Source::open(reader, len)?;
    expand_cold_storage(&mut db, &mut assets)?;
    let characters = db["characters"]
        .as_array()
        .ok_or_else(|| invalid("RisuAI 캐릭터 목록이 없어요."))?;
    let saves = SaveStore::open(&stage.join("saves"))?;
    let mut remaining_files = MAX_FILES;
    let mut remaining_bytes = MAX_BYTES;
    for (index, character) in characters.iter().enumerate() {
        let name = text(character, "name");
        if character["type"] == "group"
            || name.trim().is_empty()
            || character["trashTime"].as_i64().is_some_and(|v| v > 0)
        {
            warnings.push(format!("{name}: 그룹·휴지통 또는 이름 없는 항목 제외"));
            continue;
        }
        let raw = json!({"spec":"chara_card_v2", "spec_version":"2.0", "data":{
            "name":name, "description":text(character,"desc"), "first_mes":text(character,"firstMessage"), "personality":text(character,"personality"), "scenario":text(character,"scenario"), "mes_example":text(character,"exampleMessage"), "alternate_greetings":list(&character["alternateGreetings"]), "creator_notes":text(character,"creatorNotes"),
            "creator":text(character,"creator"),"tags":list(&character["tags"]),
            "extensions":{"risuai":{"customScripts":list(&character["customscript"]),"triggerscript":list(&character["triggerscript"])}}
        }});
        let mut parsed = card::parse_card_json(&raw.to_string()).map_err(invalid)?;
        if parsed.bundled_module.is_some() {
            warnings.push(format!(
                "{name}: 카드 규칙은 꺼진 상태입니다. 진행·모듈에서 직접 설치하세요."
            ));
        }
        let lore: risum::RisuModule =
            serde_json::from_value(json!({"lorebook":list(&character["globalLore"])}))?;
        if !lore.lorebook.is_empty() {
            parsed.risum_book = Some(risum::normalize_risum_lore(&lore).0);
        }
        if let Some(path) = character["image"].as_str().filter(|s| !s.is_empty()) {
            match assets.media(path, "icon", "대표 이미지")? {
                Some(item) if item.mime.starts_with("image/") => {
                    parsed.canonical.avatar = Some(card::AvatarImage {
                        extension: item.file_extension(),
                        bytes: item.bytes,
                    });
                }
                _ => warnings.push(format!(
                    "{name}: 대표 이미지가 없거나 지원하지 않는 형식입니다."
                )),
            }
        }
        let identity = format!(
            "risu:{}",
            character["chaId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{index}:{name}"))
        );
        let mut out = library::import_parsed(&stage.join("stories"), &parsed, identity.as_bytes())
            .map_err(invalid)?;
        let pack = PackLoader::load(&out.pack_dir).map_err(io::Error::other)?;
        if let Some(id) = pack.characters.keys().next() {
            media_for(&mut out, character, &mut assets, &id.0)?;
        }
        import_chats(&pack, character, &saves, &mut out.report, warnings)?;
        out.report.pack_dir = PathBuf::from(&pack.metadata.story_id);
        warnings.extend(out.report.warnings.iter().cloned());
        warnings.extend(
            out.report
                .approximations
                .iter()
                .map(|s| s.replace("module.risum", "RisuAI")),
        );
        out.report
            .write(&out.pack_dir.join("import-report.md"))
            .map_err(invalid)?;
        let folder = format!("stories/{}", pack.metadata.story_id);
        for file in files_under(stage, &folder)? {
            remaining_files = remaining_files.checked_sub(1).ok_or_else(too_large)?;
            remaining_bytes = remaining_bytes
                .checked_sub(fs::metadata(stage.join(file))?.len())
                .ok_or_else(too_large)?;
        }
    }
    for file in files_under(stage, "saves")? {
        remaining_files = remaining_files.checked_sub(1).ok_or_else(too_large)?;
        remaining_bytes = remaining_bytes
            .checked_sub(fs::metadata(stage.join(file))?.len())
            .ok_or_else(too_large)?;
    }
    let mut settings = model_settings(&db, warnings)?;
    let mut bytes_left = 16 * 1024 * 1024usize;
    for (i, m) in list(&db["modules"]).iter().enumerate() {
        use crate::extensions::{Installed, Package, Scope};
        if settings.extensions.items.len() >= 32 {
            warnings.push("모듈은 32개까지만 가져왔어요.".into());
            break;
        }
        let mut raw = json!({});
        for key in [
            "name",
            "id",
            "description",
            "namespace",
            "lorebook",
            "regex",
            "trigger",
            "prompt",
            "customscript",
        ] {
            if let Some(v) = m.get(key) {
                raw[key] = v.clone();
            }
        }
        match Package::parse(serde_json::to_vec(
            &json!({"type":"risuModule","module":raw}),
        )?) {
            Ok(package) if package.bytes.len() <= bytes_left => {
                bytes_left -= package.bytes.len();
                settings.extensions.items.push(Installed {
                    scope: Scope::Global,
                    enabled: false,
                    package,
                    permission: false,
                    note: String::new(),
                });
            }
            _ => warnings.push(format!(
                "{}번 모듈: 형식이나 용량을 확인하세요. 가져오지 않았습니다.",
                i + 1
            )),
        }
    }
    if !settings.extensions.items.is_empty() {
        warnings.push("RisuAI 모듈의 규칙만 비활성 상태로 가져옵니다. 모듈 전용 에셋과 외부 코드는 제외합니다.".into());
    }
    if !settings.profiles.is_empty() || !settings.extensions.items.is_empty() {
        fs::write(stage.join("settings.json"), serde_json::to_vec(&settings)?)?;
    }
    warnings.push("개인 캐릭터·글로벌 로어·대화·포함 에셋과 모델 ID를 변환합니다. API 키·주소·플러그인·대화별 로어와 메모리는 옮기지 않습니다. 외부 코드는 자동 실행하지 않습니다.".into());
    Ok(())
}
