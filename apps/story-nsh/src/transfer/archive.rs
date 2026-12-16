use super::*;
use serde::{Deserialize, Serialize};
use std::io::Write;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const MANIFEST: &str = "storytui-backup.json";
const MAX_MANIFEST: u64 = 32 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u32,
    files: BTreeMap<String, String>,
}

pub(super) fn allowed(name: &str) -> bool {
    if name.len() > 768 || name.contains(['\\', ':']) || name.chars().any(char::is_control) {
        return false;
    }
    let parts: Vec<_> = name.split('/').collect();
    if parts.len() > 12
        || parts
            .iter()
            .any(|s| s.is_empty() || s.starts_with('.') || s.ends_with([' ', '.']) || s.len() > 240)
    {
        return false;
    }
    match parts.as_slice() {
        ["settings.json"] => true,
        ["saves", file] => slot(file).is_some(),
        ["stories", _, "assets", "index.json.bak"] => true,
        ["stories", _, "assets", "objects", hash] => {
            hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit())
        }
        ["stories", _, .., file] => file.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "toml"
                    | "md"
                    | "txt"
                    | "json"
                    | "png"
                    | "jpg"
                    | "jpeg"
                    | "webp"
                    | "gif"
                    | "avif"
                    | "bmp"
                    | "ogg"
                    | "mp3"
                    | "wav"
                    | "mp4"
                    | "webm"
                    | "flac"
                    | "m4a"
                    | "risum"
            )
        }),
        _ => false,
    }
}

pub fn export(
    root: &Path,
    settings: &Settings,
    selected: Option<&str>,
    destination: &Path,
) -> io::Result<usize> {
    let parent = destination
        .parent()
        .ok_or_else(|| invalid("백업 경로를 확인하세요."))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let mut archive = ZipWriter::new(temp.as_file_mut());
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut manifest = Manifest {
        version: 1,
        files: BTreeMap::new(),
    };
    let mut remaining = MAX_BYTES;
    let mut add = |name: &str, bytes: &[u8]| -> io::Result<()> {
        if !allowed(name) || manifest.files.len() >= MAX_FILES {
            return Err(invalid(format!(
                "백업할 수 없는 파일 또는 개수 제한 초과: {name}"
            )));
        }
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .ok_or_else(too_large)?;
        let method = if name.contains("/assets/objects/") || name.contains("/images/") {
            zip::CompressionMethod::Stored
        } else {
            zip::CompressionMethod::Deflated
        };
        archive.start_file(name, options.compression_method(method))?;
        archive.write_all(bytes)?;
        manifest.files.insert(name.into(), hex_sha256(bytes));
        Ok(())
    };
    let mut ids = BTreeSet::new();
    let stories = root.join("stories");
    ensure_dir(&stories)?;
    for entry in fs::read_dir(&stories)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| invalid("UTF-8 파일 이름이 필요합니다."))?;
        if name.starts_with('.') || selected.is_some_and(|id| id != name) {
            continue;
        }
        if entry.file_type()?.is_symlink() {
            return Err(invalid("이야기 폴더의 심볼릭 링크는 백업할 수 없어요."));
        }
        if !entry.file_type()?.is_dir() || !entry.path().join("story.toml").exists() {
            continue;
        }
        let files = files_under(root, &format!("stories/{name}"))?;
        let pack = PackLoader::load(&entry.path()).map_err(io::Error::other)?;
        if entry.path().join("assets/index.json").exists() {
            let store = story_assets::AssetStore::new(&entry.path())?;
            for asset in store.load()?.assets {
                store.read(&asset.content_hash)?;
            }
        }
        if !ids.insert(pack.metadata.story_id) {
            return Err(invalid("중복된 이야기 ID가 있습니다."));
        }
        for file in files {
            add(&file, &read_limited(&root.join(&file))?)?;
        }
    }
    if selected.is_some() && ids.is_empty() {
        return Err(invalid("선택한 이야기가 사라졌어요."));
    }
    if root.join("saves").try_exists()? {
        ensure_dir(&root.join("saves"))?;
        let saves = SaveStore::open(&root.join("saves"))?;
        for entry in fs::read_dir(root.join("saves"))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some((id, generation)) = slot(&name) else {
                continue;
            };
            if !entry.file_type()?.is_file() || entry.metadata()?.len() > MAX_ENTRY {
                return Err(invalid("저장 파일 형식이나 크기를 확인하세요."));
            }
            let save = load_slot(&saves, id, generation)?;
            if selected.is_some() && !ids.contains(&save.story_id) {
                continue;
            }
            add(&format!("saves/{name}"), &read_limited(&entry.path())?)?;
        }
    }
    if selected.is_none() {
        settings.validate_transfer().map_err(invalid)?;
        add("settings.json", &serde_json::to_vec_pretty(settings)?)?;
    }
    let json = serde_json::to_vec(&manifest)?;
    if json.len() > MAX_MANIFEST as usize {
        return Err(too_large());
    }
    archive.start_file(MANIFEST, options)?;
    archive.write_all(&json)?;
    let file = archive.finish()?;
    if file.metadata()?.len() > MAX_BYTES {
        return Err(too_large());
    }
    file.sync_all()?;
    temp.persist_noclobber(destination).map_err(|e| e.error)?;
    Ok(manifest.files.len())
}

pub(super) fn unpack(stage: &Path, reader: impl Read + Seek) -> io::Result<()> {
    let mut archive = ZipArchive::new(reader)?;
    if archive.len() > MAX_FILES + 1 {
        return Err(too_large());
    }
    let mut manifest: Manifest = {
        let entry = archive.by_name(MANIFEST)?;
        if entry.size() > MAX_MANIFEST {
            return Err(too_large());
        }
        serde_json::from_reader(entry.take(MAX_MANIFEST + 1))?
    };
    if manifest.version != 1 || manifest.files.len() + 1 != archive.len() {
        return Err(invalid("백업 버전 또는 파일 목록이 일치하지 않아요."));
    }
    let mut remaining = MAX_BYTES;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name()?.into_owned();
        if name == MANIFEST {
            continue;
        }
        if !allowed(&name)
            || entry.is_symlink()
            || entry.enclosed_name().is_none()
            || !entry.is_file()
        {
            return Err(invalid("허용되지 않은 백업 경로입니다."));
        }
        let hash = manifest
            .files
            .remove(&name)
            .ok_or_else(|| invalid("알 수 없는 백업 파일입니다."))?;
        let size = entry.size();
        if size > MAX_ENTRY {
            return Err(invalid("개별 파일은 256 MiB까지 지원합니다."));
        }
        remaining = remaining.checked_sub(size).ok_or_else(too_large)?;
        let mut data = Vec::new();
        entry.by_ref().take(size + 1).read_to_end(&mut data)?;
        if data.len() as u64 != size || hex_sha256(&data) != hash {
            return Err(invalid(format!("백업 무결성 검사 실패: {name}")));
        }
        let path = stage.join(&name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::File::create_new(path)?.write_all(&data)?;
    }
    if !manifest.files.is_empty() {
        return Err(invalid("파일이 누락된 백업입니다."));
    }
    Ok(())
}
