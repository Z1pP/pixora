//! Temporary workspace directories for filesystem-facing tests.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Self-cleaning temporary directory under the OS temp directory.
///
/// The directory is removed on drop (best effort). Tests must only pass
/// relative paths to [`TempWorkspace::path`]; absolute paths and `..` are
/// rejected by assertion so tests cannot escape the workspace accidentally.
#[derive(Debug)]
pub struct TempWorkspace {
    root: PathBuf,
}

impl TempWorkspace {
    /// Creates a unique temporary workspace directory.
    pub fn new(prefix: &str) -> Self {
        let sanitized: String = prefix
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(32)
            .collect();
        let prefix = if sanitized.is_empty() {
            "workspace".to_string()
        } else {
            sanitized
        };
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir()
            .join("pixora-testkit")
            .join(format!("{prefix}-{pid}-{counter}-{nanos}"));
        std::fs::create_dir_all(&root).expect("create temp workspace directory");
        Self { root }
    }

    /// Absolute path of the temporary root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolves a relative path inside the workspace.
    ///
    /// # Panics
    /// Panics if `relative` is absolute, empty, or contains `.`/`..` components.
    pub fn path(&self, relative: &str) -> PathBuf {
        let rel = Path::new(relative);
        let ok = !relative.is_empty()
            && rel
                .components()
                .all(|component| matches!(component, Component::Normal(_)));
        assert!(
            ok,
            "test workspace path must be a clean relative path: {relative:?}"
        );
        self.root.join(rel)
    }

    /// Writes bytes to a relative path, creating parent directories.
    pub fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent directories");
        }
        std::fs::write(&path, bytes).expect("write test workspace file");
        path
    }

    /// Reads bytes from a relative path.
    pub fn read(&self, relative: &str) -> Vec<u8> {
        std::fs::read(self.path(relative)).expect("read test workspace file")
    }

    /// Tests whether a relative path exists.
    pub fn exists(&self, relative: &str) -> bool {
        self.path(relative).exists()
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_read_and_cleanup_on_drop() {
        let root_path;
        {
            let ws = TempWorkspace::new("test ws");
            assert!(ws.root().is_dir());
            let file = ws.write("nested/dir/file.txt", b"hello");
            assert!(file.is_file());
            assert_eq!(ws.read("nested/dir/file.txt"), b"hello");
            assert!(ws.exists("nested/dir/file.txt"));
            assert!(!ws.exists("nested/dir/missing.txt"));
            root_path = ws.root().to_path_buf();
        }
        assert!(!root_path.exists(), "temp workspace should be removed on drop");
    }

    #[test]
    fn workspaces_are_isolated() {
        let a = TempWorkspace::new("iso");
        let b = TempWorkspace::new("iso");
        assert_ne!(a.root(), b.root());
        a.write("x.bin", b"a");
        b.write("x.bin", b"b");
        assert_eq!(a.read("x.bin"), b"a");
        assert_eq!(b.read("x.bin"), b"b");
    }

    #[test]
    #[should_panic(expected = "clean relative path")]
    fn rejects_parent_traversal() {
        let ws = TempWorkspace::new("guard");
        let _ = ws.path("../escape.txt");
    }

    #[test]
    #[should_panic(expected = "clean relative path")]
    fn rejects_absolute_paths() {
        let ws = TempWorkspace::new("guard");
        let _ = ws.path("/etc/passwd");
    }
}
