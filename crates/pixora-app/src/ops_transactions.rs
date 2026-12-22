//! Transaction control, Undo/Redo, history queries, `apply_operations` and
//! background task records.

use pixora_core::util::{
    CoreError, CoreResult, DocumentId, ErrorCode, HistoryEntryId, JsonValue, ToJson, TransactionId,
};

use crate::app::{
    dirty_summary_json, document_not_found, history_origin_to_json, lease_held_error, revision_conflict,
    PixoraApp,
};
use crate::events::EventCategory;
use crate::mutations;
use crate::params::{
    bool_or, field_error, missing, opt_i64, opt_str, parse_history_entry_id, parse_task_id,
    parse_transaction_id, parse_transaction_ref, req_str,
};
use crate::types::{scope, CallOptions, PrincipalKind, TaskRecord, TaskStatus, TxState};

fn inactive_tx_error(tx_id: &TransactionId, state: TxState) -> CoreError {
    match state {
        TxState::Expired => CoreError::new(
            ErrorCode::TransactionExpired,
            format!("Transaction {tx_id} has expired"),
        )
        .with_details(JsonValue::object([
            ("transaction_id", tx_id.as_str().into()),
            ("state", "expired".into()),
        ])),
        TxState::Revoked => CoreError::new(
            ErrorCode::LeaseRevoked,
            format!("Transaction {tx_id} was revoked"),
        )
        .with_details(JsonValue::object([
            ("transaction_id", tx_id.as_str().into()),
            ("state", "revoked".into()),
        ])),
        TxState::RolledBack => CoreError::new(
            ErrorCode::Conflict,
            format!("Transaction {tx_id} was rolled back"),
        )
        .with_details(JsonValue::object([
            ("transaction_id", tx_id.as_str().into()),
            ("state", "rolled_back".into()),
        ])),
        TxState::Committed => CoreError::new(
            ErrorCode::Conflict,
            format!("Transaction {tx_id} was already committed"),
        )
        .with_details(JsonValue::object([
            ("transaction_id", tx_id.as_str().into()),
            ("state", "committed".into()),
        ])),
        other => CoreError::new(
            ErrorCode::TransactionNotFound,
            format!("Transaction {tx_id} is not active ({})", other.as_str()),
        )
        .with_details(JsonValue::object([
            ("transaction_id", tx_id.as_str().into()),
            ("state", other.as_str().into()),
        ])),
    }
}

fn require_active_transaction<'a>(
    app: &'a mut PixoraApp,
    tx_id: &TransactionId,
    principal_id: &str,
) -> CoreResult<(DocumentId, &'a mut crate::app::DocumentEntry)> {
    let Some(record) = app.transactions.get(tx_id) else {
        return Err(CoreError::new(
            ErrorCode::TransactionNotFound,
            format!("Transaction {tx_id} not found"),
        )
        .with_details(JsonValue::object([
            ("entity", "transaction".into()),
            ("id", tx_id.as_str().into()),
            ("transaction_id", tx_id.as_str().into()),
        ])));
    };
    let doc_id = record.document_id.clone();
    let record_state = record.state;
    if record.principal_id != principal_id {
        return Err(CoreError::new(
            ErrorCode::TransactionNotOwner,
            "Transaction belongs to another principal",
        )
        .with_details(JsonValue::object([("transaction_id", tx_id.as_str().into())])));
    }
    let doc = app
        .documents
        .get_mut(&doc_id)
        .ok_or_else(|| document_not_found(&doc_id))?;
    if !doc.active.as_ref().is_some_and(|a| &a.id == tx_id) {
        return Err(inactive_tx_error(tx_id, record_state));
    }
    Ok((doc_id, doc))
}

fn renew_transaction(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
    let tx_id = parse_transaction_ref(params)?;
    let Some(record) = app.transactions.get(&tx_id).cloned() else {
        return Err(CoreError::new(
            ErrorCode::TransactionNotFound,
            format!("Transaction {tx_id} not found"),
        )
        .with_details(JsonValue::object([
            ("entity", "transaction".into()),
            ("id", tx_id.as_str().into()),
        ])));
    };
    if record.principal_id != options.principal.id {
        return Err(CoreError::new(
            ErrorCode::TransactionNotOwner,
            "Transaction belongs to another principal",
        )
        .with_details(JsonValue::object([("transaction_id", tx_id.as_str().into())])));
    }
    let now = app.now_ms();
    let max_lifetime = app.policy.transactions.max_lifetime_ms;
    let t_policy = app.policy.transactions.clone();
    let ttl_param = opt_i64(params, "ttl_ms")?;
    let doc_id = record.document_id.clone();
    let doc = app.doc_mut(&doc_id)?;
    let Some(active) = doc.active.as_mut().filter(|a| a.id == tx_id) else {
        return Err(inactive_tx_error(&tx_id, record.state));
    };
    let ttl = match ttl_param {
        Some(value) if value >= 0 => value as u64,
        Some(_) => {
            return Err(CoreError::new(
                ErrorCode::ValueOutOfRange,
                "ttl_ms must be non-negative",
            ));
        }
        None => active.ttl_ms,
    };
    if ttl < t_policy.min_ttl_ms || ttl > t_policy.max_ttl_ms {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            format!(
                "ttl_ms must be in {}..={}",
                t_policy.min_ttl_ms, t_policy.max_ttl_ms
            ),
        ));
    }
    let limit = active.created_at_ms + max_lifetime;
    if now >= limit {
        return Err(CoreError::limit_exceeded(
            "Transaction reached its maximum lifetime and cannot be renewed",
        )
        .with_details(JsonValue::object([
            ("limit", max_lifetime.into()),
            ("transaction_id", tx_id.as_str().into()),
        ])));
    }
    let expires_at = (now + ttl).min(limit);
    active.ttl_ms = ttl;
    active.expires_at_ms = expires_at;
    active.last_used_ms = now;
    let base_revision = active.base_revision;
    if let Some(record) = app.transactions.get_mut(&tx_id) {
        record.expires_at_ms = expires_at;
    }
    app.bump_context_seq();
    Ok(JsonValue::object([
        ("transaction_id", tx_id.as_str().to_string().into()),
        ("document_id", doc_id.as_str().to_string().into()),
        ("base_revision", base_revision.into()),
        ("expires_at", expires_at.into()),
    ]))
}

fn begin_transaction(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    let doc_id = app.doc_id_from_params(params, true)?;
    let label = opt_str(params, "label")?.map(str::to_string);
    let ttl_ms = match opt_i64(params, "ttl_ms")? {
        Some(value) if value >= 0 => Some(value as u64),
        Some(_) => {
            return Err(CoreError::new(
                ErrorCode::ValueOutOfRange,
                "ttl_ms must be non-negative",
            ));
        }
        None => None,
    };
    let renew_on_use = bool_or(params, "renew_on_use", true)?;
    let expected = PixoraApp::combine_expected_revision(params, options)?;
    if let Some(context_id) = app.combine_context_id(params, options)? {
        // Validate ownership/existence of an explicitly requested context up-front.
        app.context_for(&options.principal, &doc_id, Some(&context_id))?;
    }
    let (tx_id, base_revision, expires_at, label) =
        app.start_transaction_internal(&doc_id, &options.principal, label, ttl_ms, expected, renew_on_use)?;
    Ok(JsonValue::object([
        ("transaction_id", tx_id.as_str().to_string().into()),
        ("document_id", doc_id.as_str().to_string().into()),
        ("base_revision", base_revision.into()),
        ("revision", base_revision.into()),
        ("expires_at", expires_at.into()),
        ("label", label.into()),
        ("state", "open".into()),
        ("no_change", false.into()),
        (
            "lease",
            JsonValue::object([
                ("holder_kind", options.principal.kind.as_str().into()),
                ("expires_at", expires_at.into()),
            ]),
        ),
    ]))
}

fn commit_transaction(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
    let tx_id = parse_transaction_ref(params)?;
    let label = opt_str(params, "label")?.map(str::to_string);
    let expected = PixoraApp::combine_expected_revision(params, options)?;
    app.commit_transaction_internal(&tx_id, &options.principal, options, label, expected)
}

fn rollback_transaction(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
    let tx_id = parse_transaction_ref(params)?;
    app.rollback_transaction_internal(&tx_id, &options.principal)
}

fn transaction_status(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    if let Some(raw) = opt_str(params, "transaction_id")? {
        let tx_id = parse_transaction_id(raw)?;
        let record = app.transactions.get(&tx_id).cloned().ok_or_else(|| {
            CoreError::new(
                ErrorCode::TransactionNotFound,
                format!("Transaction {tx_id} not found"),
            )
            .with_details(JsonValue::object([
                ("entity", "transaction".into()),
                ("id", tx_id.as_str().into()),
            ]))
        })?;
        let is_owner = record.principal_id == options.principal.id;
        let mut obj = JsonValue::object([
            ("transaction_id", tx_id.as_str().to_string().into()),
            ("document_id", record.document_id.as_str().to_string().into()),
            ("state", record.state.as_str().into()),
            ("base_revision", record.base_revision.into()),
            ("label", record.label.clone().into()),
            (
                "holder",
                JsonValue::object([
                    ("kind", record.holder_kind.as_str().into()),
                    ("principal_id", record.principal_id.clone().into()),
                ]),
            ),
        ]);
        if let Some(doc) = app.documents.get(&record.document_id) {
            if let Some(active) = doc.active.as_ref().filter(|a| a.id == tx_id) {
                obj.insert("expires_at", active.expires_at_ms);
                if is_owner {
                    let staged = active.scope.mutator().map(|m| {
                        JsonValue::object([
                            ("operations", m.command_count().into()),
                            ("bytes", m.staging_bytes().into()),
                            ("has_changes", m.has_changes().into()),
                        ])
                    });
                    if let Some(staged) = staged {
                        obj.insert("staged", staged);
                    }
                    obj.insert("expires_at", active.expires_at_ms);
                    let revision = doc.engine.snapshot().revision();
                    obj.insert("revision".to_string(), JsonValue::from(revision));
                }
            }
        }
        return Ok(obj);
    }
    let doc_id = app.doc_id_from_params(params, true)?;
    let doc = app.doc(&doc_id)?;
    let revision = doc.engine.snapshot().revision();
    if let Some(active) = doc.active.as_ref() {
        let is_owner = active.principal_id == options.principal.id;
        let mut obj = JsonValue::object([
            ("document_id", doc_id.as_str().to_string().into()),
            ("transaction_id", active.id.as_str().to_string().into()),
            ("state", active.state.as_str().into()),
            ("base_revision", active.base_revision.into()),
            ("expires_at", active.expires_at_ms.into()),
            ("label", active.label.clone().into()),
            (
                "holder",
                JsonValue::object([
                    ("kind", active.holder_kind.as_str().into()),
                    ("principal_id", active.principal_id.clone().into()),
                ]),
            ),
            ("revision", revision.into()),
        ]);
        if is_owner {
            if let Some(m) = active.scope.mutator() {
                obj.insert(
                    "staged",
                    JsonValue::object([
                        ("operations", m.command_count().into()),
                        ("bytes", m.staging_bytes().into()),
                        ("has_changes", m.has_changes().into()),
                    ]),
                );
            }
        }
        Ok(obj)
    } else {
        Ok(JsonValue::object([
            ("document_id", doc_id.as_str().to_string().into()),
            ("transaction_id", JsonValue::Null),
            ("state", "none".into()),
            ("revision", revision.into()),
        ]))
    }
}

fn revoke_write_lease(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::LEASE_REVOKE)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let tx_id = match opt_str(params, "transaction_id")? {
        Some(raw) => Some(parse_transaction_id(raw)?),
        None => None,
    };
    let reason = opt_str(params, "reason")?.map(str::to_string);
    app.revoke_write_lease_internal(&doc_id, &options.principal, tx_id, reason)
}

fn check_undo_lease(app: &PixoraApp, doc_id: &DocumentId, principal_id: &str) -> CoreResult<()> {
    if let Some(active) = app.doc(doc_id)?.active.as_ref() {
        if active.principal_id == principal_id {
            return Err(CoreError::new(
                ErrorCode::TransactionActive,
                "Undo/Redo is not available inside an explicit transaction",
            )
            .with_details(JsonValue::object([
                ("transaction_id", active.id.as_str().into()),
                ("document_id", doc_id.as_str().into()),
            ])));
        }
        return Err(lease_held_error(active));
    }
    Ok(())
}

fn undo_redo(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
    direction: &str,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    if !app.documents.contains_key(&doc_id) {
        return Err(document_not_found(&doc_id));
    }
    check_undo_lease(app, &doc_id, &options.principal.id)?;
    let expected = PixoraApp::combine_expected_revision(params, options)?;
    let current_revision = app.doc(&doc_id)?.engine.snapshot().revision();
    if let Some(expected) = expected {
        if expected != current_revision {
            return Err(revision_conflict(current_revision, expected));
        }
    }
    let redo_entry = if direction == "redo" {
        match opt_str(params, "entry_id")? {
            Some(raw) => Some(parse_history_entry_id(raw)?),
            None => None,
        }
    } else {
        None
    };
    let now = app.now_ms();
    let doc = app.documents.get_mut(&doc_id).expect("checked");
    let outcome = match direction {
        "undo" => doc.engine.undo()?,
        "redo" => match &redo_entry {
            Some(entry_id) => doc.engine.redo_to(entry_id)?,
            None => doc.engine.redo()?,
        },
        _ => unreachable!(),
    };
    doc.modified_at_ms = now;
    let snapshot_rev = doc.engine.snapshot().revision();
    let can_undo = doc.engine.can_undo();
    let can_redo = doc.engine.can_redo();
    let is_modified = doc.engine.is_modified();
    let label_entry = doc
        .engine
        .history()
        .entry(&outcome.entry_id)
        .map(|e| e.label.clone());
    let dirty = dirty_summary_json(&outcome.dirty);
    app.render.invalidate_dirty(&doc_id, &outcome.dirty);
    app.events.emit(
        "UndoRedoApplied",
        EventCategory::Document,
        now,
        Some(doc_id.clone()),
        Some(outcome.revision),
        None,
        None,
        JsonValue::object([
            ("direction", direction.into()),
            ("entry_id", outcome.entry_id.as_str().to_string().into()),
            ("dirty", dirty.clone()),
        ]),
    );
    let _ = snapshot_rev;
    let mut data = JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", outcome.revision.into()),
        ("direction", direction.into()),
        ("entry_id", outcome.entry_id.as_str().to_string().into()),
        ("can_undo", can_undo.into()),
        ("can_redo", can_redo.into()),
        ("is_modified", is_modified.into()),
        ("dirty", dirty),
        ("no_change", false.into()),
    ]);
    if let Some(label) = label_entry {
        data.insert("label", label);
    }
    crate::recovery::after_mutation(app, &doc_id);
    Ok(data)
}

fn history_state_json(app: &PixoraApp, doc_id: &DocumentId) -> CoreResult<JsonValue> {
    let doc = app.doc(doc_id)?;
    let tree = doc.engine.history();
    let current = tree.current_entry_id().cloned();
    let redo_entry = tree.redo_target().cloned();
    Ok(JsonValue::object([
        (
            "current_entry_id",
            current
                .as_ref()
                .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
        ),
        ("can_undo", tree.current_entry_id().is_some().into()),
        ("can_redo", redo_entry.is_some().into()),
        (
            "redo_entry_id",
            redo_entry
                .as_ref()
                .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
        ),
        ("undo_depth", tree.current_depth().into()),
        ("is_modified", doc.engine.is_modified().into()),
        ("history_truncated", doc.engine.stats().truncated.into()),
        (
            "saved_entry_id",
            doc.engine
                .saved_state()
                .entry_id
                .as_ref()
                .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
        ),
        ("saved_lost", doc.engine.saved_state().lost.into()),
    ]))
}

fn undo_redo_state(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let revision = app.doc(&doc_id)?.engine.snapshot().revision();
    let state = history_state_json(app, &doc_id)?;
    Ok(JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", revision.into()),
        ("state", state),
    ]))
}

fn get_history(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let limit = opt_i64(params, "limit")?.unwrap_or(i64::from(app.policy.limits.default_page_size));
    let max_page = i64::from(app.policy.limits.max_page_size);
    if limit < 1 || limit > max_page {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            format!("limit must be in 1..={max_page}"),
        ));
    }
    let doc = app.doc(&doc_id)?;
    let tree = doc.engine.history();
    let current = tree.current_entry_id().cloned();
    let cursor_token = current
        .as_ref()
        .map_or_else(|| "initial".to_string(), |id| id.as_str().to_string());
    let offset = match opt_str(params, "cursor")? {
        Some(cursor) => {
            let Some(rest) = cursor.strip_prefix("h:") else {
                return Err(field_error("cursor", "Malformed history cursor"));
            };
            let Some((token, offset_raw)) = rest.rsplit_once(':') else {
                return Err(field_error("cursor", "Malformed history cursor"));
            };
            if token != cursor_token {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    "History cursor is stale; re-read the history",
                )
                .with_details(JsonValue::object([("cursor", cursor.into())])));
            }
            offset_raw
                .parse::<usize>()
                .map_err(|_| field_error("cursor", "Malformed history cursor offset"))?
        }
        None => 0,
    };
    // Walk from current entry to the root (newest -> oldest).
    let mut chain = Vec::new();
    let mut cursor = current.clone();
    let mut guard = 0usize;
    while let Some(entry_id) = cursor {
        guard += 1;
        if guard > tree.len() + 1 {
            break;
        }
        let Some(entry) = tree.entry(&entry_id) else {
            break;
        };
        chain.push(entry);
        cursor = entry.parent_id.clone();
    }
    let total = chain.len();
    let page: Vec<JsonValue> = chain
        .iter()
        .skip(offset)
        .take(limit as usize)
        .map(|entry| {
            let mut obj = JsonValue::object([
                ("id", entry.id.as_str().to_string().into()),
                (
                    "parent_id",
                    entry
                        .parent_id
                        .as_ref()
                        .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
                ),
                ("label", entry.label.clone().into()),
                ("origin", history_origin_to_json(&entry.origin)),
                ("revision_after", entry.revision_after.into()),
                ("created_at", entry.created_at_ms.into()),
                ("updated_at", entry.updated_at_ms.into()),
                ("affects_content", entry.affects_content.into()),
                ("contains_pixel_changes", entry.contains_pixel_changes.into()),
                ("memory_bytes", entry.memory_bytes.into()),
                (
                    "current",
                    current.as_ref().is_some_and(|id| id == &entry.id).into(),
                ),
                (
                    "has_redo_branch",
                    (!tree.children_of(Some(&entry.id)).is_empty()).into(),
                ),
                ("change_count", entry.changes.len().into()),
            ]);
            if let Some(summary) = entry.summary.bounds {
                obj.insert("bounds", pixora_core::util::ToJson::to_json(&summary));
            }
            obj
        })
        .collect();
    let next_cursor = if offset + page.len() < total {
        Some(format!("h:{cursor_token}:{}", offset + page.len()))
    } else {
        None
    };
    let mut data = JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", doc.engine.snapshot().revision().into()),
        ("state", history_state_json(app, &doc_id)?),
        ("entries", JsonValue::Array(page)),
    ]);
    if let Some(next) = next_cursor {
        data.insert("next_cursor", next);
    }
    Ok(data)
}

fn task_error_json(error: &CoreError) -> JsonValue {
    error.to_json()
}

fn task_json(task: &TaskRecord, include_result: bool) -> JsonValue {
    let mut obj = JsonValue::object([
        ("task_id", task.id.as_str().to_string().into()),
        ("kind", task.kind.clone().into()),
        ("status", task.status.as_str().into()),
        ("created_at", task.created_at_ms.into()),
        ("cancellable", task.cancellable.into()),
        (
            "document_ids",
            JsonValue::array(
                task.document_ids
                    .iter()
                    .map(|id| JsonValue::String(id.as_str().to_string())),
            ),
        ),
        (
            "history_entry_ids",
            JsonValue::array(
                task.history_entry_ids
                    .iter()
                    .map(|id| JsonValue::String(id.clone())),
            ),
        ),
        (
            "artifacts",
            JsonValue::array(task.artifact_ids.iter().map(|id| JsonValue::String(id.clone()))),
        ),
    ]);
    if let Some(label) = &task.label {
        obj.insert("label", label.clone());
    }
    if let Some(started) = task.started_at_ms {
        obj.insert("started_at", started);
    }
    if let Some(finished) = task.finished_at_ms {
        obj.insert("finished_at", finished);
    }
    if let Some(progress) = &task.progress {
        obj.insert("progress", progress.clone());
    }
    if include_result {
        if let Some(result) = &task.result {
            obj.insert("result", result.clone());
        }
    }
    if let Some(error) = &task.error {
        obj.insert("error", task_error_json(error));
    }
    obj
}

fn can_view_task(options: &CallOptions, task: &TaskRecord) -> bool {
    matches!(options.principal.kind, PrincipalKind::Ui | PrincipalKind::System)
        || task.principal_id == options.principal.id
}

fn get_task_status(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let task_id = parse_task_id(req_str(params, "task_id")?)?;
    let Some(task) = app.tasks.get(&task_id) else {
        return Err(
            CoreError::new(ErrorCode::TaskNotFound, format!("Task {task_id} not found")).with_details(
                JsonValue::object([("entity", "task".into()), ("id", task_id.as_str().into())]),
            ),
        );
    };
    if !can_view_task(options, task) {
        return Err(CoreError::new(
            ErrorCode::PermissionDenied,
            "Task belongs to another principal",
        ));
    }
    let include_result = bool_or(params, "include_result", true)?;
    Ok(task_json(task, include_result))
}

fn cancel_task(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
    let task_id = parse_task_id(req_str(params, "task_id")?)?;
    let now = app.now_ms();
    let Some(task) = app.tasks.get_mut(&task_id) else {
        return Err(CoreError::new(
            ErrorCode::TaskNotFound,
            format!("Task {task_id} not found"),
        ));
    };
    if !can_view_task(options, task) {
        return Err(CoreError::new(
            ErrorCode::PermissionDenied,
            "Task belongs to another principal",
        ));
    }
    if task.status.is_terminal() || !task.cancellable {
        return Err(CoreError::new(
            ErrorCode::TaskNotCancellable,
            format!(
                "Task {task_id} cannot be cancelled in status {}",
                task.status.as_str()
            ),
        )
        .with_details(JsonValue::object([
            ("task_id", task_id.as_str().into()),
            ("status", task.status.as_str().into()),
        ])));
    }
    task.status = TaskStatus::Cancelled;
    task.cancellable = false;
    task.finished_at_ms = Some(now);
    app.events.emit(
        "TaskCompleted",
        EventCategory::Task,
        now,
        None,
        None,
        None,
        Some(task_id.clone()),
        JsonValue::object([("status", "cancelled".into())]),
    );
    Ok(JsonValue::object([
        ("task_id", task_id.as_str().to_string().into()),
        ("cancel_requested", true.into()),
        ("status", "cancelled".into()),
    ]))
}

fn list_tasks(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let limit = opt_i64(params, "limit")?.unwrap_or(i64::from(app.policy.limits.default_page_size));
    let max_page = i64::from(app.policy.limits.max_page_size);
    if limit < 1 || limit > max_page {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            format!("limit must be in 1..={max_page}"),
        ));
    }
    let offset = match opt_str(params, "cursor")? {
        Some(cursor) => cursor
            .strip_prefix("o:")
            .and_then(|v| v.parse::<usize>().ok())
            .ok_or_else(|| field_error("cursor", "Malformed task cursor"))?,
        None => 0,
    };
    let status_filter = opt_str(params, "status")?;
    let doc_filter = match opt_str(params, "document_id")? {
        Some(raw) => Some(app.resolve_doc_id(raw)?),
        None => None,
    };
    let tasks: Vec<&TaskRecord> = app
        .tasks
        .values()
        .filter(|task| can_view_task(options, task))
        .filter(|task| status_filter.is_none_or(|s| task.status.as_str() == s))
        .filter(|task| doc_filter.as_ref().is_none_or(|d| task.document_ids.contains(d)))
        .collect();
    let total = tasks.len();
    let page: Vec<JsonValue> = tasks
        .iter()
        .skip(offset)
        .take(limit as usize)
        .map(|task| task_json(task, false))
        .collect();
    let mut data = JsonValue::object([("tasks", JsonValue::Array(page))]);
    if offset
        + data
            .get("tasks")
            .and_then(JsonValue::as_array)
            .map_or(0, |a| a.len())
        < total
    {
        let next = offset
            + data
                .get("tasks")
                .and_then(JsonValue::as_array)
                .map_or(0, |a| a.len());
        data.insert("next_cursor", format!("o:{next}"));
    }
    Ok(data)
}

// ----------------------------------------------------------------------
// apply_operations
// ----------------------------------------------------------------------

struct PlanOp {
    op: String,
    params: JsonValue,
}

fn parse_plan(app: &PixoraApp, params: &JsonValue) -> CoreResult<Vec<PlanOp>> {
    let items = match params.get("operations") {
        Some(JsonValue::Array(items)) => items,
        Some(_) => return Err(field_error("operations", "operations must be an array")),
        None => return Err(missing("operations")),
    };
    if items.is_empty() {
        return Err(field_error("operations", "operations must not be empty"));
    }
    let max_ops = app.policy.limits.max_plan_operations as usize;
    if items.len() > max_ops {
        return Err(CoreError::limit_exceeded(format!(
            "Plan contains {} operations, limit is {max_ops}",
            items.len()
        ))
        .with_details(JsonValue::object([
            ("limit", (max_ops as u64).into()),
            ("actual", (items.len() as u64).into()),
        ])));
    }
    let mut plan = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        if item.as_object().is_none() {
            return Err(field_error(
                "operations",
                format!("operations[{index}] must be an object"),
            ));
        }
        let op = item
            .get("op")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| field_error("operations", format!("operations[{index}].op must be a string")))?
            .to_string();
        let inner = match item.get("params") {
            None | Some(JsonValue::Null) => JsonValue::empty_object(),
            Some(value @ JsonValue::Object(_)) => value.clone(),
            Some(_) => {
                return Err(field_error(
                    "operations",
                    format!("operations[{index}].params must be an object"),
                ));
            }
        };
        for forbidden in [
            "document_id",
            "transaction_id",
            "expected_revision",
            "idempotency_key",
            "context_id",
        ] {
            if inner.get(forbidden).is_some() && !inner.get(forbidden).is_some_and(JsonValue::is_null) {
                return Err(field_error(
                    forbidden,
                    format!("operations[{index}].params must not contain '{forbidden}'"),
                )
                .with_details(JsonValue::object([
                    ("operation_index", index.into()),
                    ("field", forbidden.into()),
                ])));
            }
        }
        if !mutations::is_mutation_op(&op) {
            let error = CoreError::new(
                ErrorCode::UnsupportedOperation,
                format!("Operation '{op}' is not allowed inside apply_operations"),
            )
            .with_details(JsonValue::object([
                ("operation_index", index.into()),
                ("op", op.clone().into()),
            ]));
            return Err(error);
        }
        plan.push(PlanOp { op, params: inner });
    }
    Ok(plan)
}

fn plan_error(error: CoreError, index: usize, completed: usize, op: &str, doc_id: &DocumentId) -> CoreError {
    let details = error.details.clone().unwrap_or_else(JsonValue::empty_object);
    let mut details = match details {
        JsonValue::Object(map) => JsonValue::Object(map),
        _ => JsonValue::empty_object(),
    };
    details.insert("operation_index", index as u64);
    details.insert("completed_count", completed as u64);
    details.insert("rolled_back", true);
    details.insert("op", op.to_string());
    details.insert("document_id", doc_id.as_str().to_string());
    let mut error = CoreError {
        details: Some(details),
        ..error
    };
    if matches!(
        error.code,
        ErrorCode::RevisionConflict | ErrorCode::WriteLeaseHeld
    ) {
        error.retryable = true;
    }
    error
}

fn insert_result_fields(data: &mut JsonValue, revision: u64, undo_entry_id: Option<&HistoryEntryId>) {
    if let Some(obj) = data.as_object_mut() {
        obj.insert("revision".to_string(), revision.into());
        obj.insert(
            "undo_entry_id".to_string(),
            undo_entry_id.map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
        );
    }
}

fn apply_operations(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    if !app.documents.contains_key(&doc_id) {
        return Err(document_not_found(&doc_id));
    }
    let plan = parse_plan(app, params)?;
    let atomic = bool_or(params, "atomic", true)?;
    let stop_on_error = bool_or(params, "stop_on_error", true)?;
    let background = bool_or(params, "background", false)?;
    let label = opt_str(params, "label")?.map(str::to_string);
    let tx_id = app.combine_tx_id(params, options)?;
    let context_id = app.combine_context_id(params, options)?;
    let expected = PixoraApp::combine_expected_revision(params, options)?;
    if !atomic && tx_id.is_some() {
        return Err(field_error(
            "atomic",
            "atomic=false cannot be combined with an explicit transaction_id",
        ));
    }
    // Background execution runs the plan in-process and records the result in a task.
    if background {
        let task_id = app.ids.next_task_id();
        let now = app.now_ms();
        let result = apply_operations_inner(
            app,
            &doc_id,
            &plan,
            atomic,
            stop_on_error,
            label.clone(),
            tx_id.clone(),
            context_id.clone(),
            expected,
            options,
        );
        let (status, result_data, error) = match result {
            Ok(data) => (TaskStatus::Completed, Some(data), None),
            Err(error) => (TaskStatus::Failed, None, Some(error)),
        };
        let history_entry_ids = result_data
            .as_ref()
            .and_then(|d| d.get("undo_entry_id"))
            .and_then(JsonValue::as_str)
            .map(|id| vec![id.to_string()])
            .unwrap_or_default();
        let task = TaskRecord {
            id: task_id.clone(),
            principal_id: options.principal.id.clone(),
            kind: "apply_operations".to_string(),
            label,
            status,
            created_at_ms: now,
            started_at_ms: Some(now),
            finished_at_ms: Some(app.now_ms()),
            progress: None,
            document_ids: vec![doc_id.clone()],
            history_entry_ids,
            artifact_ids: Vec::new(),
            result: result_data,
            error,
            cancellable: false,
        };
        app.tasks.insert(task_id.clone(), task);
        let ts = app.now_ms();
        app.events.emit(
            "TaskCompleted",
            EventCategory::Task,
            ts,
            None,
            None,
            None,
            Some(task_id.clone()),
            JsonValue::object([("status", status.as_str().into())]),
        );
        return Ok(JsonValue::object([
            ("accepted", true.into()),
            ("task_id", task_id.as_str().to_string().into()),
            ("status", status.as_str().into()),
            ("document_id", doc_id.as_str().to_string().into()),
            ("no_change", false.into()),
        ]));
    }
    apply_operations_inner(
        app,
        &doc_id,
        &plan,
        atomic,
        stop_on_error,
        label,
        tx_id,
        context_id,
        expected,
        options,
    )
}

#[allow(clippy::too_many_arguments)]
fn apply_operations_inner(
    app: &mut PixoraApp,
    doc_id: &DocumentId,
    plan: &[PlanOp],
    atomic: bool,
    stop_on_error: bool,
    label: Option<String>,
    tx_id: Option<TransactionId>,
    context_id: Option<pixora_core::util::ContextId>,
    expected: Option<u64>,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    if atomic {
        apply_atomic(app, doc_id, plan, label, tx_id, context_id, expected, options)
    } else {
        apply_non_atomic(app, doc_id, plan, stop_on_error, context_id, expected, options)
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_atomic(
    app: &mut PixoraApp,
    doc_id: &DocumentId,
    plan: &[PlanOp],
    label: Option<String>,
    tx_id: Option<TransactionId>,
    context_id: Option<pixora_core::util::ContextId>,
    expected: Option<u64>,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    // Case 1: join an existing explicit transaction (no commit here).
    if let Some(tx_id) = tx_id {
        let (tx_doc_id, doc) = require_active_transaction(app, &tx_id, &options.principal.id)?;
        if &tx_doc_id != doc_id {
            return Err(field_error(
                "transaction_id",
                "Transaction belongs to another document",
            ));
        }
        let current_revision = doc.engine.snapshot().revision();
        if let Some(expected) = expected {
            if expected != current_revision {
                return Err(revision_conflict(current_revision, expected));
            }
        }
        let env = app.op_env(&options.principal, doc_id, context_id.as_ref())?;
        let Some(mut active) = app.documents.get_mut(doc_id).and_then(|doc| doc.active.take()) else {
            return Err(CoreError::new(
                ErrorCode::TransactionExpired,
                "Transaction is not active",
            ));
        };
        let mut results = Vec::with_capacity(plan.len());
        for (index, step) in plan.iter().enumerate() {
            let result = {
                let mutator = active.scope.mutator_mut()?;
                mutations::apply(&env, mutator, &step.op, &step.params)
            };
            match result {
                Ok(data) => results.push(JsonValue::object([
                    ("index", index.into()),
                    ("op", step.op.clone().into()),
                    ("ok", true.into()),
                    ("data", data),
                ])),
                Err(error) => {
                    // Atomic plan failure rolls back the entire transaction.
                    drop(active);
                    let now = app.now_ms();
                    if let Some(record) = app.transactions.get_mut(&tx_id) {
                        record.state = TxState::RolledBack;
                        record.expires_at_ms = now;
                    }
                    app.events.emit(
                        "TransactionRolledBack",
                        EventCategory::Transaction,
                        now,
                        Some(doc_id.clone()),
                        Some(current_revision),
                        Some(tx_id.clone()),
                        None,
                        JsonValue::object([("reason", "plan_failed".into())]),
                    );
                    app.events.emit(
                        "DocumentLeaseChanged",
                        EventCategory::Document,
                        now,
                        Some(doc_id.clone()),
                        Some(current_revision),
                        Some(tx_id.clone()),
                        None,
                        JsonValue::object([("holder_kind", JsonValue::Null), ("released", true.into())]),
                    );
                    app.bump_context_seq();
                    return Err(plan_error(error, index, index, &step.op, doc_id));
                }
            }
        }
        let new_state = if active.scope.mutator().is_some_and(|m| m.has_changes()) {
            TxState::Staging
        } else {
            TxState::Open
        };
        active.state = new_state;
        if let Some(doc) = app.documents.get_mut(doc_id) {
            doc.active = Some(active);
        }
        if let Some(record) = app.transactions.get_mut(&tx_id) {
            record.state = new_state;
        }
        app.bump_context_seq();
        return Ok(JsonValue::object([
            ("document_id", doc_id.as_str().to_string().into()),
            ("transaction_id", tx_id.as_str().to_string().into()),
            ("atomic", true.into()),
            ("completed", results.len().into()),
            ("failed_count", 0i64.into()),
            ("revision", current_revision.into()),
            ("undo_entry_id", JsonValue::Null),
            ("no_change", (new_state == TxState::Open).into()),
            ("results", JsonValue::Array(results)),
        ]));
    }
    // Case 2: own transaction, committed at the end.
    let (own_tx, base_revision, _, _) = app.start_transaction_internal(
        doc_id,
        &options.principal,
        Some(label.clone().unwrap_or_else(|| "apply_operations".to_string())),
        None,
        expected,
        true,
    )?;
    let env = app.op_env(&options.principal, doc_id, context_id.as_ref())?;
    let Some(mut active) = app.documents.get_mut(doc_id).and_then(|doc| doc.active.take()) else {
        return Err(CoreError::new(
            ErrorCode::InternalError,
            "Newly started transaction is missing",
        ));
    };
    let mut results = Vec::with_capacity(plan.len());
    for (index, step) in plan.iter().enumerate() {
        let result = {
            let mutator = active.scope.mutator_mut()?;
            mutations::apply(&env, mutator, &step.op, &step.params)
        };
        match result {
            Ok(data) => results.push((step.op.clone(), data)),
            Err(error) => {
                drop(active);
                let now = app.now_ms();
                if let Some(record) = app.transactions.get_mut(&own_tx) {
                    record.state = TxState::RolledBack;
                    record.expires_at_ms = now;
                }
                app.events.emit(
                    "TransactionRolledBack",
                    EventCategory::Transaction,
                    now,
                    Some(doc_id.clone()),
                    Some(base_revision),
                    Some(own_tx.clone()),
                    None,
                    JsonValue::object([("reason", "plan_failed".into())]),
                );
                app.events.emit(
                    "DocumentLeaseChanged",
                    EventCategory::Document,
                    now,
                    Some(doc_id.clone()),
                    Some(base_revision),
                    Some(own_tx.clone()),
                    None,
                    JsonValue::object([("holder_kind", JsonValue::Null), ("released", true.into())]),
                );
                return Err(plan_error(error, index, index, &step.op, doc_id));
            }
        }
    }
    active.state = if active.scope.mutator().is_some_and(|m| m.has_changes()) {
        TxState::Staging
    } else {
        TxState::Open
    };
    if let Some(doc) = app.documents.get_mut(doc_id) {
        doc.active = Some(active);
    }
    if let Some(record) = app.transactions.get_mut(&own_tx) {
        record.state = TxState::Staging;
    }
    let commit_data = app.commit_transaction_internal(&own_tx, &options.principal, options, label, None)?;
    let revision = commit_data
        .get("revision")
        .and_then(JsonValue::as_i64)
        .unwrap_or(base_revision as i64) as u64;
    let undo_entry = commit_data
        .get("undo_entry_id")
        .and_then(JsonValue::as_str)
        .and_then(|s| HistoryEntryId::parse(s).ok());
    let no_change = commit_data
        .get("no_change")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    let result_items: Vec<JsonValue> = results
        .into_iter()
        .enumerate()
        .map(|(index, (op, mut data))| {
            insert_result_fields(&mut data, revision, undo_entry.as_ref());
            JsonValue::object([
                ("index", index.into()),
                ("op", op.into()),
                ("ok", true.into()),
                ("data", data),
            ])
        })
        .collect();
    Ok(JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("transaction_id", own_tx.as_str().to_string().into()),
        ("atomic", true.into()),
        ("completed", result_items.len().into()),
        ("failed_count", 0i64.into()),
        ("revision", revision.into()),
        (
            "undo_entry_id",
            undo_entry
                .as_ref()
                .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
        ),
        ("no_change", no_change.into()),
        ("results", JsonValue::Array(result_items)),
        ("warnings", JsonValue::Array(Vec::new())),
    ]))
}

fn apply_non_atomic(
    app: &mut PixoraApp,
    doc_id: &DocumentId,
    plan: &[PlanOp],
    stop_on_error: bool,
    context_id: Option<pixora_core::util::ContextId>,
    expected: Option<u64>,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    let mut results = Vec::with_capacity(plan.len());
    let mut completed = 0usize;
    let mut failed = 0usize;
    for (index, step) in plan.iter().enumerate() {
        let mut params = step.params.clone();
        if let Some(obj) = params.as_object_mut() {
            obj.insert(
                "document_id".into(),
                JsonValue::String(doc_id.as_str().to_string()),
            );
        }
        let mut step_options = options.clone();
        step_options.transaction_id = None;
        step_options.expected_revision = None;
        step_options.idempotency_key = None;
        if step_options.context_id.is_none() {
            step_options.context_id = context_id.clone();
        }
        let step_expected = if index == 0 { expected } else { None };
        match app.run_auto_mutation(doc_id, &step_options, &step.op, &params, step_expected) {
            Ok(data) => {
                completed += 1;
                let revision = data.get("revision").and_then(JsonValue::as_i64).unwrap_or(0);
                results.push(JsonValue::object([
                    ("index", index.into()),
                    ("op", step.op.clone().into()),
                    ("ok", true.into()),
                    ("revision", revision.into()),
                    ("data", data),
                ]));
            }
            Err(error) => {
                failed += 1;
                let mut err_json = error.to_json();
                err_json.insert("operation_index", index);
                results.push(JsonValue::object([
                    ("index", index.into()),
                    ("op", step.op.clone().into()),
                    ("ok", false.into()),
                    ("error", err_json),
                ]));
                if stop_on_error {
                    break;
                }
            }
        }
    }
    let revision = app.doc(doc_id)?.engine.snapshot().revision();
    Ok(JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("atomic", false.into()),
        ("completed", completed.into()),
        ("failed_count", failed.into()),
        ("revision", revision.into()),
        ("results", JsonValue::Array(results)),
        ("warnings", JsonValue::Array(Vec::new())),
    ]))
}

pub(crate) fn dispatch(
    app: &mut PixoraApp,
    op: &str,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    match op {
        "begin_transaction" => begin_transaction(app, params, options),
        "commit_transaction" => commit_transaction(app, params, options),
        "rollback_transaction" => rollback_transaction(app, params, options),
        "renew_transaction" => renew_transaction(app, params, options),
        "get_transaction_status" => transaction_status(app, params, options),
        "revoke_write_lease" => revoke_write_lease(app, params, options),
        "undo" => undo_redo(app, params, options, "undo"),
        "redo" => undo_redo(app, params, options, "redo"),
        "get_history" => get_history(app, params, options),
        "get_undo_redo_state" => undo_redo_state(app, params, options),
        "apply_operations" => apply_operations(app, params, options),
        "get_task_status" => get_task_status(app, params, options),
        "cancel_task" => cancel_task(app, params, options),
        "list_tasks" => list_tasks(app, params, options),
        other => Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            format!("Unknown transaction operation: {other}"),
        )),
    }
}
