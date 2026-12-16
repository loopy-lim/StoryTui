use super::*;
use std::io::SeekFrom;

#[derive(Clone, Copy)]
struct Record {
    offset: u64,
    len: u64,
}

pub(super) struct Source<R> {
    reader: R,
    records: BTreeMap<String, Record>,
    budget: u64,
}

impl<R: Read + Seek> Source<R> {
    pub(super) fn open(reader: R, len: u64) -> io::Result<(Self, Value)> {
        let mut source = Self {
            reader,
            records: BTreeMap::new(),
            budget: MAX_BYTES,
        };
        let mut prefix = [0; 64];
        let prefix = &mut prefix[..len.min(64) as usize];
        source.reader.read_exact(prefix)?;
        source.reader.rewind()?;
        if prefix.starts_with(b"\0RISUSAVE") {
            return Err(invalid(
                "구형 MessagePack 백업입니다. 최신 RisuAI에서 로컬 백업을 다시 내보내세요.",
            ));
        }
        let db = if prefix.starts_with(MAGIC)
            || (!prefix.contains(&0)
                && prefix.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'{'))
        {
            Record { offset: 0, len }
        } else {
            let mut offset = 0;
            while offset < len {
                let size = source.length()?;
                if !(1..=1024).contains(&size) || source.records.len() >= MAX_FILES {
                    return Err(too_large());
                }
                let mut name = vec![0; size as usize];
                source.reader.read_exact(&mut name)?;
                let name = String::from_utf8(name)
                    .map_err(|_| invalid("잘못된 RisuAI 파일 이름입니다."))?;
                if name == "encryption.risudat" {
                    return Err(invalid(
                        "암호화된 백업은 가져올 수 없어요. RisuAI에서 암호화하지 않은 로컬 백업을 내보내세요.",
                    ));
                }
                let size = source.length()?;
                let record = Record {
                    offset: source.reader.stream_position()?,
                    len: size,
                };
                offset = record.offset + size;
                if offset > len {
                    return Err(invalid("RisuAI 백업이 잘렸어요."));
                }
                if name.contains(['/', '\\', '\0']) || source.records.insert(name, record).is_some()
                {
                    return Err(invalid("잘못되었거나 중복된 RisuAI 파일 이름입니다."));
                }
                source.reader.seek(SeekFrom::Start(offset))?;
            }
            source
                .records
                .remove("database.risudat")
                .ok_or_else(|| invalid("RisuAI database.risudat이 없어요."))?
        };
        if db.len > MAX_ENTRY {
            return Err(invalid("RisuAI 데이터베이스 본문이 256 MiB를 초과합니다."));
        }
        if db.len > MAX_JSON as u64 {
            source.reader.seek(SeekFrom::Start(db.offset))?;
            let mut magic = [0; MAGIC.len()];
            source.reader.read_exact(&mut magic)?;
            if magic != MAGIC {
                return Err(invalid("RisuAI JSON 본문이 64 MiB를 초과합니다."));
            }
        }
        let value = database(&source.read_record(db)?)?;
        Ok((source, value))
    }

    fn length(&mut self) -> io::Result<u64> {
        let mut bytes = [0; 4];
        self.reader.read_exact(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes).into())
    }

    fn read_record(&mut self, record: Record) -> io::Result<Vec<u8>> {
        self.reader.seek(SeekFrom::Start(record.offset))?;
        let mut data = vec![0; record.len as usize];
        self.reader.read_exact(&mut data)?;
        Ok(data)
    }

    pub(super) fn cold(&mut self, id: &str, remaining: &mut usize) -> io::Result<Value> {
        Uuid::parse_str(id).map_err(|_| invalid("RisuAI 콜드 스토리지 ID를 확인하세요."))?;
        let record = *self.records.get(&format!("coldstorage_{id}.json"))
            .or_else(|| self.records.get(&format!("{id}.json")))
            .ok_or_else(|| invalid("콜드 스토리지의 캐릭터 또는 대화가 없습니다. RisuAI에서 전체 로컬 백업을 다시 내보내세요."))?;
        *remaining = remaining
            .checked_sub(record.len as usize)
            .ok_or_else(too_large)?;
        Ok(serde_json::from_slice(&self.read_record(record)?)?)
    }

    pub(super) fn media(
        &mut self,
        path: &str,
        kind: &str,
        name: &str,
    ) -> io::Result<Option<media::ExtractedMedia>> {
        let base = path.rsplit(['/', '\\']).next().unwrap_or_default();
        let Some(&record) = self.records.get(base) else {
            return Ok(None);
        };
        if record.len > story_assets::MAX_MEDIA_BYTES as u64 {
            return Ok(None);
        }
        self.budget = self.budget.checked_sub(record.len).ok_or_else(too_large)?;
        let bytes = self.read_record(record)?;
        let Some(info) = media::sniff_mime(&bytes) else {
            return Ok(None);
        };
        Ok(Some(media::ExtractedMedia {
            name: name.into(),
            kind: kind.into(),
            source: format!("risu:{base}"),
            mime: info.mime.into(),
            description: String::new(),
            tags: vec![],
            bytes,
        }))
    }
}
