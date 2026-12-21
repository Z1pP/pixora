//! Workspace roots and atomic relative-path file access for the File Format
//! Engine (temp+rename, root-jail, overwrite policy, limited reads, hashing).

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pixora_core::util::{CoreError, CoreResult, ErrorCode, JsonValue};

use crate::app::PixoraApp;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Configured workspace root visible through the Application API.
#[derive(Clone, Debug)]
pub(crate) struct WorkspaceRoot {
    pub root_id: String,
    pub display_name: String,
    pub path: PathBuf,
    pub writable: bool,
}

/// Hash+size snapshot used to detect external file modifications.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileDiskState {
    pub size: u64,
    pub hash: String,
}

/// Formats advertised by roots (P6).
pub(crate) const READ_FORMATS: &[&str] = &["pixora", "png", "aseprite", "ase"];
pub(crate) const WRITE_FORMATS: &[&str] = &[
    "pixora",
    "png",
    "gif",
    "sprite_sheet_json",
    "json_metadata",
    "aseprite",
    "gpl",
    "act",
    "pal",
    "col",
    "hex",
];

fn path_not_allowed(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::PathNotAllowed, message.into())
}

fn file_not_found(relative: &str) -> CoreError {
    CoreError::new(ErrorCode::FileNotFound, format!("File not found: {relative}"))
        .with_details(JsonValue::object([("path", relative.to_string().into())]))
}

fn file_exists(relative: &str) -> CoreError {
    CoreError::new(ErrorCode::FileExists, format!("File already exists: {relative}"))
        .with_details(JsonValue::object([("path", relative.to_string().into())]))
}

fn export_failed(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::ExportFailed, message.into())
}

/// Normalizes a relative POSIX/Windows path and rejects traversal/absolute paths.
pub(crate) fn normalize_relative_path(raw: &str) -> CoreResult<String> {
    if raw.is_empty() || raw.len() > 1024 {
        return Err(path_not_allowed("Path must contain 1..=1024 characters"));
    }
    if raw.contains('\0') {
        return Err(path_not_allowed("Path contains NUL character"));
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return Err(path_not_allowed(
            "Absolute paths and drive prefixes are not allowed",
        ));
    }
    let mut segments = Vec::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(path_not_allowed(
                "Path must not contain empty, '.' or '..' segments",
            ));
        }
        if segment.ends_with('.') || segment.ends_with(' ') {
            return Err(path_not_allowed("Path segments must not end with '.' or space"));
        }
        segments.push(segment);
    }
    if segments.is_empty() {
        return Err(path_not_allowed("Path is empty"));
    }
    Ok(segments.join("/"))
}

/// Selects a root from an explicit root list (used by file-aware mutations).
pub(crate) fn select_root_from<'a>(
    roots: &'a [WorkspaceRoot],
    root_id: Option<&str>,
) -> CoreResult<&'a WorkspaceRoot> {
    if roots.is_empty() {
        return Err(path_not_allowed(
            "No workspace root is configured; configure a root before file operations",
        ));
    }
    match root_id {
        Some(id) => roots
            .iter()
            .find(|root| root.root_id == id)
            .ok_or_else(|| path_not_allowed(format!("Unknown workspace root {id:?}"))),
        None => Ok(&roots[0]),
    }
}

/// Selects a root (explicit id or the single/first configured root).
pub(crate) fn select_root<'a>(app: &'a PixoraApp, root_id: Option<&str>) -> CoreResult<&'a WorkspaceRoot> {
    select_root_from(&app.workspace_roots, root_id)
}

fn canonical_root(root: &WorkspaceRoot) -> CoreResult<PathBuf> {
    let canonical =
        fs::canonicalize(&root.path).map_err(|_| path_not_allowed("Workspace root is unavailable"))?;
    if !canonical.is_dir() {
        return Err(path_not_allowed("Workspace root is not a directory"));
    }
    Ok(canonical)
}

fn relative_to_canonical(root: &Path, rel: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for segment in rel.split('/') {
        path.push(segment);
    }
    path
}

fn ensure_inside(root_canonical: &Path, path: &Path) -> CoreResult<()> {
    if !path.starts_with(root_canonical) {
        return Err(path_not_allowed("Resolved path escapes the workspace root"));
    }
    Ok(())
}

/// Resolves an existing regular file inside a root (canonicalized, root-jailed).
pub(crate) fn resolve_input_path(root: &WorkspaceRoot, relative: &str) -> CoreResult<(PathBuf, String)> {
    let rel = normalize_relative_path(relative)?;
    let root_canonical = canonical_root(root)?;
    let candidate = relative_to_canonical(&root_canonical, &rel);
    if !candidate.exists() {
        return Err(file_not_found(&rel));
    }
    let canonical = fs::canonicalize(&candidate).map_err(|_| file_not_found(&rel))?;
    ensure_inside(&root_canonical, &canonical)?;
    if !canonical.is_file() {
        return Err(path_not_allowed("Target is not a regular file"));
    }
    Ok((canonical, rel))
}

/// Resolves (and creates missing parent directories) an output target inside a root.
pub(crate) fn resolve_output_path(root: &WorkspaceRoot, relative: &str) -> CoreResult<(PathBuf, String)> {
    let rel = normalize_relative_path(relative)?;
    let root_canonical = canonical_root(root)?;
    let segments: Vec<&str> = rel.split('/').collect();
    let mut existing = root_canonical.clone();
    for segment in &segments[..segments.len() - 1] {
        let next = existing.join(segment);
        if next.exists() {
            let canonical =
                fs::canonicalize(&next).map_err(|_| path_not_allowed("Cannot resolve output directory"))?;
            ensure_inside(&root_canonical, &canonical)?;
            if !canonical.is_dir() {
                return Err(path_not_allowed("Output parent is not a directory"));
            }
            existing = canonical;
        } else {
            fs::create_dir_all(&next).map_err(|_| export_failed("Cannot create output directory"))?;
            let canonical =
                fs::canonicalize(&next).map_err(|_| path_not_allowed("Cannot resolve output directory"))?;
            ensure_inside(&root_canonical, &canonical)?;
            existing = canonical;
        }
    }
    let target = existing.join(segments[segments.len() - 1]);
    if target.exists() {
        let canonical =
            fs::canonicalize(&target).map_err(|_| path_not_allowed("Cannot resolve output target"))?;
        ensure_inside(&root_canonical, &canonical)?;
        if !canonical.is_file() {
            return Err(path_not_allowed("Output target is not a regular file"));
        }
        return Ok((canonical, rel));
    }
    // Guard against a broken symlink at the final name.
    if fs::symlink_metadata(&target).is_ok() {
        return Err(path_not_allowed("Output target is an unsafe symlink"));
    }
    Ok((target, rel))
}

/// FNV-1a 64-bit hash as 16 hex chars (disk state fingerprints).
pub(crate) fn hash_bytes(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Reads an existing file inside `root`, enforcing the file byte limit.
pub(crate) fn read_file_limited(
    root: &WorkspaceRoot,
    relative: &str,
    max_bytes: u64,
) -> CoreResult<(Vec<u8>, String, FileDiskState)> {
    let (path, rel) = resolve_input_path(root, relative)?;
    let metadata = fs::metadata(&path).map_err(|_| file_not_found(&rel))?;
    let size = metadata.len();
    if size > max_bytes {
        return Err(CoreError::new(
            ErrorCode::LimitExceeded,
            format!("File size {size} exceeds limit {max_bytes}"),
        )
        .with_details(JsonValue::object([
            ("limit", max_bytes.into()),
            ("actual", size.into()),
        ])));
    }
    let bytes = fs::read(&path).map_err(|_| file_not_found(&rel))?;
    let state = FileDiskState {
        size: bytes.len() as u64,
        hash: hash_bytes(&bytes),
    };
    Ok((bytes, rel, state))
}

/// Returns the current disk state of an existing file (for conflict checks).
pub(crate) fn disk_state_of(root: &WorkspaceRoot, relative: &str) -> CoreResult<FileDiskState> {
    let (bytes, _rel, state) = read_file_limited(root, relative, u64::MAX)?;
    let _ = bytes;
    Ok(state)
}

struct PendingWrite {
    rel: String,
    target: PathBuf,
    temp: PathBuf,
    backup: Option<PathBuf>,
    existed: bool,
    replaced: bool,
}

fn temp_path_for(target: &Path) -> PathBuf {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(
        ".pixora-tmp-{}-{}-{}-{}",
        std::process::id(),
        counter,
        name,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ))
}

/// Atomically writes one or more files (temp files in the same directory,
/// overwrite/exists checks for all targets before any rename, rollback on
/// rename failure). Each entry is `(relative_path, bytes, overwrite)`.
pub(crate) fn write_files_atomic(
    root: &WorkspaceRoot,
    files: &[(&str, &[u8], bool)],
) -> CoreResult<Vec<String>> {
    if !root.writable {
        return Err(CoreError::new(
            ErrorCode::PermissionDenied,
            "Workspace root is read-only",
        ));
    }
    let mut resolved = Vec::new();
    for (relative, bytes, overwrite) in files {
        let (target, rel) = resolve_output_path(root, relative)?;
        if target.exists() && !*overwrite {
            return Err(file_exists(&rel));
        }
        resolved.push((target, rel, *bytes, *overwrite));
    }
    let mut pending: Vec<PendingWrite> = Vec::new();
    for (target, rel, bytes, _overwrite) in &resolved {
        let temp = temp_path_for(target);
        let write_result = (|| -> std::io::Result<()> {
            let mut handle = OpenOptions::new().write(true).create_new(true).open(&temp)?;
            handle.write_all(bytes)?;
            handle.sync_all()?;
            Ok(())
        })();
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp);
            for item in &pending {
                let _ = fs::remove_file(&item.temp);
            }
            return Err(export_failed(format!(
                "Failed to write temporary file for {rel}: {error}"
            )));
        }
        pending.push(PendingWrite {
            rel: rel.clone(),
            target: target.clone(),
            temp,
            backup: None,
            existed: target.exists(),
            replaced: false,
        });
    }
    // Move existing targets to backups first.
    for index in 0..pending.len() {
        if pending[index].existed {
            let backup = temp_path_for(&pending[index].target);
            let target = pending[index].target.clone();
            if let Err(error) = fs::rename(&target, &backup) {
                cleanup_pending(&mut pending, false);
                let rel = pending[index].rel.clone();
                return Err(export_failed(format!(
                    "Failed to stage existing file {rel}: {error}"
                )));
            }
            pending[index].backup = Some(backup);
        }
    }
    for index in 0..pending.len() {
        let temp = pending[index].temp.clone();
        let target = pending[index].target.clone();
        let rel = pending[index].rel.clone();
        if let Err(error) = fs::rename(&temp, &target) {
            cleanup_pending(&mut pending, true);
            return Err(export_failed(format!("Failed to finalize file {rel}: {error}")));
        }
        pending[index].replaced = true;
    }
    for item in &pending {
        if let Some(backup) = &item.backup {
            let _ = fs::remove_file(backup);
        }
    }
    Ok(pending.into_iter().map(|item| item.rel).collect())
}

fn cleanup_pending(pending: &mut [PendingWrite], restore_backups: bool) {
    for item in pending.iter() {
        if item.replaced {
            let _ = fs::remove_file(&item.target);
        }
        let _ = fs::remove_file(&item.temp);
        if restore_backups {
            if let Some(backup) = &item.backup {
                let _ = fs::rename(backup, &item.target);
            }
        } else if let Some(backup) = &item.backup {
            // If staging failed before any replacement, restore backups that
            // were already moved.
            if !item.target.exists() {
                let _ = fs::rename(backup, &item.target);
            } else {
                let _ = fs::remove_file(backup);
            }
        }
    }
}

/// Lists configured roots without exposing absolute paths.
pub(crate) fn roots_json(app: &PixoraApp) -> JsonValue {
    JsonValue::array(app.workspace_roots.iter().map(|root| {
        JsonValue::object([
            ("root_id", root.root_id.clone().into()),
            ("display_name", root.display_name.clone().into()),
            ("writable", root.writable.into()),
            (
                "formats_read",
                JsonValue::array(READ_FORMATS.iter().map(|f| JsonValue::String((*f).into()))),
            ),
            (
                "formats_write",
                JsonValue::array(WRITE_FORMATS.iter().map(|f| JsonValue::String((*f).into()))),
            ),
        ])
    }))
}

/// Ensures a workspace root directory exists for public configuration helpers.
pub(crate) fn prepare_root_directory(path: &Path) -> CoreResult<()> {
    fs::create_dir_all(path).map_err(|_| path_not_allowed("Cannot create workspace root"))?;
    Ok(())
}

/// Helper to read from a `File` with a byte limit (kept for future streaming).
#[allow(dead_code)]
pub(crate) fn read_file_handle(path: &Path, max_bytes: usize) -> CoreResult<Vec<u8>> {
    let metadata = fs::metadata(path).map_err(|_| file_not_found("file"))?;
    if metadata.len() > max_bytes as u64 {
        return Err(CoreError::limit_exceeded("File exceeds byte limit"));
    }
    let mut file = File::open(path).map_err(|_| file_not_found("file"))?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    std::io::Read::read_to_end(&mut file, &mut bytes).map_err(|_| file_not_found("file"))?;
    Ok(bytes)
}
