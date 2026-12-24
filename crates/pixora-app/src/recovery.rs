//! Crash-recovery journal (P9).
//!
//! When enabled by the host (`PixoraApp::enable_recovery_journal`), every
//! committed mutation and undo/redo writes an atomic `.pixora` snapshot plus a
//! small JSON sidecar into the journal directory. Saving, closing or undoing
//! back to the saved baseline removes the entry. After a crash the next host
//! start lists valid entries (`recovery_list`), restores one into a fresh
//! unsaved live document (`recovery_restore`) or discards it
//! (`recovery_discard`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use pixora_core::formats::pixora::{read_pixora, write_pixora, PixoraWriteOptions};
use pixora_core::util::{CoreError, CoreResult, DocumentId, ErrorCode, JsonValue};

use crate::app::PixoraApp;
use crate::files::FileDiskState;
use crate::types::{scope, CallOptions};

/// Recovery journal configuration stored on the AppHost.
#[derive(Clone, Debug)]
pub(crate) struct RecoveryJournal {
    pub dir: PathBuf,
}

const MAX_ENTRY_ID_LEN: usize = 128;
/// Number of older snapshots retained per modified document alongside the
/// latest journal snapshot (bounded multi-revision crash recovery history).
const MAX_HISTORY_PER_DOCUMENT: usize = 5;

fn journal_error(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::InternalError, message.into())
}

fn invalid_argument(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::InvalidArgument, message.into())
}

fn not_found(entry_id: &str) -> CoreError {
    CoreError::new(
        ErrorCode::NotFound,
        format!("Recovery entry {entry_id} not found"),
    )
    .with_details(JsonValue::object([
        ("entity", "recovery_entry".into()),
        ("id", entry_id.to_string().into()),
    ]))
}

fn validate_entry_id(entry_id: &str) -> CoreResult<()> {
    if entry_id.is_empty()
        || entry_id.len() > MAX_ENTRY_ID_LEN
        || !entry_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err(invalid_argument(
            "entry_id must contain only ASCII letters, digits, '_' or '-'",
        ));
    }
    Ok(())
}

fn snapshot_path(dir: &Path, entry_id: &str) -> PathBuf {
    dir.join(format!("{entry_id}.pixora"))
}

fn sidecar_path(dir: &Path, entry_id: &str) -> PathBuf {
    dir.join(format!("{entry_id}.json"))
}

fn history_dir(dir: &Path, entry_id: &str) -> PathBuf {
    dir.join("history").join(entry_id)
}

fn history_snapshot_path(dir: &Path, entry_id: &str, revision: i64) -> PathBuf {
    history_dir(dir, entry_id).join(format!("{revision}.pixora"))
}

fn history_sidecar_path(dir: &Path, entry_id: &str, revision: i64) -> PathBuf {
    history_dir(dir, entry_id).join(format!("{revision}.json"))
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = temp_path(path);
    fs::write(&tmp, bytes)?;
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = fs::remove_file(path);
            let result = fs::rename(&tmp, path);
            if result.is_err() {
                let _ = fs::remove_file(&tmp);
            }
            result
        }
    }
}

fn remove_files(dir: &Path, entry_id: &str) {
    let _ = fs::remove_file(snapshot_path(dir, entry_id));
    let _ = fs::remove_file(sidecar_path(dir, entry_id));
    let _ = fs::remove_file(temp_path(&snapshot_path(dir, entry_id)));
    let _ = fs::remove_file(temp_path(&sidecar_path(dir, entry_id)));
    let _ = fs::remove_dir_all(history_dir(dir, entry_id));
    let _ = fs::remove_dir(dir.join("history"));
}

/// Keeps only the newest `MAX_HISTORY_PER_DOCUMENT` archived snapshots for a
/// document, removing older `.pixora`/`.json` pairs and stray temp files.
fn prune_history(dir: &Path, entry_id: &str) {
    let history = history_dir(dir, entry_id);
    let Ok(read_dir) = fs::read_dir(&history) else {
        return;
    };
    let mut revisions: Vec<i64> = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("pixora") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Ok(revision) = stem.parse::<i64>() else {
            continue;
        };
        if revision > 0 && !history_sidecar_path(dir, entry_id, revision).is_file() {
            // Remove orphaned snapshots without a sidecar.
            let _ = fs::remove_file(&path);
            continue;
        }
        revisions.push(revision);
    }
    revisions.sort_unstable();
    if revisions.len() > MAX_HISTORY_PER_DOCUMENT {
        let remove_count = revisions.len() - MAX_HISTORY_PER_DOCUMENT;
        for revision in revisions.into_iter().take(remove_count) {
            let _ = fs::remove_file(history_snapshot_path(dir, entry_id, revision));
            let _ = fs::remove_file(history_sidecar_path(dir, entry_id, revision));
        }
    }
}

/// Copies the current primary snapshot into the bounded history directory
/// before it is replaced by a newer revision.
fn archive_previous_snapshot(dir: &Path, entry_id: &str, old_revision: i64) -> CoreResult<()> {
    if old_revision <= 0 {
        return Ok(());
    }
    let old_snapshot = snapshot_path(dir, entry_id);
    let old_sidecar = sidecar_path(dir, entry_id);
    let snapshot_bytes = fs::read(&old_snapshot).map_err(|error| {
        journal_error(format!(
            "Cannot read previous recovery snapshot for {entry_id}: {error}"
        ))
    })?;
    let sidecar_text = fs::read_to_string(&old_sidecar).map_err(|error| {
        journal_error(format!(
            "Cannot read previous recovery sidecar for {entry_id}: {error}"
        ))
    })?;
    fs::create_dir_all(history_dir(dir, entry_id))
        .map_err(|error| journal_error(format!("Cannot create recovery history dir: {error}")))?;
    write_atomic(
        &history_snapshot_path(dir, entry_id, old_revision),
        &snapshot_bytes,
    )
    .map_err(|error| journal_error(format!("Cannot archive recovery snapshot: {error}")))?;
    write_atomic(
        &history_sidecar_path(dir, entry_id, old_revision),
        sidecar_text.as_bytes(),
    )
    .map_err(|error| journal_error(format!("Cannot archive recovery sidecar: {error}")))?;
    prune_history(dir, entry_id);
    Ok(())
}

/// Summaries of archived historical snapshots for a document, newest first.
fn history_entries(dir: &Path, entry_id: &str) -> Vec<JsonValue> {
    let history = history_dir(dir, entry_id);
    let Ok(read_dir) = fs::read_dir(&history) else {
        return Vec::new();
    };
    let mut entries: Vec<JsonValue> = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Ok(revision) = stem.parse::<i64>() else {
            continue;
        };
        let snapshot = history_snapshot_path(dir, entry_id, revision);
        if !snapshot.is_file() {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(mut value) = JsonValue::parse(&text) else {
            continue;
        };
        if value.as_object().is_none() {
            continue;
        }
        let bytes = fs::metadata(&snapshot).map(|meta| meta.len()).unwrap_or(0);
        if let Some(obj) = value.as_object_mut() {
            obj.insert("entry_id".to_string(), JsonValue::String(entry_id.to_string()));
            obj.insert("revision".to_string(), JsonValue::from(revision));
            obj.insert("bytes".to_string(), JsonValue::from(bytes));
            obj.insert("format".to_string(), JsonValue::String("pixora".into()));
        }
        entries.push(value);
    }
    entries.sort_by(|a, b| {
        let ra = a.get("revision").and_then(JsonValue::as_i64).unwrap_or(0);
        let rb = b.get("revision").and_then(JsonValue::as_i64).unwrap_or(0);
        rb.cmp(&ra)
    });
    entries
}

fn remove_entry_files(app: &PixoraApp, entry_id: &str) {
    if let Some(journal) = &app.recovery {
        remove_files(&journal.dir, entry_id);
    }
}

fn sidecar_json(entry_id: &str, app: &PixoraApp, doc_id: &DocumentId) -> Option<JsonValue> {
    let entry = app.documents.get(doc_id)?;
    let snapshot = entry.engine.snapshot();
    let doc = snapshot.document();
    let modified_at_ms = app.now_ms();
    let mut obj = JsonValue::object([
        ("entry_id", entry_id.to_string().into()),
        ("document_id", doc_id.as_str().to_string().into()),
        ("title", doc.metadata.title.clone().unwrap_or_default().into()),
        ("revision", snapshot.revision().into()),
        ("modified_at_ms", (modified_at_ms as i64).into()),
        ("created_at_ms", (entry.created_at_ms as i64).into()),
        ("format", "pixora".into()),
    ]);
    if let Some(path) = &entry.source_path {
        obj.insert("source_path".to_string(), JsonValue::String(path.clone()));
    }
    Some(obj)
}

fn write_snapshot(app: &mut PixoraApp, doc_id: &DocumentId) -> CoreResult<()> {
    let Some(journal) = app.recovery.clone() else {
        return Ok(());
    };
    let Some(entry) = app.documents.get(doc_id) else {
        remove_files(&journal.dir, doc_id.as_str());
        return Ok(());
    };
    if !entry.engine.is_modified() {
        remove_files(&journal.dir, doc_id.as_str());
        return Ok(());
    }
    let snapshot = entry.engine.snapshot();
    let doc = snapshot.document();
    let options = PixoraWriteOptions {
        include_preview: false,
        include_thumbnail: false,
        include_extn: true,
    };
    let bytes = write_pixora(doc, &options)?;
    if bytes.len() as u64 > app.policy.limits.max_file_bytes {
        return Err(CoreError::limit_exceeded(
            "Recovery snapshot exceeds max_file_bytes limit",
        ));
    }
    let mut sidecar = sidecar_json(doc_id.as_str(), app, doc_id)
        .ok_or_else(|| journal_error("Recovery sidecar metadata could not be built"))?;
    if let Some(obj) = sidecar.as_object_mut() {
        obj.insert("bytes".to_string(), JsonValue::from(bytes.len() as u64));
    }
    // Archive the previous snapshot (if any) before replacing it so crash
    // recovery offers a bounded multi-revision history per document.
    let new_revision = sidecar.get("revision").and_then(JsonValue::as_i64).unwrap_or(0);
    if let Ok(old_text) = fs::read_to_string(sidecar_path(&journal.dir, doc_id.as_str())) {
        if let Ok(old_sidecar) = JsonValue::parse(&old_text) {
            let old_revision = old_sidecar
                .get("revision")
                .and_then(JsonValue::as_i64)
                .unwrap_or(0);
            if old_revision > 0 && old_revision != new_revision {
                let _ = archive_previous_snapshot(&journal.dir, doc_id.as_str(), old_revision);
            }
        }
    }
    write_atomic(&snapshot_path(&journal.dir, doc_id.as_str()), &bytes)
        .map_err(|error| journal_error(format!("Cannot write recovery snapshot: {error}")))?;
    write_atomic(
        &sidecar_path(&journal.dir, doc_id.as_str()),
        sidecar.to_json_string().as_bytes(),
    )
    .map_err(|error| journal_error(format!("Cannot write recovery sidecar: {error}")))?;
    Ok(())
}

/// Writes or clears the recovery entry for a document after a mutation/undo/redo.
/// Best-effort: journal I/O failures never fail the edit itself.
pub(crate) fn after_mutation(app: &mut PixoraApp, doc_id: &DocumentId) {
    if app.recovery.is_none() {
        return;
    }
    let _ = write_snapshot(app, doc_id);
}

/// Removes the recovery entry after save/close/discard.
pub(crate) fn on_saved_or_closed(app: &PixoraApp, doc_id: &DocumentId) {
    remove_entry_files(app, doc_id.as_str());
}

fn read_sidecar_file(sidecar_file: &Path, entry_id: &str) -> CoreResult<JsonValue> {
    let text = fs::read_to_string(sidecar_file).map_err(|_| not_found(entry_id))?;
    let value = JsonValue::parse(&text).map_err(|_| {
        CoreError::new(
            ErrorCode::FormatCorrupt,
            format!("Recovery sidecar for {entry_id} is not valid JSON"),
        )
    })?;
    if value.as_object().is_none() {
        return Err(CoreError::new(
            ErrorCode::FormatCorrupt,
            format!("Recovery sidecar for {entry_id} must be an object"),
        ));
    }
    Ok(value)
}

fn requested_revision(params: &JsonValue) -> CoreResult<Option<i64>> {
    match params.get("revision").filter(|value| !value.is_null()) {
        None => Ok(None),
        Some(value) => match value.as_i64() {
            Some(revision) if revision > 0 => Ok(Some(revision)),
            _ => Err(invalid_argument("revision must be a positive integer")),
        },
    }
}

/// Lists recovery journal entries, newest first.
pub(crate) fn list(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let limit = match params.get("limit").and_then(JsonValue::as_i64) {
        Some(value) if (1..=i64::from(app.policy.limits.max_page_size)).contains(&value) => value as usize,
        Some(_) => {
            return Err(invalid_argument(format!(
                "limit must be in 1..={}",
                app.policy.limits.max_page_size
            )))
        }
        None => app.policy.limits.max_page_size as usize,
    };
    let Some(journal) = app.recovery.as_ref() else {
        return Ok(JsonValue::object([("entries", JsonValue::array([]))]));
    };
    let mut entries: Vec<JsonValue> = Vec::new();
    if let Ok(read_dir) = fs::read_dir(&journal.dir) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if validate_entry_id(stem).is_err() || !snapshot_path(&journal.dir, stem).is_file() {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(value) = JsonValue::parse(&text) else {
                continue;
            };
            if value.as_object().is_none() {
                continue;
            }
            let snapshot = snapshot_path(&journal.dir, stem);
            let bytes = fs::metadata(&snapshot).map(|meta| meta.len()).unwrap_or(0);
            let mut item = value;
            let history = history_entries(&journal.dir, stem);
            if let Some(obj) = item.as_object_mut() {
                obj.insert("entry_id".to_string(), JsonValue::String(stem.to_string()));
                obj.insert("bytes".to_string(), JsonValue::from(bytes));
                obj.insert("format".to_string(), JsonValue::String("pixora".into()));
                obj.insert("history".to_string(), JsonValue::Array(history));
            }
            entries.push(item);
        }
    }
    entries.sort_by(|a, b| {
        let ma = a.get("modified_at_ms").and_then(JsonValue::as_i64).unwrap_or(0);
        let mb = b.get("modified_at_ms").and_then(JsonValue::as_i64).unwrap_or(1);
        mb.cmp(&ma).then_with(|| {
            let ia = a.get("entry_id").and_then(JsonValue::as_str).unwrap_or("");
            let ib = b.get("entry_id").and_then(JsonValue::as_str).unwrap_or("");
            ia.cmp(ib)
        })
    });
    entries.truncate(limit);
    Ok(JsonValue::object([("entries", JsonValue::Array(entries))]))
}

/// Restores a journal entry into a fresh live, unsaved document.
pub(crate) fn restore(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_CREATE)?;
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let entry_id = params
        .get("entry_id")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| invalid_argument("Missing required parameter 'entry_id'"))?
        .to_string();
    let journal_dir = match &app.recovery {
        Some(journal) => journal.dir.clone(),
        None => return Err(not_found(&entry_id)),
    };
    validate_entry_id(&entry_id)?;
    let revision = requested_revision(params)?;
    let (sidecar_file, snapshot_file, restored_revision) = match revision {
        Some(revision) => (
            history_sidecar_path(&journal_dir, &entry_id, revision),
            history_snapshot_path(&journal_dir, &entry_id, revision),
            Some(revision),
        ),
        None => (
            sidecar_path(&journal_dir, &entry_id),
            snapshot_path(&journal_dir, &entry_id),
            None,
        ),
    };
    let _sidecar = read_sidecar_file(&sidecar_file, &entry_id)?;
    let bytes = fs::read(&snapshot_file).map_err(|error| {
        if revision.is_some() && error.kind() == std::io::ErrorKind::NotFound {
            not_found(&entry_id)
        } else {
            CoreError::new(
                ErrorCode::FormatCorrupt,
                format!("Cannot read recovery snapshot {entry_id}: {error}"),
            )
        }
    })?;
    if bytes.len() as u64 > app.policy.limits.max_file_bytes {
        return Err(CoreError::limit_exceeded(
            "Recovery snapshot exceeds max_file_bytes limit",
        ));
    }
    let imported = read_pixora(&bytes, &app.policy, false).map_err(|error| {
        CoreError::new(
            ErrorCode::FormatCorrupt,
            format!("Recovery snapshot {entry_id} is corrupt: {}", error.message),
        )
    })?;
    let pseudo_path = format!("recovered/{entry_id}.pixora");
    let disk_state = FileDiskState {
        size: bytes.len() as u64,
        hash: crate::files::hash_bytes(&bytes),
    };
    let warnings = vec![JsonValue::object([
        ("code", "RECOVERY_JOURNAL_RESTORED".into()),
        (
            "message",
            "Document restored from the crash-recovery journal as unsaved".into(),
        ),
    ])];
    let mut data = crate::ops_files::remap_and_publish(
        app,
        &imported.model,
        &imported.contents,
        &pseudo_path,
        disk_state,
        "pixora",
        warnings,
        None,
        options,
        true,
        true,
    )?;
    let new_doc_id_str = data
        .get("document_id")
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string();
    let new_doc_id = DocumentId::parse(&new_doc_id_str)
        .map_err(|_| journal_error("Restored document id is not a valid DocumentId"))?;
    let now = app.now_ms();
    if let Ok(entry) = app.doc_mut(&new_doc_id) {
        entry.source_path = None;
        entry.source_format = None;
        entry.disk_state = None;
        entry.saved_revision = None;
        entry.modified_at_ms = now;
        entry.engine.mark_unsaved();
    }
    app.bump_context_seq();
    // The old journal entry is replaced by a new one bound to the fresh doc id.
    remove_files(&journal_dir, &entry_id);
    let _ = write_snapshot(app, &new_doc_id);
    if let Some(obj) = data.as_object_mut() {
        obj.insert("recovered".into(), true.into());
        obj.insert("recovery_entry_id".into(), entry_id.into());
        if let Some(revision) = restored_revision {
            obj.insert("recovery_revision".into(), revision.into());
        }
        obj.insert("no_change".into(), false.into());
        obj.remove("source_path");
    }
    Ok(data)
}

/// Discards a journal entry without restoring it.
pub(crate) fn discard(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
    let entry_id = params
        .get("entry_id")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| invalid_argument("Missing required parameter 'entry_id'"))?
        .to_string();
    let Some(journal) = app.recovery.as_ref() else {
        return Err(not_found(&entry_id));
    };
    validate_entry_id(&entry_id)?;
    let revision = requested_revision(params)?;
    if let Some(revision) = revision {
        let snapshot = history_snapshot_path(&journal.dir, &entry_id, revision);
        let sidecar = history_sidecar_path(&journal.dir, &entry_id, revision);
        if !snapshot.is_file() && !sidecar.is_file() {
            return Err(not_found(&entry_id));
        }
        let directory = journal.dir.clone();
        let _ = fs::remove_file(&snapshot);
        let _ = fs::remove_file(&sidecar);
        let _ = fs::remove_file(temp_path(&snapshot));
        let _ = fs::remove_file(temp_path(&sidecar));
        prune_history(&directory, &entry_id);
        return Ok(JsonValue::object([
            ("discarded", true.into()),
            ("entry_id", entry_id.into()),
            ("revision", revision.into()),
        ]));
    }
    let exists = sidecar_path(&journal.dir, &entry_id).is_file()
        || snapshot_path(&journal.dir, &entry_id).is_file()
        || history_dir(&journal.dir, &entry_id).is_dir();
    if !exists {
        return Err(not_found(&entry_id));
    }
    let directory = journal.dir.clone();
    remove_files(&directory, &entry_id);
    Ok(JsonValue::object([
        ("discarded", true.into()),
        ("entry_id", entry_id.into()),
    ]))
}

/// Removes stale `.tmp` files left by interrupted journal writes.
pub(crate) fn cleanup_temp_files(dir: &Path) {
    let remove_tmp = |directory: &Path| {
        if let Ok(read_dir) = fs::read_dir(directory) {
            for entry in read_dir.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) == Some("tmp") {
                    let _ = fs::remove_file(path);
                }
            }
        }
    };
    remove_tmp(dir);
    let history = dir.join("history");
    if let Ok(read_dir) = fs::read_dir(&history) {
        for entry in read_dir.flatten() {
            if entry.path().is_dir() {
                remove_tmp(&entry.path());
            }
        }
    }
}

/// Summary metadata helper used by hosts that cache recovery lists.
#[allow(dead_code)]
pub(crate) fn entries_by_id(app: &PixoraApp) -> BTreeMap<String, JsonValue> {
    let mut map = BTreeMap::new();
    if let Some(journal) = &app.recovery {
        if let Ok(read_dir) = fs::read_dir(&journal.dir) {
            for entry in read_dir.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
                    if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                        if let Ok(text) = fs::read_to_string(&path) {
                            if let Ok(value) = JsonValue::parse(&text) {
                                if value.as_object().is_some() {
                                    map.insert(stem.to_string(), value);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    map
}
