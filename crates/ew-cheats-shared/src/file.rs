//! One owner for shared-file locking, reading and atomic replacement.
//!
//! Every operation holds `<file>.lock` (an exclusive OS file lock) for its
//! whole duration. Readers therefore take the same lock as read-merge-write
//! transactions, so a side never observes or holds a partial/foreign update.
//! Writes use `<file>.tmp` and replace the target in one step; on Windows a
//! bounded retry covers transient sharing violations from other processes.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// Per-path in-process mutex. A global mutex would deadlock a transaction on
/// one shared file that reads another shared file (units.txt -> unit-config.txt).
fn local_mutex(path: &Path) -> &'static Mutex<()> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, &'static Mutex<()>>>> = OnceLock::new();
    let mut map = LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(m) = map.get(path) {
        return m;
    }
    let m: &'static Mutex<()> = Box::leak(Box::new(Mutex::new(())));
    map.insert(path.to_path_buf(), m);
    m
}

/// The sidecar lock path shared with the C++ runtime (`cheat_files.cpp`).
pub fn lock_path(path: &Path) -> PathBuf {
    match path.file_name() {
        Some(name) => path.with_file_name(format!("{}.lock", name.to_string_lossy())),
        None => path.with_extension("lock"),
    }
}

/// Holds the sidecar lock for one shared-file operation.
pub struct FileLock {
    _local: MutexGuard<'static, ()>,
    file: File,
}

impl FileLock {
    pub fn acquire(path: &Path) -> io::Result<FileLock> {
        let local = local_mutex(path).lock().unwrap_or_else(|e| e.into_inner());
        let lock = lock_path(path);
        if let Some(dir) = lock.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock)?;
        file.lock()?;
        Ok(FileLock {
            _local: local,
            file,
        })
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn replace_with_retry(tmp: &Path, path: &Path) -> io::Result<()> {
    let mut attempts = 0;
    loop {
        match std::fs::rename(tmp, path) {
            Ok(()) => return Ok(()),
            // A reader may hold the target open briefly on Windows. Retry
            // sharing violations for a bounded time.
            Err(e)
                if attempts < 20
                    && cfg!(windows)
                    && matches!(e.raw_os_error(), Some(5) | Some(32)) =>
            {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(e) => return Err(e),
        }
    }
}

fn read_unlocked(path: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn write_unlocked(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    let tmp = path.with_extension("tmp");
    if let Err(e) = std::fs::write(&tmp, text) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = replace_with_retry(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Reads a shared file under its sidecar lock. `None` means the file does not
/// exist; an unreadable file is an error.
pub fn read(path: &Path) -> io::Result<Option<String>> {
    let _lock = FileLock::acquire(path)?;
    read_unlocked(path)
}

/// Reads a shared file under its sidecar lock, with a missing file treated as
/// empty text. Other read errors propagate.
pub fn read_string(path: &Path) -> io::Result<String> {
    Ok(read(path)?.unwrap_or_default())
}

/// Replaces a shared file under its sidecar lock.
pub fn write(path: &Path, text: &str) -> io::Result<()> {
    let _lock = FileLock::acquire(path)?;
    write_unlocked(path, text)
}

/// Runs one read-merge-write transaction under the sidecar lock. The closure
/// gets the newest text (or `None` when the file is missing) and returns the
/// replacement text to write (`None` keeps the file unchanged) plus a result.
pub fn update<T>(
    path: &Path,
    f: impl FnOnce(Option<&str>) -> io::Result<(Option<String>, T)>,
) -> io::Result<T> {
    let _lock = FileLock::acquire(path)?;
    let existing = read_unlocked(path)?;
    let (next, result) = f(existing.as_deref())?;
    if let Some(text) = next {
        write_unlocked(path, &text)?;
    }
    Ok(result)
}

/// Removes a shared file under its sidecar lock. Returns false when it was
/// already missing.
pub fn remove(path: &Path) -> io::Result<bool> {
    let _lock = FileLock::acquire(path)?;
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
