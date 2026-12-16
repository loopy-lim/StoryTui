mod archive;
mod risu;
#[cfg(test)]
mod tests;

use crate::settings::Settings;
pub use archive::export;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read, Seek},
    path::{Path, PathBuf},
};
use story_model::SaveEnvelope;
use story_persistence::{
    PackLoader, SaveStore, checksum::hex_sha256, json_store::validate_slot_id,
};

const MAX_BYTES: u64 = 32 * 1024 * 1024 * 1024;
const MAX_ENTRY: u64 = 256 * 1024 * 1024;
const MAX_FILES: usize = 100_000;
fn too_large() -> io::Error {
    invalid("백업 크기 또는 파일 수 제한을 초과했어요 (32 GiB, 100,000개).")
}
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn ensure_dir(path: &Path) -> io::Result<()> {
    if !path.symlink_metadata()?.is_dir() {
        return Err(invalid(
            "실제 폴더만 사용할 수 있어요. 링크는 허용되지 않습니다.",
        ));
    }
    Ok(())
}

fn read_limited(path: &Path) -> io::Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > MAX_ENTRY {
        return Err(invalid("일반 파일만 백업할 수 있어요 (최대 256 MiB)."));
    }
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(MAX_ENTRY + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > MAX_ENTRY {
        return Err(too_large());
    }
    Ok(data)
}

fn files_under(root: &Path, folder: &str) -> io::Result<Vec<String>> {
    let mut dirs = vec![folder.to_owned()];
    let mut files = Vec::new();
    let mut count = 0;
    while let Some(dir) = dirs.pop() {
        ensure_dir(&root.join(&dir))?;
        for entry in fs::read_dir(root.join(&dir))? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| invalid("UTF-8 파일 이름이 필요합니다."))?;
            if name.starts_with('.') {
                if name == ".DS_Store" || folder == "saves" {
                    continue;
                }
                return Err(invalid(format!(
                    "팩에 숨김 경로가 있어 백업할 수 없습니다: {dir}/{name}"
                )));
            }
            let path = format!("{dir}/{name}");
            count += 1;
            if count > MAX_FILES || path.split('/').count() > 12 {
                return Err(too_large());
            }
            let kind = entry.file_type()?;
            if kind.is_dir() {
                dirs.push(path);
            } else if kind.is_file() && archive::allowed(&path) {
                files.push(path);
            } else {
                return Err(invalid(format!("지원하지 않는 파일 또는 링크: {path}")));
            }
        }
    }
    files.sort();
    Ok(files)
}

fn slot(name: &str) -> Option<(&str, Option<usize>)> {
    let (id, suffix) = name.split_once(".json")?;
    if !validate_slot_id(id) {
        return None;
    }
    Some((
        id,
        match suffix {
            "" => None,
            ".bak" => Some(0),
            ".bak.1" => Some(1),
            ".bak.2" => Some(2),
            _ => return None,
        },
    ))
}
fn load_slot(store: &SaveStore, id: &str, generation: Option<usize>) -> io::Result<SaveEnvelope> {
    let env = match generation {
        Some(n) => store.load_backup(id, n),
        None => store.load(id),
    }
    .map_err(io::Error::other)?;
    if env.slot_id != id {
        return Err(invalid("저장 슬롯 ID가 파일명과 다릅니다."));
    }
    Ok(env)
}

#[derive(Clone, PartialEq)]
pub struct Preview {
    pub title: String,
    pub details: String,
    pub warnings: Vec<String>,
    pub has_settings: bool,
    pub native: bool,
    pub additions: usize,
}

pub struct Plan {
    stage: tempfile::TempDir,
    files: Vec<String>,
    unchanged: Vec<(String, String)>,
    settings: Option<Settings>,
    pub preview: Preview,
}

fn existing(root: &Path, name: &str) -> io::Result<Option<String>> {
    let mut path = root.to_owned();
    for part in name.split('/').take(name.split('/').count() - 1) {
        path.push(part);
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Ok(m) if m.is_dir() => (),
            _ => return Err(invalid("대상 폴더 또는 링크를 확인하세요.")),
        }
    }
    let file = root.join(name);
    match file.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(_) => Ok(Some(hex_sha256(&read_limited(&file)?))),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
fn prepare(root: &Path, bytes: &[u8]) -> io::Result<Plan> {
    prepare_reader(root, io::Cursor::new(bytes))
}

pub fn prepare_path(root: &Path, path: &Path) -> io::Result<Plan> {
    if !path.metadata()?.is_file() {
        return Err(invalid("백업 파일을 선택하세요."));
    }
    prepare_reader(root, io::BufReader::new(fs::File::open(path)?))
}

fn prepare_reader(root: &Path, mut reader: impl Read + Seek) -> io::Result<Plan> {
    let len = reader.seek(io::SeekFrom::End(0))?;
    if len > MAX_BYTES {
        return Err(too_large());
    }
    ensure_dir(root)?;
    let stage = tempfile::tempdir_in(root)?;
    let dir = stage.path();
    fs::create_dir(dir.join("stories"))?;
    let saves = SaveStore::open(&dir.join("saves"))?;
    reader.rewind()?;
    let mut prefix = [0; 4];
    reader.read_exact(&mut prefix)?;
    reader.rewind()?;
    let native = &prefix == b"PK\x03\x04";
    let mut warnings = Vec::new();
    if native {
        archive::unpack(dir, reader)?;
    } else {
        risu::convert(dir, reader, len, &mut warnings)?;
    }
    let settings: Option<Settings> = if dir.join("settings.json").try_exists()? {
        let mut s: Settings = serde_json::from_slice(&read_limited(&dir.join("settings.json"))?)?;
        s.validate_transfer().map_err(invalid)?;
        if s.extensions.items.iter().any(|m| m.enabled) {
            for item in &mut s.extensions.items {
                item.enabled = false;
            }
            warnings
                .push("복원한 모듈은 꺼져 있습니다. 진행·모듈에서 내용을 확인하고 켜세요.".into());
        }
        if s.mode != "builtin" {
            warnings.push(
                "복원 직후에는 오프라인 모드입니다. 서버 주소를 확인한 뒤 직접 연결하세요.".into(),
            );
            s.mode = "builtin".into();
        }
        Some(s)
    } else {
        None
    };
    let mut packs = BTreeMap::new();
    let mut conflicts = BTreeSet::new();
    let mut files = Vec::new();
    let mut unchanged = Vec::new();
    let mut titles = Vec::new();
    let mut assets = 0;
    let mut slots = 0;
    let mut installed = BTreeMap::new();
    if root.join("stories").try_exists()? {
        ensure_dir(&root.join("stories"))?;
        for entry in fs::read_dir(root.join("stories"))? {
            let entry = entry?;
            if entry.file_type()?.is_dir()
                && let Ok(pack) = PackLoader::load(&entry.path())
            {
                installed.insert(pack.metadata.story_id, entry.file_name());
            }
        }
    }
    for entry in fs::read_dir(dir.join("stories"))? {
        let entry = entry?;
        let path = entry.path();
        let pack = PackLoader::load(&path).map_err(io::Error::other)?;
        let id = pack.metadata.story_id.clone();
        if packs.contains_key(&id) {
            return Err(invalid("중복된 이야기 ID입니다."));
        }
        let folder = format!("stories/{}", entry.file_name().to_string_lossy());
        let mut blocked = installed
            .get(&id)
            .is_some_and(|name| name != &entry.file_name());
        let mut additions = Vec::new();
        for file in files_under(dir, &folder)? {
            match existing(root, &file)? {
                None => additions.push(file),
                Some(hash) if hash == hex_sha256(&read_limited(&dir.join(&file))?) => {
                    unchanged.push((file, hash))
                }
                Some(_) => blocked = true,
            }
        }
        if path.join("assets/index.json").exists() {
            let store = story_assets::AssetStore::new(&path)?;
            for asset in store.load()?.assets {
                store.read(&asset.content_hash)?;
                assets += 1;
            }
        }
        if blocked {
            warnings.push(format!(
                "{}: 기존 이야기와 달라 팩과 저장을 건너뜁니다.",
                pack.metadata.title
            ));
            conflicts.insert(id.clone());
        } else {
            files.extend(additions);
        }
        titles.push(pack.metadata.title.clone());
        packs.insert(id, pack);
    }
    for name in files_under(dir, "saves")? {
        let (id, generation) =
            slot(&name[6..]).ok_or_else(|| invalid("잘못된 저장 경로입니다."))?;
        let env = load_slot(&saves, id, generation)?;
        if conflicts.contains(&env.story_id) {
            continue;
        }
        if let Some(pack) = packs.get(&env.story_id) {
            if let Err(reason) = story_runtime::saves::restore(pack, env) {
                warnings.push(format!("{name}: {reason} · 이 저장만 건너뜁니다."));
                continue;
            }
        } else {
            warnings.push(format!("{id}: 연결된 팩이 없는 저장입니다."));
        }
        if generation.is_none() {
            slots += 1;
        }
        match existing(root, &name)? {
            None => files.push(name),
            Some(hash) if hash == hex_sha256(&read_limited(&dir.join(&name))?) => {
                unchanged.push((name, hash))
            }
            Some(_) => warnings.push(format!("{name}: 기존 저장 유지")),
        }
    }
    if packs.is_empty() && slots == 0 && settings.is_none() {
        return Err(invalid("복원할 내용이 없어요."));
    }
    let details = format!(
        "이야기 {}개 · 저장 {}개 · 에셋 {}개 · 프리셋 {}개 · 모듈 {}개\n{}\n새 파일 {}개 · 동일 파일 {}개",
        titles.len(),
        slots,
        assets,
        settings.as_ref().map_or(0, |s| s.profiles.len()),
        settings.as_ref().map_or(0, |s| s.extensions.items.len()),
        titles.join(", "),
        files.len(),
        unchanged.len()
    );
    let preview = Preview {
        title: if native {
            "StoryTUI 백업"
        } else {
            "RisuAI 데이터베이스"
        }
        .into(),
        details,
        warnings,
        has_settings: settings.is_some(),
        native,
        additions: files.len(),
    };
    Ok(Plan {
        stage,
        files,
        unchanged,
        settings,
        preview,
    })
}

impl Plan {
    pub fn commit(
        self,
        root: &Path,
        restore_settings: bool,
        mut current: Settings,
    ) -> io::Result<Option<Settings>> {
        ensure_dir(root)?;
        for (name, hash) in &self.unchanged {
            if existing(root, name)?.as_ref() != Some(hash) {
                return Err(invalid("대상 파일이 변경됐어요. 다시 확인하세요."));
            }
        }
        let mut created = Vec::<PathBuf>::new();
        let mut directories = Vec::<PathBuf>::new();
        let result = (|| {
            for name in &self.files {
                let mut path = root.to_owned();
                for part in Path::new(name).parent().unwrap() {
                    path.push(part);
                    match fs::create_dir(&path) {
                        Ok(()) => directories.push(path.clone()),
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => ensure_dir(&path)?,
                        Err(e) => return Err(e),
                    }
                }
                let target = root.join(name);
                let mut temp = tempfile::NamedTempFile::new_in(&path)?;
                io::copy(
                    &mut fs::File::open(self.stage.path().join(name))?,
                    &mut temp,
                )?;
                temp.as_file().sync_all()?;
                temp.persist_noclobber(&target).map_err(|e| e.error)?;
                created.push(target);
            }
            if restore_settings && let Some(mut settings) = self.settings {
                if !self.preview.native {
                    for profile in settings.profiles {
                        if !current.profiles.iter().any(|p| p.name == profile.name) {
                            current.profiles.push(profile);
                        }
                    }
                    for module in settings.extensions.items {
                        if !current.extensions.items.iter().any(|m| {
                            m.package.module.name == module.package.module.name
                                || (!module.package.module.id.is_empty()
                                    && m.package.module.id == module.package.module.id)
                        }) {
                            current.extensions.items.push(module);
                        }
                    }
                    current.validate_transfer().map_err(invalid)?;
                    settings = current;
                }
                let path = root.join("settings.json");
                existing(root, "settings.json")?;
                story_persistence::atomic_write::atomic_write_json(
                    &path,
                    &serde_json::to_vec_pretty(&settings)?,
                    0,
                )?;
                return Ok(Some(settings));
            }
            Ok(None)
        })();
        if result.is_err() {
            for path in created.into_iter().rev() {
                let _ = fs::remove_file(path);
            }
            for path in directories.into_iter().rev() {
                let _ = fs::remove_dir(path);
            }
        }
        result
    }
}
