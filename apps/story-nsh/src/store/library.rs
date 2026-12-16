//! The character library's own state: how the user organizes the grid
//! (favorites, folders, tags, sort), the character edits, and the chat rooms
//! a character's saves form. A room is one save slot of its pack, so rooms
//! travel with the saves in every backup and transfer, and a session's
//! autosave goes to the room it plays in.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use story_model::chrono::{DateTime, Local, Utc};
use story_persistence::json_store::DEFAULT_BAK_GENERATIONS;
use story_runtime::saves::MANUAL_SLOTS;

use super::*;
use crate::dirs::PackMeta;

pub(crate) mod toml_edit;

/// How the grid is ordered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    /// The most recently played room first.
    #[default]
    Recent,
    /// By title.
    Title,
    /// Newly added characters first.
    Added,
}

impl Sort {
    pub const ALL: [Sort; 3] = [Sort::Recent, Sort::Title, Sort::Added];

    pub fn label(self) -> &'static str {
        match self {
            Self::Recent => "최근 대화순",
            Self::Title => "이름순",
            Self::Added => "최근 추가순",
        }
    }
}

/// What the grid shows besides the search.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Favorites,
    Folder(String),
    Tag(String),
}

/// What the user files a character under. The creator and the tags start as
/// the imported card's, then are the user's own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterMeta {
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub creator: Option<String>,
    #[serde(default)]
    pub added_at: Option<DateTime<Utc>>,
}

/// Named things in use and how many characters carry each.
pub type Counts = Vec<(String, usize)>;

/// The library's organization file (`library.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryIndex {
    #[serde(default)]
    pub characters: BTreeMap<String, CharacterMeta>,
    #[serde(default)]
    pub sort: Sort,
}

/// One chat room on disk: a save slot of the pack other than the manual
/// slots, newest first in a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomMeta {
    pub slot_id: String,
    pub story_id: String,
    pub name: String,
    pub saved_at: DateTime<Utc>,
    pub scene: String,
    /// The pack's autosave slot: the room a fresh game plays in.
    pub default: bool,
}

/// The room a session plays in: where its autosave is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Room {
    pub slot_id: String,
    /// The name written into the save's description; the default room keeps
    /// the engine's turn label instead.
    pub name: Option<String>,
}

impl Room {
    pub fn default_room(story_id: &str) -> Self {
        Self {
            slot_id: saves::autosave_slot(story_id),
            name: None,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Library {
    pub index: Signal<LibraryIndex>,
    pub query: Signal<String>,
    pub filter: Signal<Filter>,
    /// The character (`dir_name`) whose details are open.
    pub details: Signal<Option<String>>,
    /// The rooms on disk, by `story_id`.
    pub rooms: Signal<BTreeMap<String, Vec<RoomMeta>>>,
    /// The greeting prompt also names a new room.
    pub new_room: Signal<bool>,
    pub room_name: Signal<String>,
    /// The edit form is open over the details.
    pub editing: Signal<bool>,
}

/// What opening a character does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Open {
    /// Continue the room played last.
    Continue,
    /// Continue the given room.
    Room(String),
    /// A new room, named in the greeting prompt.
    NewRoom,
}

/// A character edit: the card's name and description (written into the
/// pack) and the library's creator, tags and folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CharacterEdit {
    pub name: String,
    pub description: String,
    pub creator: Option<String>,
    pub tags: Vec<String>,
    pub folder: Option<String>,
}

fn load_index() -> LibraryIndex {
    std::fs::read(crate::dirs::library_index_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_index(index: &LibraryIndex) -> Result<(), String> {
    let path = crate::dirs::library_index_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("서재 폴더를 만들지 못했습니다: {e}"))?;
    }
    let bytes = serde_json::to_string_pretty(index).map_err(|e| e.to_string())?;
    story_persistence::atomic_write_json(&path, bytes.as_bytes(), 0)
        .map_err(|e| format!("서재 정리 내용을 저장하지 못했습니다: {e}"))
}

/// The room's name in a list: the default room's fixed one, else the save's
/// description, else its slot id.
fn room_name(slot: &SlotMeta, default: bool) -> String {
    if default {
        return "기본 대화".to_owned();
    }
    slot.description
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| slot.slot_id.clone())
}

/// The chat rooms of `story_id` on disk: its saves other than the manual
/// slots, the most recently saved first.
pub fn rooms_of(saves: &SaveStore, story_id: &str) -> Vec<RoomMeta> {
    let autosave = saves::autosave_slot(story_id);
    let mut rooms: Vec<RoomMeta> = saves
        .list_slots()
        .into_iter()
        .filter(|slot| {
            slot.story_id == story_id
                && !MANUAL_SLOTS.contains(&slot.slot_id.as_str())
                && slot.slot_id != AUTOSAVE_SLOT
        })
        .map(|slot| {
            let default = slot.slot_id == autosave;
            RoomMeta {
                name: room_name(&slot, default),
                slot_id: slot.slot_id,
                story_id: slot.story_id,
                saved_at: slot.saved_at,
                scene: slot.scene_label,
                default,
            }
        })
        .collect();
    rooms.sort_by(|a, b| {
        b.saved_at
            .cmp(&a.saved_at)
            .then_with(|| a.slot_id.cmp(&b.slot_id))
    });
    rooms
}

pub(super) fn scan_rooms() -> BTreeMap<String, Vec<RoomMeta>> {
    let Ok(saves) = SaveStore::open(&crate::dirs::saves_dir()) else {
        return BTreeMap::new();
    };
    let mut rooms: BTreeMap<String, Vec<RoomMeta>> = BTreeMap::new();
    for slot in saves.list_slots() {
        if MANUAL_SLOTS.contains(&slot.slot_id.as_str()) || slot.slot_id == AUTOSAVE_SLOT {
            continue;
        }
        let default = slot.slot_id == saves::autosave_slot(&slot.story_id);
        rooms
            .entry(slot.story_id.clone())
            .or_default()
            .push(RoomMeta {
                name: room_name(&slot, default),
                slot_id: slot.slot_id,
                story_id: slot.story_id,
                saved_at: slot.saved_at,
                scene: slot.scene_label,
                default,
            });
    }
    for list in rooms.values_mut() {
        list.sort_by_key(|room| std::cmp::Reverse(room.saved_at));
    }
    rooms
}

type Resumed = Result<Option<(EngineState, Room)>, String>;

/// Where continuing a character picks up: its most recent room, a named one
/// loaded on its own and the default room through the autosave (with the
/// old global autosave as its fallback).
fn resume_latest(saves: &SaveStore, pack: &StoryPack) -> Resumed {
    match rooms_of(saves, &pack.metadata.story_id).first() {
        Some(room) if !room.default => resume_room(saves, pack, &room.slot_id).map(Some),
        _ => saves::resume(saves, pack).map(|engine| {
            engine.map(|engine| (engine, Room::default_room(&pack.metadata.story_id)))
        }),
    }
}

fn resume_room(
    saves: &SaveStore,
    pack: &StoryPack,
    slot_id: &str,
) -> Result<(EngineState, Room), String> {
    let envelope = saves.load(slot_id).map_err(|error| error.to_string())?;
    let room = Room {
        slot_id: slot_id.to_owned(),
        name: envelope
            .description
            .clone()
            .filter(|name| !name.trim().is_empty()),
    };
    saves::restore(pack, envelope).map(|engine| (engine, room))
}

/// The latest backup of a room's slot that still restores.
pub(super) fn recover_room(
    saves: &SaveStore,
    pack: &StoryPack,
    slot_id: &str,
) -> Result<EngineState, String> {
    (0..DEFAULT_BAK_GENERATIONS)
        .find_map(|generation| {
            let envelope = saves.load_backup(slot_id, generation).ok()?;
            (envelope.slot_id == slot_id)
                .then(|| saves::restore(pack, envelope))
                .and_then(Result::ok)
        })
        .ok_or_else(|| "이 대화 방에서 복구할 수 있는 백업이 없어요.".to_owned())
}

/// The alternate greeting a resumed room opened with, so its first scene
/// reads the same as it did.
fn opening_of(pack: &StoryPack, engine: &EngineState) -> Option<String> {
    let narration = engine.game.history.first()?.narration.trim();
    (narration != pack.opening_md.trim()).then(|| {
        story_runtime::greetings::alternatives(pack)
            .into_iter()
            .find(|greeting| greeting.trim() == narration)
    })?
}

/// A save's time as the room lists show it.
pub fn relative_time(at: DateTime<Utc>) -> String {
    let minutes = Utc::now().signed_duration_since(at).num_minutes().max(0);
    match minutes {
        0 => "방금 전".to_owned(),
        1..=59 => format!("{minutes}분 전"),
        60..=1439 => format!("{}시간 전", minutes / 60),
        1440..=2879 => "어제".to_owned(),
        2880..=10079 => format!("{}일 전", minutes / 1440),
        _ => at.with_timezone(&Local).format("%m.%d").to_string(),
    }
}

/// The description a character shows (tracked through the scanned packs).
pub fn description_of(meta: &PackMeta) -> String {
    meta.description.clone().unwrap_or_default()
}

impl Store {
    pub(super) fn new_library() -> Library {
        Library {
            index: signal(load_index()),
            query: signal(String::new()),
            filter: signal(Filter::All),
            details: signal(None),
            rooms: signal(BTreeMap::new()),
            new_room: signal(false),
            room_name: signal(String::new()),
            editing: signal(false),
        }
    }

    /// Whether the greeting prompt is up: a fresh game with alternate
    /// greetings, or a new chat naming its room.
    pub fn greeting_prompt(&self) -> bool {
        !self.greetings.get().is_empty() || self.library.new_room.get()
    }

    /// Whether the character edit form is open (tracked where it is read).
    pub fn editing_character(&self) -> bool {
        self.library.editing.get()
    }

    pub fn edit_character(&self, open: bool) {
        self.library.editing.set(open);
    }

    // -- organization ------------------------------------------------------

    /// The library index (tracked where it is read).
    pub fn library_index(&self) -> LibraryIndex {
        self.library.index.get()
    }

    /// How the user filed a character (tracked where it is read).
    pub fn character_meta(&self, dir_name: &str) -> CharacterMeta {
        self.library
            .index
            .get()
            .characters
            .get(dir_name)
            .cloned()
            .unwrap_or_default()
    }

    pub fn pack_of(&self, dir_name: &str) -> Option<PackMeta> {
        self.packs
            .get_untracked()
            .into_iter()
            .find(|meta| meta.dir_name == dir_name)
    }

    pub fn query(&self) -> String {
        self.library.query.get()
    }

    pub fn filter(&self) -> Filter {
        self.library.filter.get()
    }

    /// The character whose details are open (tracked where it is read).
    pub fn details(&self) -> Option<String> {
        self.library.details.get()
    }

    pub fn set_query(&self, query: String) {
        self.library.query.set(query);
    }

    pub fn set_filter(&self, filter: Filter) {
        self.library.filter.set(filter);
    }

    pub fn set_sort(&self, sort: Sort) {
        self.update_index(|index| index.sort = sort);
    }

    pub fn show_details(&self, dir_name: Option<String>) {
        self.library.details.set(dir_name);
    }

    pub fn set_favorite(&self, dir_name: &str, favorite: bool) {
        let dir_name = dir_name.to_owned();
        self.update_index(|index| {
            index
                .characters
                .entry(dir_name.clone())
                .or_default()
                .favorite = favorite;
        });
    }

    pub fn toggle_favorite(&self, dir_name: &str) {
        let favorite = !self.character_meta(dir_name).favorite;
        self.update_index(|index| {
            index
                .characters
                .entry(dir_name.to_owned())
                .or_default()
                .favorite = favorite;
        });
    }

    pub fn set_folder(&self, dir_name: &str, folder: Option<String>) {
        let folder = folder
            .map(|f| f.trim().to_owned())
            .filter(|f| !f.is_empty());
        let dir_name = dir_name.to_owned();
        self.update_index(|index| {
            index.characters.entry(dir_name.clone()).or_default().folder = folder;
        });
    }

    pub fn set_tags(&self, dir_name: &str, tags: Vec<String>) {
        let tags = clean_tags(tags);
        let dir_name = dir_name.to_owned();
        self.update_index(|index| {
            index.characters.entry(dir_name.clone()).or_default().tags = tags;
        });
    }

    /// Every folder and tag in use with how many characters carry it, for
    /// the filter chips.
    pub fn folders_and_tags(&self) -> (Counts, Counts) {
        let mut folders = BTreeMap::new();
        let mut tags = BTreeMap::new();
        for meta in self.library.index.get().characters.values() {
            if let Some(folder) = &meta.folder {
                *folders.entry(folder.clone()).or_insert(0usize) += 1;
            }
            for tag in &meta.tags {
                *tags.entry(tag.clone()).or_insert(0usize) += 1;
            }
        }
        (folders.into_iter().collect(), tags.into_iter().collect())
    }

    /// The characters the grid shows: the search, the filter and the sort
    /// applied (tracked where it is read).
    pub fn visible_packs(&self) -> Vec<PackMeta> {
        let packs = self.packs();
        let index = self.library.index.get();
        let query = self.library.query.get().trim().to_lowercase();
        let filter = self.library.filter.get();
        let rooms = self.library.rooms.get();
        let room_time = |meta: &PackMeta| {
            rooms
                .get(&meta.story_id)
                .and_then(|list| list.first())
                .map(|room| room.saved_at)
        };
        let matches = |meta: &PackMeta| {
            let character = index
                .characters
                .get(&meta.dir_name)
                .cloned()
                .unwrap_or_default();
            let keep = match &filter {
                Filter::All => true,
                Filter::Favorites => character.favorite,
                Filter::Folder(folder) => character.folder.as_deref() == Some(folder.as_str()),
                Filter::Tag(tag) => character.tags.iter().any(|t| t == tag),
            };
            keep && (query.is_empty() || {
                let card = meta.card.clone().unwrap_or_default();
                [
                    Some(meta.title.clone()),
                    card.creator,
                    character.folder,
                    character.creator,
                    Some(meta.genres.join(" ")),
                    meta.description.clone(),
                ]
                .into_iter()
                .flatten()
                .chain(character.tags)
                .chain(card.tags)
                .any(|field| field.to_lowercase().contains(&query))
            })
        };
        let added = |meta: &PackMeta| {
            index
                .characters
                .get(&meta.dir_name)
                .and_then(|character| character.added_at)
                .unwrap_or(DateTime::<Utc>::MIN_UTC)
        };
        let mut packs: Vec<PackMeta> = packs.into_iter().filter(matches).collect();
        match index.sort {
            Sort::Recent => packs.sort_by(|a, b| {
                room_time(b)
                    .cmp(&room_time(a))
                    .then_with(|| a.title.cmp(&b.title))
            }),
            Sort::Title => packs.sort_by(|a, b| a.title.cmp(&b.title)),
            Sort::Added => packs.sort_by_key(|meta| std::cmp::Reverse(added(meta))),
        }
        packs
    }

    fn update_index(&self, change: impl FnOnce(&mut LibraryIndex)) {
        self.library.index.update(change);
        let index = self.library.index.get_untracked();
        let write = self
            .io
            .with(|queue| queue.submit(move || write_index(&index)));
        self.spawn_session(async move {
            if let Err(error) = write.await {
                tracing::warn!(%error, "library index save failed");
            }
        });
    }

    /// File the scanned characters the index has not seen: their creator and
    /// tags start as their card's, and their adding is dated.
    pub(super) fn seed_library(&self, packs: &[PackMeta]) {
        let now = Utc::now();
        let mut fresh = Vec::new();
        for meta in packs {
            if !self
                .library
                .index
                .get_untracked()
                .characters
                .contains_key(&meta.dir_name)
            {
                let card = meta.card.clone().unwrap_or_default();
                fresh.push((
                    meta.dir_name.clone(),
                    CharacterMeta {
                        favorite: false,
                        folder: None,
                        tags: card.tags,
                        creator: card.creator,
                        added_at: Some(now),
                    },
                ));
            }
        }
        if fresh.is_empty() {
            return;
        }
        self.update_index(|index| index.characters.extend(fresh));
    }

    // -- rooms ---------------------------------------------------------------

    /// The rooms of a character on disk, the latest first (tracked where read).
    pub fn rooms(&self, story_id: &str) -> Vec<RoomMeta> {
        self.library
            .rooms
            .get()
            .get(story_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Re-read the saves directory's rooms, after any save still queued.
    pub fn refresh_rooms(&self) {
        let store = *self;
        let scan = self.io.with(|queue| queue.submit(move || Ok(scan_rooms())));
        self.spawn_session(async move {
            store.library.rooms.set(scan.await.unwrap_or_default());
        });
    }

    /// Open a character and continue the room played last.
    pub fn open_pack(&self, meta: PackMeta) {
        self.open_with(meta, Open::Continue);
    }

    /// Continue one room of a character.
    pub fn open_room(&self, meta: PackMeta, slot_id: String) {
        self.open_with(meta, Open::Room(slot_id));
    }

    /// Start a new, named room of a character: the greeting prompt names it.
    pub fn new_chat(&self, meta: PackMeta) {
        let number = self.rooms(&meta.story_id).len() + 1;
        self.library.room_name.set(format!("대화 {number}"));
        self.open_with(meta, Open::NewRoom);
    }

    pub fn set_room_name(&self, name: String) {
        self.library.room_name.set(name);
    }

    fn open_with(&self, meta: PackMeta, open: Open) {
        if self.opening.get_untracked() {
            return;
        }
        self.opening.set(true);
        self.notice.set(None);
        let store = *self;
        let root = crate::dirs::saves_dir();
        let prompt_mode = open.clone();
        let load = self.io.with(|queue| {
            queue.submit(move || {
                let pack = Arc::new(PackLoader::load(&meta.path).map_err(|e| e.to_string())?);
                let saves = SaveStore::open(&root).map_err(|e| e.to_string())?;
                let assets = AssetStore::new(&meta.path)
                    .map_err(|e| e.to_string())
                    .and_then(|store| {
                        store
                            .load()
                            .map(|index| (store, index))
                            .map_err(|e| e.to_string())
                    });
                let resumed = match &open {
                    Open::Continue => resume_latest(&saves, &pack),
                    Open::Room(slot_id) => resume_room(&saves, &pack, slot_id).map(Some),
                    Open::NewRoom => Ok(None),
                };
                // A room picked by name must load: starting fresh in its
                // place would write over a save that may still be recovered.
                let resumed = match &open {
                    Open::Room(_) => Ok(resumed?),
                    _ => resumed,
                };
                let greetings = if matches!(resumed, Ok(None)) {
                    story_runtime::greetings::alternatives(&pack)
                } else {
                    vec![]
                };
                Ok((pack, saves, resumed, assets, greetings))
            })
        });
        self.spawn_session(async move {
            let result = match load.await {
                Ok((mut pack, saves, resumed, assets, greetings)) => {
                    let prompt = matches!(resumed, Ok(None))
                        && (matches!(prompt_mode, Open::NewRoom) || !greetings.is_empty());
                    if prompt {
                        let (reply, choice) = tokio::sync::oneshot::channel();
                        store.greeting_reply.with(|slot| *slot = Some(reply));
                        store
                            .library
                            .new_room
                            .set(matches!(prompt_mode, Open::NewRoom));
                        store.greetings.set(
                            greetings
                                .iter()
                                .map(|s| story_runtime::greetings::label(s))
                                .collect(),
                        );
                        match choice.await.ok().flatten() {
                            Some(0) => {}
                            Some(index) if index <= greetings.len() => {
                                Arc::make_mut(&mut pack).opening_md = greetings[index - 1].clone()
                            }
                            _ => {
                                store.opening.set(false);
                                return;
                            }
                        }
                    }
                    if let Ok(Some((engine, _))) = &resumed
                        && let Some(greeting) = opening_of(&pack, engine)
                    {
                        Arc::make_mut(&mut pack).opening_md = greeting;
                    }
                    let story_id = pack.metadata.story_id.clone();
                    let room = match (&resumed, &prompt_mode) {
                        (Ok(Some((_, room))), _) => Some(room.clone()),
                        (_, Open::NewRoom) => {
                            let name = store.library.room_name.get_untracked();
                            let name = name.trim();
                            Some(Room {
                                slot_id: format!("room-{}", Uuid::new_v4().simple()),
                                name: Some(if name.is_empty() {
                                    "새 대화".to_owned()
                                } else {
                                    name.to_owned()
                                }),
                            })
                        }
                        _ => Some(Room::default_room(&story_id)),
                    };
                    store.start_session(
                        pack,
                        saves,
                        resumed.map(|resumed| resumed.map(|(engine, _)| engine)),
                        assets,
                        room,
                    )
                }
                Err(message) => Err(message),
            };
            if let Err(message) = result {
                tracing::warn!(%message, "pack open failed");
                store.notice.set(Some(DomainErrorView {
                    code: "pack_open_failed".to_string(),
                    title_ko: "이야기를 열지 못했어요".to_string(),
                    message_ko: message,
                    recoverable: true,
                }));
            }
            store.opening.set(false);
        });
    }

    pub fn choose_greeting(&self, choice: Option<usize>) {
        self.greetings.set(Vec::new());
        self.library.new_room.set(false);
        if let Some(reply) = self.greeting_reply.with(Option::take) {
            let _ = reply.send(choice);
        }
    }

    /// Write a new name into a named room's save.
    pub fn rename_room(&self, room: &RoomMeta, name: &str) {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 60 || room.default {
            return;
        }
        let slot_id = room.slot_id.clone();
        let name = name.to_owned();
        let job = self.io.with(|queue| {
            queue.submit(move || {
                let saves =
                    SaveStore::open(&crate::dirs::saves_dir()).map_err(|e| e.to_string())?;
                let mut envelope = saves.load(&slot_id).map_err(|e| e.to_string())?;
                envelope.description = Some(name);
                saves.save(envelope).map_err(|e| e.to_string())
            })
        });
        self.room_job(job, "대화 방 이름을 바꾸지 못했어요");
    }

    /// Delete a room's save file (its backups age out on their own).
    pub fn delete_room(&self, room: &RoomMeta) {
        let slot_id = room.slot_id.clone();
        let job = self.io.with(|queue| {
            queue.submit(move || {
                SaveStore::open(&crate::dirs::saves_dir())
                    .and_then(|saves| saves.delete(&slot_id))
                    .map_err(|e| e.to_string())
            })
        });
        self.room_job(job, "대화 방을 지우지 못했어요");
    }

    fn room_job(
        &self,
        job: impl Future<Output = Result<(), String>> + 'static,
        title: &'static str,
    ) {
        let store = *self;
        self.spawn_session(async move {
            if let Err(message) = job.await {
                tracing::warn!(%message, "room change failed");
                store.notice.set(Some(DomainErrorView {
                    code: "room_change_failed".into(),
                    title_ko: title.into(),
                    message_ko: message,
                    recoverable: true,
                }));
            }
            store.refresh_rooms();
        });
    }

    /// Whether the session plays in a named room rather than the default one.
    pub(super) fn session_room(&self) -> Option<Room> {
        self.session.with(|slot| {
            slot.as_ref()
                .and_then(|session| session.room.clone())
                .filter(|room| room.name.is_some())
        })
    }

    // -- character edit -----------------------------------------------------

    /// Apply a character edit: the name and description go into the pack's
    /// files (verified by loading the pack, rolled back when that fails),
    /// the creator, tags and folder into the library index.
    pub async fn save_character(&self, meta: &PackMeta, edit: CharacterEdit) -> Result<(), String> {
        let root = meta.path.clone();
        let name = edit.name.trim().to_owned();
        let description = edit.description.trim().to_owned();
        if name.is_empty() || name.chars().count() > 120 {
            return Err("이름을 1~120자로 입력하세요.".into());
        }
        if description.chars().count() > 20_000 {
            return Err("설명은 2만 자 이내로 입력하세요.".into());
        }
        self.io
            .with(|queue| queue.submit(move || edit_pack(&root, &name, &description)))
            .await?;
        self.update_index(|index| {
            if let Some(character) = index.characters.get_mut(&meta.dir_name) {
                character.creator = edit.creator;
                character.tags = clean_tags(edit.tags);
                character.folder = edit.folder;
            }
        });
        self.refresh_packs();
        Ok(())
    }
}

/// Tags as stored: trimmed, non-empty, unique, and at most 32 of 40 chars.
pub fn clean_tags(tags: Vec<String>) -> Vec<String> {
    let mut clean: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.trim().chars().take(40).collect::<String>();
        if !tag.is_empty() && !clean.contains(&tag) && clean.len() < 32 {
            clean.push(tag);
        }
    }
    clean
}

/// Split a comma-separated tag field.
pub fn parse_tags(text: &str) -> Vec<String> {
    text.split([',', '，']).map(str::to_owned).collect()
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{} 읽기 실패: {e}", path.display()))
}

/// Rewrite the pack's title and its first character's name (an imported
/// card) and description, keeping the card's source copy in step, and load
/// the pack to make sure of the result.
fn edit_pack(root: &Path, name: &str, description: &str) -> Result<(), String> {
    let story_path = root.join("story.toml");
    let characters_path = root.join("characters.toml");
    let card_path = root.join("sources").join("card.json");
    let story = read(&story_path)?;
    let characters = read(&characters_path).ok();
    let card = std::fs::read(&card_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let imported = card.is_some();

    let next_story = toml_edit::set_string(&story, None, "title", name);
    let next_characters = characters
        .as_deref()
        .map(|text| toml_edit::set_string(text, Some("characters"), "description_md", description))
        .map(|text| {
            if imported {
                toml_edit::set_string(&text, Some("characters"), "name", name)
            } else {
                text
            }
        });
    let next_card = card.clone().map(|mut json| {
        let data = if let Some(data) = json.get_mut("data") {
            data
        } else {
            &mut json
        };
        data["name"] = serde_json::json!(name);
        data["description"] = serde_json::json!(description);
        serde_json::to_string_pretty(&json).map_err(|e| e.to_string())
    });

    let write = |path: &Path, text: &str| {
        story_persistence::atomic_write_json(path, text.as_bytes(), 0)
            .map_err(|e| format!("{} 쓰기 실패: {e}", path.display()))
    };
    let mut rollback = Vec::new();
    let result = (|| {
        write(&story_path, &next_story)?;
        rollback.push((story_path.clone(), story.clone()));
        if let Some(text) = &next_characters {
            write(&characters_path, text)?;
            rollback.push((
                characters_path.clone(),
                characters.clone().unwrap_or_default(),
            ));
        }
        if let Some(Ok(text)) = &next_card {
            write(&card_path, text)?;
        }
        let loaded = PackLoader::load(root);
        let title_ok = loaded
            .as_ref()
            .is_ok_and(|pack| pack.metadata.title == name);
        let description_ok = characters.is_none()
            || loaded.as_ref().is_ok_and(|pack| {
                pack.characters
                    .values()
                    .any(|character| character.description_md.as_deref() == Some(description))
            });
        if !title_ok || !description_ok {
            return Err(format!(
                "편집한 팩을 다시 읽지 못했어요. 원래대로 두었어요: {}",
                loaded
                    .as_ref()
                    .err()
                    .map(|error| error.to_string())
                    .unwrap_or_default()
            ));
        }
        Ok(())
    })();
    if result.is_err() {
        for (path, text) in rollback {
            let _ = std::fs::write(&path, text);
        }
        let _ = card.as_ref().map(|json| {
            serde_json::to_string_pretty(json).map(|text| std::fs::write(&card_path, text))
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, thread};

    #[test]
    fn a_room_is_a_pack_save_other_than_a_manual_slot() {
        let root = tempfile::tempdir().unwrap();
        let saves = SaveStore::open(root.path()).unwrap();
        let pack = story_persistence::PackLoader::load(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stories/rainy-reunion"),
        )
        .unwrap();
        let id = &pack.metadata.story_id;
        let an_hour_ago = Utc::now() - story_model::chrono::Duration::hours(1);
        let mut older =
            saves::snapshot(&EngineState::initial(&pack), saves::autosave_slot(id), None);
        older.saved_at = an_hour_ago;
        saves.save(older).unwrap();
        let mut engine = EngineState::initial(&pack);
        engine.game.turn = 3;
        // Written twice, so a backup generation exists to recover from.
        for _ in 0..2 {
            saves
                .save(saves::snapshot(
                    &engine,
                    "room-abc".into(),
                    Some("숲".into()),
                ))
                .unwrap();
        }
        saves
            .save(saves::snapshot(&engine, "slot-1".into(), None))
            .unwrap();
        let rooms = rooms_of(&saves, id);
        assert_eq!(rooms.len(), 2, "{rooms:?}");
        assert_eq!(rooms[0].name, "숲");
        assert!(!rooms[0].default);
        assert!(rooms[1].default);
        assert_eq!(rooms[1].name, "기본 대화");
        let (resumed, room) = resume_room(&saves, &pack, "room-abc").unwrap();
        assert_eq!(resumed.game.turn, 3);
        assert_eq!(room.name.as_deref(), Some("숲"));
        let (latest, latest_room) = resume_latest(&saves, &pack).unwrap().unwrap();
        assert_eq!(latest.game.turn, 3);
        assert_eq!(latest_room.slot_id, "room-abc");
        assert_eq!(
            recover_room(&saves, &pack, "room-abc").unwrap().game.turn,
            3
        );
        assert!(recover_room(&saves, &pack, "room-none").is_err());
        saves.delete("room-abc").unwrap();
        let (latest, latest_room) = resume_latest(&saves, &pack).unwrap().unwrap();
        assert_eq!(latest.game.turn, 0);
        assert!(latest_room.slot_id == saves::autosave_slot(id));
        assert_eq!(relative_time(an_hour_ago), "1시간 전");
    }

    #[test]
    fn a_named_room_travels_with_a_backup_beside_the_autosave() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let source = tempfile::tempdir().unwrap();
        let pack_dir = source.path().join("stories/rainy-reunion");
        fs::create_dir_all(&pack_dir).unwrap();
        copy_dir(&workspace.join("stories/rainy-reunion"), &pack_dir);
        let pack = PackLoader::load(&pack_dir).unwrap();
        let saves = SaveStore::open(&source.path().join("saves")).unwrap();
        let mut engine = EngineState::initial(&pack);
        engine.game.turn = 4;
        saves
            .save(saves::snapshot(
                &engine,
                saves::autosave_slot("rainy-reunion"),
                None,
            ))
            .unwrap();
        thread::sleep(std::time::Duration::from_millis(5));
        saves
            .save(saves::snapshot(
                &engine,
                "room-abc".into(),
                Some("숲".into()),
            ))
            .unwrap();
        let settings = crate::settings::Settings::default();
        let zip = source.path().join("story.zip");
        crate::transfer::export(source.path(), &settings, Some("rainy-reunion"), &zip).unwrap();
        let target = tempfile::tempdir().unwrap();
        let plan = crate::transfer::prepare_path(target.path(), &zip).unwrap();
        plan.commit(target.path(), false, settings).unwrap();
        let saves = SaveStore::open(&target.path().join("saves")).unwrap();
        let rooms = rooms_of(&saves, "rainy-reunion");
        assert_eq!(rooms.len(), 2, "{rooms:?}");
        assert_eq!(rooms[0].name, "숲");
        assert!(!rooms[0].default);
        let (resumed, _) = resume_room(&saves, &pack, "room-abc").unwrap();
        assert_eq!(resumed.game.turn, 4);
    }

    fn copy_dir(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap().flatten() {
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), target).unwrap();
            }
        }
    }
}
