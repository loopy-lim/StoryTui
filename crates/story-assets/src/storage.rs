use crate::{Asset, AssetKind, Catalog, Metadata, Placement, Provenance};
use image::{ImageFormat, ImageReader, Limits, RgbaImage};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use story_persistence::{atomic_write::atomic_write_json, checksum::hex_sha256};
use tempfile::NamedTempFile;

pub const MAX_MEDIA_BYTES: usize = 32 * 1024 * 1024;
const MAX_INDEX_BYTES: usize = 4 * 1024 * 1024;
const MAX_ASSETS: usize = 4096;

pub struct NewAsset<'a> {
    pub name: &'a str,
    pub source: &'a str,
    pub kind: AssetKind,
    pub placement: Placement,
    pub provenance: Provenance,
    pub metadata: Metadata,
    pub bytes: &'a [u8],
}

#[derive(Clone, Debug)]
pub struct AssetStore {
    root: PathBuf,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn regular(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err(invalid("일반 파일이 아닌 에셋입니다")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn read_bounded(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    if !regular(path)? {
        return Err(io::ErrorKind::NotFound.into());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(invalid("에셋 파일이 너무 큽니다"));
    }
    Ok(bytes)
}

fn directory(path: &Path, create: bool) -> io::Result<()> {
    if create
        && let Err(error) = fs::create_dir(path)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Err(error) if !create && error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        _ => Err(invalid("에셋 경로에 링크를 사용할 수 없습니다")),
    }
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate(catalog: &Catalog) -> io::Result<()> {
    let mut seen = HashSet::new();
    if catalog.version != 1 || catalog.assets.len() > MAX_ASSETS {
        return Err(invalid("지원하지 않는 에셋 목록입니다"));
    }
    for asset in &catalog.assets {
        if !valid_hash(&asset.content_hash)
            || !valid_hash(&asset.id)
            || !seen.insert(&asset.id)
            || asset.name.len() > 1024
            || asset.source.len() > 4096
            || asset.mime.len() > 128
        {
            return Err(invalid("잘못된 에셋 식별자 또는 메타데이터입니다"));
        }
        for meta in std::iter::once(&asset.metadata).chain(asset.user_metadata.as_ref()) {
            if meta.tags.len() > 128
                || meta.tags.iter().any(|t| t.len() > 256)
                || meta.description.len() > 8192
            {
                return Err(invalid("에셋 설명이나 태그가 너무 깁니다"));
            }
        }
    }
    Ok(())
}

impl AssetStore {
    pub fn new(pack_root: &Path) -> io::Result<Self> {
        let root = pack_root.canonicalize()?.join("assets");
        directory(&root, false)?;
        Ok(Self { root })
    }

    pub fn load(&self) -> io::Result<Catalog> {
        directory(&self.root, false)?;
        let index = self.root.join("index.json");
        if !regular(&index)? {
            return Ok(Catalog::default());
        }
        let catalog = serde_json::from_slice(&read_bounded(&index, MAX_INDEX_BYTES)?)?;
        validate(&catalog)?;
        Ok(catalog)
    }

    pub fn save(&self, catalog: &Catalog) -> io::Result<()> {
        validate(catalog)?;
        let bytes = serde_json::to_vec_pretty(catalog)?;
        if bytes.len() > MAX_INDEX_BYTES {
            return Err(invalid("에셋 목록이 너무 큽니다"));
        }
        directory(&self.root, true)?;
        let index = self.root.join("index.json");
        regular(&index)?;
        atomic_write_json(&index, &bytes, 1)
    }

    fn objects(&self, create: bool) -> io::Result<PathBuf> {
        directory(&self.root, create)?;
        let objects = self.root.join("objects");
        directory(&objects, create)?;
        Ok(objects)
    }

    pub fn verified_path(&self, hash: &str) -> io::Result<PathBuf> {
        self.read(hash)?;
        Ok(self.objects(false)?.join(hash))
    }

    pub fn read(&self, hash: &str) -> io::Result<Vec<u8>> {
        if !valid_hash(hash) {
            return Err(invalid("잘못된 에셋 해시입니다"));
        }
        let bytes = read_bounded(&self.objects(false)?.join(hash), MAX_MEDIA_BYTES)?;
        if hex_sha256(&bytes) != hash {
            return Err(invalid("에셋 내용이 변경됐습니다"));
        }
        Ok(bytes)
    }

    pub fn import_local(
        &self,
        catalog: &mut Catalog,
        name: &str,
        bytes: &[u8],
    ) -> io::Result<String> {
        if bytes.len() > MAX_MEDIA_BYTES
            || name.is_empty()
            || name.len() > 1024
            || name.contains(['/', '\\', '\0'])
        {
            return Err(invalid("파일 이름과 크기를 확인해 주세요"));
        }
        let (kind, placement) = match sniff(bytes)?.split_once('/').map(|(major, _)| major) {
            Some("video") => (AssetKind::Video, Placement::Inline),
            Some("audio") => (AssetKind::Sfx, Placement::AudioTrack),
            _ => (AssetKind::Illustration, Placement::Inline),
        };
        self.register(
            catalog,
            NewAsset {
                name,
                source: &format!("local:{}", hex_sha256(bytes)),
                kind,
                placement,
                provenance: Provenance::User,
                metadata: Metadata::default(),
                bytes,
            },
        )
    }

    pub fn register(&self, catalog: &mut Catalog, input: NewAsset<'_>) -> io::Result<String> {
        if input.bytes.is_empty() || input.bytes.len() > MAX_MEDIA_BYTES {
            return Err(invalid("지원하지 않는 에셋 크기입니다"));
        }
        let mime = sniff(input.bytes)?;
        let compatible = match input.kind {
            AssetKind::Voice | AssetKind::Sfx | AssetKind::Bgm => mime.starts_with("audio/"),
            AssetKind::Video => mime.starts_with("video/"),
            _ => mime.starts_with("image/"),
        };
        if !compatible {
            return Err(invalid("에셋 용도와 실제 형식이 일치하지 않습니다"));
        }
        let content_hash = hex_sha256(input.bytes);
        let id = hex_sha256(&serde_json::to_vec(&(
            input.source,
            input.name,
            input.kind,
        ))?);
        let objects = self.objects(true)?;
        let path = objects.join(&content_hash);
        if regular(&path)? {
            self.read(&content_hash)?;
        } else {
            let mut file = NamedTempFile::new_in(&objects)?;
            file.write_all(input.bytes)?;
            file.as_file().sync_all()?;
            file.persist_noclobber(path).map_err(|error| error.error)?;
        }
        let mut asset = Asset {
            id: id.clone(),
            content_hash,
            name: input.name.to_owned(),
            source: input.source.to_owned(),
            mime: mime.into(),
            kind: input.kind,
            placement: input.placement,
            provenance: input.provenance,
            metadata: input.metadata,
            user_metadata: None,
            preference: 0,
        };
        if let Some(existing) = catalog.assets.iter_mut().find(|a| a.id == id) {
            asset.user_metadata = existing.user_metadata.take();
            asset.preference = existing.preference;
            *existing = asset;
        } else if catalog.assets.len() < MAX_ASSETS {
            catalog.assets.push(asset);
        } else {
            return Err(invalid("에셋 수가 제한을 넘었습니다"));
        }
        Ok(id)
    }
}

fn reader(bytes: &[u8]) -> io::Result<ImageReader<Cursor<&[u8]>>> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader)
}

pub fn thumbnail(bytes: &[u8], max_side: u32) -> io::Result<RgbaImage> {
    let max_side = max_side.clamp(1, 1600);
    if bytes.len() > MAX_MEDIA_BYTES {
        return Err(invalid("이미지가 너무 큽니다"));
    }
    let image = reader(bytes)?.decode().map_err(io::Error::other)?;
    Ok(image.thumbnail(max_side, max_side).into_rgba8())
}

fn mp3_audio(bytes: &[u8]) -> Option<&[u8]> {
    if !bytes.starts_with(b"ID3") {
        return bytes.starts_with(&[0xff]).then_some(bytes);
    }
    let header = bytes.get(..10)?;
    if !(2..=4).contains(&header[3]) || header[6..].iter().any(|v| *v >= 128) {
        return None;
    }
    let size = header[6..]
        .iter()
        .fold(0usize, |n, b| (n << 7) | usize::from(*b));
    let footer = if header[3] == 4 && header[5] & 0x10 != 0 {
        10
    } else {
        0
    };
    bytes.get(10 + size + footer..)
}

fn sniff(bytes: &[u8]) -> io::Result<&'static str> {
    if bytes.len() >= 12
        && bytes.starts_with(b"RIFF")
        && &bytes[8..12] == b"WAVE"
        && bytes.windows(4).any(|v| v == b"fmt ")
        && bytes.windows(4).any(|v| v == b"data")
    {
        return Ok("audio/wav");
    }
    if bytes.len() >= 32
        && bytes.starts_with(b"OggS\0")
        && bytes[..bytes.len().min(256)]
            .windows(4)
            .any(|s| s == b"Opus" || s == b"vorb")
    {
        return Ok("audio/ogg");
    }
    if bytes.len() >= 42 && bytes.starts_with(b"fLaC") {
        return Ok("audio/flac");
    }
    if let Some(audio) = mp3_audio(bytes)
        && audio.len() >= 32
        && audio[..audio.len().min(65536)].windows(3).any(|v| {
            v[0] == 0xff
                && v[1] & 0xe6 == 0xe2
                && v[1] & 0x18 != 0x08
                && v[2] & 0xf0 != 0xf0
                && v[2] & 0x0c != 0x0c
        })
    {
        return Ok("audio/mpeg");
    }
    if bytes.len() >= 24
        && &bytes[4..8] == b"ftyp"
        && matches!(
            &bytes[8..12],
            b"isom" | b"mp41" | b"mp42" | b"iso2" | b"avc1"
        )
    {
        return Ok("video/mp4");
    }
    if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3])
        && bytes[..bytes.len().min(256)]
            .windows(4)
            .any(|v| v == b"webm")
    {
        return Ok("video/webm");
    }
    let reader = reader(bytes)?;
    let mime = match reader.format() {
        Some(ImageFormat::Png) => "image/png",
        Some(ImageFormat::Jpeg) => "image/jpeg",
        Some(ImageFormat::Gif) => "image/gif",
        Some(ImageFormat::WebP) => "image/webp",
        _ => return Err(invalid("지원하지 않는 미디어 형식입니다")),
    };
    reader.decode().map_err(io::Error::other)?;
    Ok(mime)
}
