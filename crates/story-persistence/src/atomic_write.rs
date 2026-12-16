//! Atomic JSON write — the 9-step procedure from Technical Spec §13.2 (W8, ST-026).
//!
//! Contract: on success, `path` holds exactly `bytes`; on ANY failure, the
//! pre-existing file at `path` (if any) is left byte-identical and no temp
//! files are left behind. Atomicity of the final swap relies on the temp
//! living in the SAME directory as the destination (same filesystem, so
//! `rename` is atomic).
//!
//! Steps:
//!   1. Create a unique temp file in the SAME directory as `path`.
//!   2. Write `bytes`, flush, `sync_all` (fsync the file).
//!   3. If `path` exists, rotate: keep up to `bak_generations` `.bak` files.
//!   4. Atomic `rename(temp → path)`.
//!   5. `sync_dir` the parent (best-effort).
//!   6. Return Ok.
//!
//! On any error: leave the existing `path` untouched, clean up the temp.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

/// Atomic write with backup rotation.
///
/// `bak_generations` controls how many `.bak` / `.bak.N` files are kept:
/// `0` keeps none, `N>0`
/// keeps up to `N` prior generations (`.bak`, then `.bak.1`, `.bak.2`, ...).
pub fn atomic_write_json(path: &Path, bytes: &[u8], bak_generations: usize) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| io_err("atomic_write needs a parent directory"))?;

    // Step 1 — same-dir temp file. `NamedTempFile::new_in(parent)` places the
    // temp in the same directory (and therefore on the same filesystem), so
    // the closing `persist` rename is atomic. On error, the temp is cleaned
    // up by `NamedTempFile`'s Drop — pre-existing `path` is untouched.
    let mut temp = NamedTempFile::new_in(parent)?;
    let temp_path = temp.path().to_path_buf();

    // Step 2 — write + flush + fsync the file.
    if let Err(e) = write_and_sync(&mut temp, bytes) {
        // Best-effort cleanup of the temp; ignore errors.
        drop(temp);
        let _ = fs::remove_file(&temp_path);
        return Err(e);
    }

    // Step 3 + 4 — rotate existing file then atomic rename. We do this via
    // `temp.persist()` to get the atomic rename; rotation happens first.
    if let Err(e) = rotate_and_persist(temp, path, bak_generations) {
        // `persist` failure already consumed `temp`; otherwise clean up.
        let _ = fs::remove_file(&temp_path);
        return Err(e);
    }

    // Step 5 — best-effort fsync of the parent directory so the rename
    // survives a crash. Failures here are ignored on platforms that don't
    // support directory fsync (e.g. some network FSes) — the data is already
    // durably written via the file's own fsync.
    let _ = sync_dir(parent);

    Ok(())
}

fn write_and_sync(temp: &mut NamedTempFile, bytes: &[u8]) -> std::io::Result<()> {
    temp.write_all(bytes)?;
    temp.flush()?;
    let file = temp.as_file();
    file.sync_all()?;
    Ok(())
}

fn rotate_and_persist(
    temp: NamedTempFile,
    path: &Path,
    bak_generations: usize,
) -> std::io::Result<()> {
    if bak_generations > 0 && path.try_exists()? {
        rotate_backups(path, bak_generations)?;
    }
    // Step 4 — atomic rename via tempfile's `persist`. Consumes `temp`.
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Rotate `.bak` files for `path`:
/// - `path.bak.(N-1)` → `path.bak.N` (drop the last if it exceeds `bak_generations`)
/// - ...
/// - `path.bak` → `path.bak.1`
/// - Snapshot `path` as `path.bak` without unlinking the live slot.
fn rotate_backups(path: &Path, bak_generations: usize) -> std::io::Result<()> {
    debug_assert!(bak_generations > 0);
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io_err("expected a regular save file"));
    }
    let mut backup = NamedTempFile::new_in(path.parent().ok_or_else(|| io_err("missing parent"))?)?;
    std::io::copy(&mut File::open(path)?, &mut backup)?;
    backup.as_file().sync_all()?;
    for generation in (1..bak_generations).rev() {
        let src = backup_path(path, generation - 1);
        if src.try_exists()? {
            fs::rename(src, backup_path(path, generation))?;
        }
    }
    backup
        .persist(backup_path(path, 0))
        .map_err(|error| error.error)?;
    Ok(())
}

pub(crate) fn backup_path(path: &Path, generation: usize) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".bak");
    if generation > 0 {
        name.push(format!(".{generation}"));
    }
    name.into()
}

/// Best-effort directory fsync. On macOS/Linux this flushes the directory
/// entry change from the rename so it survives a crash. This is genuinely
/// best-effort: any error (unsupported filesystem, network FS, read-only
/// mount) is swallowed — the file fsync already guarantees the bytes are
/// durable, the dir fsync only protects the rename dirent.
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    match File::open(dir).and_then(|f| f.sync_all()) {
        Ok(()) => Ok(()),
        // Swallow everything: best-effort.
        Err(_) => Ok(()),
    }
}

fn io_err(msg: &'static str) -> std::io::Error {
    std::io::Error::other(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn rotating_backups_keeps_the_live_slot_readable_before_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("save.json");
        fs::write(&path, b"first").unwrap();
        rotate_backups(&path, 1).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first");
        fs::write(&path, b"second").unwrap();
        assert_eq!(
            fs::read(dir.path().join("save.json.bak")).unwrap(),
            b"first"
        );
        rotate_backups(&path, 1).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert!(!dir.path().join("save.json.bak.1").exists());
    }

    #[test]
    fn creates_file_when_absent() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("a.json");
        atomic_write_json(&p, b"hi", 3).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"hi");
    }

    #[test]
    fn overwrites_and_keeps_bak() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("a.json");
        atomic_write_json(&p, b"v1", 3).unwrap();
        atomic_write_json(&p, b"v2", 3).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"v2");
        assert_eq!(fs::read(dir.path().join("a.json.bak")).unwrap(), b"v1");
    }
}
