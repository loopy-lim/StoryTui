use super::*;
use crate::{
    dirs,
    transfer::{self, Plan, Preview},
};
use std::path::PathBuf;

#[derive(Clone, Copy)]
pub struct Transfers {
    pub busy: Signal<bool>,
    pub status: Signal<String>,
    pub preview: Signal<Option<Preview>>,
    plan: Stored<Option<Plan>>,
}

impl Transfers {
    pub(super) fn new() -> Self {
        Self {
            busy: signal(false),
            status: signal(String::new()),
            preview: signal(None),
            plan: stored(None),
        }
    }
    pub fn clear(self) {
        self.preview.set(None);
        self.plan.with(|slot| {
            slot.take();
        });
        self.status.set(String::new());
    }
    fn begin(self, store: Store, progress: &str) -> bool {
        if self.busy.get_untracked()
            || store.opening.get_untracked()
            || store.loading_packs.get_untracked()
        {
            return false;
        }
        self.busy.set(true);
        store.opening.set(true);
        self.status.set(progress.into());
        true
    }
    fn finish(self, store: Store, result: Result<String, String>) {
        self.status
            .set(result.unwrap_or_else(|reason| format!("작업 실패 · {reason}")));
        self.busy.set(false);
        store.opening.set(false);
    }
}

impl Store {
    pub fn export_backup(self, selected: Option<String>) {
        let state = self.transfer;
        if !state.begin(self, "백업 준비 중…") {
            return;
        }
        self.spawn_session(async move {
            let result = async {
                let Some(path) = destination().await? else {
                    return Ok("백업을 취소했어요.".into());
                };
                let root = dirs::data_root();
                let settings = self.settings.get_untracked();
                let file = path.clone();
                let count = self
                    .io
                    .with(|q| {
                        q.submit(move || {
                            transfer::export(&root, &settings, selected.as_deref(), &file)
                                .map_err(|e| e.to_string())
                        })
                    })
                    .await?;
                #[cfg(any(target_os = "android", target_os = "ios"))]
                nsh_extra::share::show(nsh_extra::share::ShareRequest::new().file(path.clone()))
                    .await
                    .map_err(|e| {
                        format!("백업했지만 공유하지 못했어요: {} · {e}", path.display())
                    })?;
                Ok(format!("백업 완료 · 파일 {count}개\n{}", path.display()))
            }
            .await;
            state.finish(self, result);
        });
    }

    pub fn pick_backup(self) {
        let state = self.transfer;
        if !state.begin(self, "백업 파일 확인 중…") {
            return;
        }
        let pick = pick_paths(nsh_core::file_dialog::OpenDialog::files().filter(
            nsh_core::file_dialog::FileFilter::new(
                "StoryTUI 또는 RisuAI",
                ["zip", "bin", "risudat", "json"],
            ),
        ));
        self.spawn_session(async move {
            let paths = match pick.await {
                Ok(paths) => paths,
                Err(error) => {
                    state.finish(self, Err(error));
                    return;
                }
            };
            let Some(file) = paths.into_iter().flatten().next() else {
                state.finish(self, Ok("선택한 파일이 없어요.".into()));
                return;
            };
            let root = dirs::data_root();
            let plan = self
                .io
                .with(|q| {
                    q.submit(move || {
                        transfer::prepare_path(&root, &file).map_err(|e| e.to_string())
                    })
                })
                .await;
            state.finish(
                self,
                plan.map(|plan| {
                    state.preview.set(Some(plan.preview.clone()));
                    state.plan.with(|slot| *slot = Some(plan));
                    String::new()
                }),
            );
        });
    }

    pub fn restore_backup(self, settings: bool) {
        let state = self.transfer;
        if !state.begin(self, "데이터를 옮기는 중…") {
            return;
        }
        let Some(plan) = state.plan.with(|slot| slot.take()) else {
            state.finish(self, Err("백업을 다시 선택하세요.".into()));
            return;
        };
        let count = plan.preview.additions;
        let root = dirs::data_root();
        let previous = self.settings.get_untracked();
        let job = self.io.with(|q| {
            q.submit(move || {
                plan.commit(&root, settings, previous)
                    .map_err(|e| e.to_string())
            })
        });
        self.spawn_session(async move {
            let result = job.await;
            state.preview.set(None);
            state.finish(
                self,
                result.map(|next| {
                    if let Some(settings) = next {
                        self.settings.set(settings);
                    }
                    self.refresh_packs();
                    format!("가져오기 완료 · 새 파일 {count}개. 서재에서 이야기를 열어 보세요.")
                }),
            );
        });
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
async fn destination() -> Result<Option<PathBuf>, String> {
    pick_save_path(
        nsh_core::file_dialog::SaveDialog::new()
            .title("StoryTUI 백업 저장")
            .file_name("StoryTUI-backup.zip"),
    )
    .await
}

#[cfg(any(target_os = "android", target_os = "ios"))]
async fn destination() -> Result<Option<PathBuf>, String> {
    let path = dirs::data_root().join("backups");
    std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    Ok(Some(path.join(format!("StoryTUI-{}.zip", Uuid::new_v4()))))
}
