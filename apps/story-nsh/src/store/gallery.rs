use super::*;
use nsh_core::element::ImageSrc;
use std::collections::VecDeque;
use story_assets::{Asset, MAX_MEDIA_BYTES};
use tokio::sync::watch;

type Thumbnail = watch::Receiver<Option<ImageSrc>>;

#[derive(Default)]
pub(super) struct ThumbnailCache(VecDeque<(String, Thumbnail)>);

impl ThumbnailCache {
    fn request(&mut self, hash: &str) -> (Thumbnail, Option<watch::Sender<Option<ImageSrc>>>) {
        if let Some(index) = self.0.iter().position(|(key, _)| key == hash)
            && let Some(entry) = self.0.remove(index)
            && (entry.1.borrow().is_some() || entry.1.has_changed().is_ok())
        {
            let result = entry.1.clone();
            self.0.push_front(entry);
            return (result, None);
        }
        let (sender, receiver) = watch::channel(None);
        self.0.push_front((hash.to_owned(), receiver.clone()));
        self.0.truncate(8);
        (receiver, Some(sender))
    }
}

impl Store {
    pub fn thumbnail(&self, hash: String) -> Signal<Option<ImageSrc>> {
        let request = self.session.with(|slot| {
            let session = slot.as_mut()?;
            let assets = session.assets.as_ref().ok()?.clone();
            Some((assets, session.thumbnails.request(&hash)))
        });
        let Some((assets, (mut receiver, sender))) = request else {
            return signal(None);
        };
        if let Some(sender) = sender {
            self.spawn_session(async move {
                let result = blocking(move || {
                    let bytes = assets.read(&hash).ok()?;
                    story_assets::thumbnail(&bytes, 960).ok()
                })
                .await;
                if let Ok(Some(bitmap)) = result {
                    let _ = sender.send(Some(ImageSrc::rgba(
                        bitmap.width(),
                        bitmap.height(),
                        bitmap.into_raw(),
                    )));
                }
            });
        }
        let current = receiver.borrow_and_update().clone();
        let loading = current.is_none();
        let source = signal(current);
        if loading {
            spawn(async move {
                if receiver.changed().await.is_ok() {
                    source.set(receiver.borrow().clone());
                }
            });
        }
        source
    }

    pub fn catalog(&self) -> Arc<Catalog> {
        self.catalog.get()
    }
    pub fn asset_busy(&self) -> bool {
        self.asset_busy.get()
    }
    pub fn assets(&self) -> Result<AssetStore, String> {
        self.session.with(|s| {
            s.as_ref()
                .ok_or_else(|| "이야기를 먼저 열어 주세요".to_owned())?
                .assets
                .clone()
        })
    }

    fn change_assets(
        &self,
        change: impl FnOnce(&AssetStore, &mut Catalog) -> Result<(), String> + Send + 'static,
    ) {
        if self.asset_busy.get_untracked() {
            return;
        }
        let Some(pack) = self.session.with(|s| s.as_ref().map(|s| s.pack.clone())) else {
            return;
        };
        let assets = self.assets();
        let job = self.io.with(|q| {
            q.submit(move || {
                let store = assets?;
                let mut catalog = store.load().map_err(|e| e.to_string())?;
                change(&store, &mut catalog)?;
                store.save(&catalog).map_err(|e| e.to_string())?;
                Ok(catalog)
            })
        });
        self.asset_busy.set(true);
        let store = *self;
        self.spawn_session(async move {
            let result = job.await;
            if !store
                .session
                .with(|s| s.as_ref().is_some_and(|s| Arc::ptr_eq(&pack, &s.pack)))
            {
                return;
            }
            store.asset_busy.set(false);
            match result {
                Ok(catalog) => store.catalog.set(Arc::new(catalog)),
                Err(message_ko) => store.notice.set(Some(DomainErrorView {
                    code: "asset_error".into(),
                    title_ko: "에셋을 저장하지 못했어요".into(),
                    message_ko,
                    recoverable: true,
                })),
            }
        });
    }

    pub fn generate_image(&self) {
        if self.asset_busy.get_untracked() || self.image_job.get_untracked().is_some() {
            return;
        }
        let Ok(assets) = self.assets() else {
            self.image_status
                .set("이 이야기에서 에셋을 저장할 수 없어요.".into());
            return;
        };
        let settings = self.settings.get_untracked();
        let prompt = self.image_prompt.get_untracked();
        let token = CancellationToken::new();
        self.image_job.set(Some(token.clone()));
        self.asset_busy.set(true);
        self.generated_id.set(None);
        self.image_status.set("이미지 생성 중…".into());
        let store = *self;
        self.spawn_session(async move {
            let cancel = token.clone();
            let result = background(async move {
                let bytes = tokio::select! {
                    _ = cancel.cancelled() => return Err("요청을 취소했어요. 서버 작업은 계속될 수 있어요."),
                    result = settings.images.generate(&prompt, &settings.image_key.0) => result?,
                };
                tokio::task::spawn_blocking(move || {
                    story_assets::thumbnail(&bytes, 64).map_err(|_| "서버에서 받은 이미지가 손상됐거나 너무 큽니다.")?;
                    Ok(bytes)
                }).await.map_err(|_| "이미지 확인에 실패했어요.")?
            }).await.unwrap_or(Err("이미지 작업이 중단됐어요."));
            if token.is_cancelled() { return; }
            store.image_job.set(None);
            let bytes = match result {
                Ok(bytes) => bytes,
                Err(message) => {
                    store.asset_busy.set(false);
                    store.image_status.set(message.into());
                    return;
                }
            };
            store.image_status.set("갤러리에 저장 중…".into());
            let session = store.session.with(|s| s.as_ref().map(|s| s.pack.clone()));
            let job = store.io.with(|queue| queue.submit(move || {
                let mut catalog = assets.load().map_err(|e| e.to_string())?;
                let name = format!("생성 이미지 · {}", &Uuid::new_v4().to_string()[..8]);
                let id = assets.import_local(&mut catalog, &name, &bytes).map_err(|e| e.to_string())?;
                assets.save(&catalog).map_err(|e| e.to_string())?;
                Ok((catalog, id))
            }));
            let saved = job.await;
            if !store.session.with(|s| s.as_ref().zip(session.as_ref()).is_some_and(|(s, pack)| Arc::ptr_eq(&s.pack, pack))) { return; }
            store.asset_busy.set(false);
            match saved {
                Ok((catalog, id)) => {
                    store.catalog.set(Arc::new(catalog));
                    store.generated_id.set(Some(id));
                    store.image_status.set("갤러리에 저장했어요. 결과를 열어 본문에 넣을 수 있어요.".into());
                }
                Err(message) => store.image_status.set(format!("저장 실패: {message}")),
            }
        });
    }

    pub fn cancel_image(&self) {
        if let Some(token) = self.image_job.get_untracked() {
            token.cancel();
            self.image_job.set(None);
            self.asset_busy.set(false);
            self.image_status
                .set("요청을 취소했어요. 서버 작업은 계속될 수 있어요.".into());
        }
    }

    pub fn add_asset(&self) {
        let Some(pack) = self.session.with(|s| s.as_ref().map(|s| s.pack.clone())) else {
            return;
        };
        let pick = pick_files(
            nsh_core::picker::FilePickRequest::default().max_size(MAX_MEDIA_BYTES as u64),
        );
        let store = *self;
        self.spawn_session(async move {
            if let Some(file) = pick.await.into_iter().next()
                && store
                    .session
                    .with(|s| s.as_ref().is_some_and(|s| Arc::ptr_eq(&pack, &s.pack)))
            {
                store.change_assets(move |storage, catalog| {
                    storage
                        .import_local(catalog, &file.name, file.data.bytes())
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                });
            }
        });
    }

    pub fn place_image(&self, entry_id: Uuid, paragraph: u32, asset: &Asset) -> bool {
        if self.writing_blocked() || !asset.mime.starts_with("image/") {
            return false;
        }
        let command = self.session.with(|slot| {
            let entry = slot.as_ref()?.engine.game.history.last()?;
            if entry.id != entry_id
                || paragraph as usize >= story_model::timeline::paragraphs(&entry.narration).len()
            {
                return None;
            }
            let mut media = entry.media.clone().unwrap_or_default();
            media.retain(|cue| {
                cue.paragraph != paragraph
                    && cue.asset_id != asset.id
                    && cue.content_hash != asset.content_hash
            });
            if media.len() >= story_model::timeline::MAX_MEDIA_CUES {
                return None;
            }
            media.push(story_model::MediaCue {
                paragraph,
                asset_id: asset.id.clone(),
                content_hash: asset.content_hash.clone(),
                alt: asset
                    .alt()
                    .chars()
                    .take(story_model::timeline::MAX_ALT_CHARS)
                    .collect(),
                hidden: false,
            });
            Some(EngineCommand::SetTurnMedia {
                entry_id,
                generation_id: entry.generation_id,
                media,
            })
        });
        if let Some(command) = command {
            self.dispatch(command);
            true
        } else {
            false
        }
    }

    pub fn edit_asset(&self, asset: Asset, description: String, tags: String, preference: i8) {
        self.change_assets(move |_, catalog| {
            let current = catalog
                .assets
                .iter_mut()
                .find(|a| a.id == asset.id && a.content_hash == asset.content_hash)
                .ok_or("에셋이 변경됐어요")?;
            let mut metadata = current.effective().clone();
            metadata.description = description.trim().to_string();
            metadata.tags = tags
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect();
            current.user_metadata = Some(metadata);
            current.preference = preference.clamp(-3, 3);
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_shares_pending_and_ready_images_and_retries_failures() {
        let mut cache = ThumbnailCache::default();
        let (_, sender) = cache.request("scene");
        let (waiting, redundant) = cache.request("scene");
        assert!(redundant.is_none());
        sender
            .unwrap()
            .send(Some(ImageSrc::rgba(1, 1, [0; 4])))
            .unwrap();
        assert!(waiting.borrow().is_some());
        let (ready, redundant) = cache.request("scene");
        assert!(redundant.is_none());
        assert!(ready.borrow().is_some());
        drop(cache.request("missing"));
        assert!(cache.request("missing").1.is_some());
        for i in 0..8 {
            drop(cache.request(&i.to_string()));
        }
        assert_eq!(cache.0.len(), 8);
        assert!(cache.request("scene").1.is_some());
    }
}
