//! Cross-platform single-instance lock for the native Desktop launcher.
//!
//! The lock uses an OS advisory file lock (`std::fs::File::try_lock`, stable
//! since Rust 1.89). The kernel releases the lock automatically when the
//! process exits or crashes, so a leftover lock file never blocks the next
//! launch. No external dependencies or platform-specific `unsafe` code are
//! required.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Environment override for the directory holding the single-instance lock.
pub const INSTANCE_LOCK_DIR_ENV: &str = "PIXORA_DESKTOP_SINGLE_INSTANCE_DIR";
/// Lock file name used by the native Desktop launcher.
pub const NATIVE_LOCK_FILE: &str = "pixora-desktop-native.lock";

/// Held OS advisory lock preventing a second native Desktop instance.
pub struct SingleInstanceLock {
    file: File,
    path: PathBuf,
}

impl std::fmt::Debug for SingleInstanceLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SingleInstanceLock")
            .field("path", &self.path)
            .finish()
    }
}

impl SingleInstanceLock {
    /// Default per-user directory for the lock file (`<temp>/pixora-desktop`
    /// or `PIXORA_DESKTOP_SINGLE_INSTANCE_DIR`).
    pub fn default_dir() -> PathBuf {
        std::env::var_os(INSTANCE_LOCK_DIR_ENV)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("pixora-desktop"))
    }

    /// Tries to acquire `file_name` in `dir`.
    ///
    /// Returns `Ok(Some(lock))` when acquired, `Ok(None)` when another process
    /// (or another open handle) already holds the lock. The directory is
    /// created when missing.
    pub fn try_acquire(dir: &Path, file_name: &str) -> io::Result<Option<Self>> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(file_name);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { file, path })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// Acquires the default native Desktop lock (directory override via
    /// `PIXORA_DESKTOP_SINGLE_INSTANCE_DIR`).
    pub fn try_acquire_native() -> io::Result<Option<Self>> {
        Self::try_acquire(&Self::default_dir(), NATIVE_LOCK_FILE)
    }

    /// Records the owner pid in the lock file for diagnostics (best effort).
    pub fn write_pid(&mut self, pid: u32) -> io::Result<()> {
        self.file.set_len(0)?;
        self.file.seek(SeekFrom::Start(0))?;
        writeln!(self.file, "{pid}")?;
        self.file.flush()
    }

    /// Path of the lock file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SingleInstanceLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "pixora-single-instance-{}-{}-{}",
            std::process::id(),
            name,
            TEMP_COUNTER.fetch_add(1, Ordering::SeqCst)
        ))
    }

    #[test]
    fn second_acquire_is_blocked_until_first_is_dropped() {
        let dir = test_dir("block");
        let first = SingleInstanceLock::try_acquire(&dir, "app.lock")
            .expect("first acquire")
            .expect("lock available");
        assert!(first.path().ends_with("app.lock"));
        assert!(
            SingleInstanceLock::try_acquire(&dir, "app.lock")
                .expect("second acquire")
                .is_none(),
            "second lock must be blocked while the first is held"
        );
        drop(first);
        // The lock file stays on disk (stale-safe); the OS lock was released.
        let second = SingleInstanceLock::try_acquire(&dir, "app.lock")
            .expect("reacquire")
            .expect("lock released after drop");
        assert!(second.path().exists());
        drop(second);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_pid_updates_lock_file_and_other_names_are_independent() {
        let dir = test_dir("pid");
        let mut a = SingleInstanceLock::try_acquire(&dir, "a.lock")
            .expect("a")
            .expect("a lock");
        let b = SingleInstanceLock::try_acquire(&dir, "b.lock")
            .expect("b")
            .expect("independent lock");
        a.write_pid(4242).expect("write pid");
        a.write_pid(7).expect("rewrite pid");
        let path = a.path().to_path_buf();
        drop((a, b));
        // The diagnostic pid is readable once the advisory lock is released.
        assert_eq!(
            std::fs::read_to_string(&path).expect("read lock file").trim(),
            "7"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
