//! Stage 5: Operation Plan / commit planner.
//!
//! `plan_operations` dry-runs a mutation plan over an isolated copy of the
//! document (committed or the owner's staged overlay), reports per-step
//! validation, predicted structural impact, destructive steps and an optional
//! preview, without changing the document or consuming the AppHost id sequence.
//! `apply_operations` accepts optional state guards (`expected_revision_epoch`,
//! `expected_state_hash`) in addition to `expected_revision` so a plan can be
//! committed only against the state it was validated against.

use std::sync::{Arc, Mutex};

use pixora_core::document::compute_state_hash;
use pixora_core::history::DocumentMutator;
use pixora_core::policy::Policy;
use pixora_core::util::{
    CoreError, CoreResult, DocumentId, ErrorCode, HistoryEpochId, IdKind, JsonValue, ToJson, TransactionId,
};

use crate::app::{dirty_summary_json, revision_conflict, OpEnv, PixoraApp};
use crate::base64::base64_encode;
use crate::context::{capture_document, revision_conflict_error, CapturedDocument};
use crate::params::{bool_or, field_error, missing, opt_str};
use crate::preview::{render_surface, surface_to_png_bytes};
use crate::two_phase::{PendingImage, PendingImageTarget, PreparedData};
use crate::types::{CallOptions, EditingContext, PrincipalKind};

/// One validated operation-plan step.
#[derive(Clone, Debug)]
pub(crate) struct PlanOp {
    pub(crate) op: String,
    pub(crate) params: JsonValue,
}

/// Parses and structurally validates an operation plan (`operations[]`).
pub(crate) fn parse_plan(policy: &Policy, params: &JsonValue) -> CoreResult<Vec<PlanOp>> {
    let items = match params.get("operations") {
        Some(JsonValue::Array(items)) => items,
        Some(_) => return Err(field_error("operations", "operations must be an array")),
        None => return Err(missing("operations")),
    };
    if items.is_empty() {
        return Err(field_error("operations", "operations must not be empty"));
    }
    let max_ops = policy.limits.max_plan_operations as usize;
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
            "expected_revision_epoch",
            "expected_state_hash",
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
        if !crate::mutations::is_mutation_op(&op) {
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

/// Enriches a failing plan step with operation index and rollback metadata.
pub(crate) fn plan_error(
    error: CoreError,
    index: usize,
    completed: usize,
    op: &str,
    doc_id: &DocumentId,
) -> CoreError {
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

/// Local deterministic ID source for dry-run simulations (does not advance the
/// AppHost generator).
struct PlanIdGenerator {
    counter: Mutex<u64>,
}

impl PlanIdGenerator {
    fn new() -> Self {
        Self {
            counter: Mutex::new(0),
        }
    }
}

impl pixora_core::ports::IdGenerator for PlanIdGenerator {
    fn next_suffix(&self, _kind: IdKind) -> String {
        let mut counter = self
            .counter
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *counter = counter.saturating_add(1);
        format!("plan{:06}", *counter)
    }
}

/// Parses optional `expected_revision_epoch` (`ep_...`).
pub(crate) fn parse_expected_epoch(params: &JsonValue) -> CoreResult<Option<HistoryEpochId>> {
    match opt_str(params, "expected_revision_epoch")? {
        None => Ok(None),
        Some(raw) => HistoryEpochId::parse(raw).map(Some).map_err(|e| {
            field_error(
                "expected_revision_epoch",
                format!("Invalid expected_revision_epoch: {e}"),
            )
        }),
    }
}

/// Parses optional `expected_state_hash` (16 lowercase hex).
pub(crate) fn parse_expected_state_hash(params: &JsonValue) -> CoreResult<Option<String>> {
    match opt_str(params, "expected_state_hash")? {
        None => Ok(None),
        Some(raw) => {
            let valid = raw.len() == 16
                && raw
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
            if !valid {
                return Err(field_error(
                    "expected_state_hash",
                    "expected_state_hash must be 16 lowercase hex characters",
                ));
            }
            Ok(Some(raw.to_string()))
        }
    }
}

fn epoch_mismatch_error(current: &HistoryEpochId, expected: &HistoryEpochId) -> CoreError {
    revision_conflict_error(
        "Revision epoch mismatch",
        JsonValue::object([
            ("reason", "revision_epoch_mismatch".into()),
            ("current_revision_epoch", current.as_str().to_string().into()),
            ("requested_revision_epoch", expected.as_str().to_string().into()),
        ]),
    )
    .retryable(true)
}

fn state_hash_mismatch_error(revision: u64, expected: &str, current: &str) -> CoreError {
    revision_conflict_error(
        "Document state hash does not match expected_state_hash",
        JsonValue::object([
            ("reason", "state_hash_mismatch".into()),
            ("current_revision", revision.into()),
            ("expected_state_hash", expected.to_string().into()),
            ("current_state_hash", current.to_string().into()),
        ]),
    )
    .retryable(true)
}

/// Validates commit guards before applying an operation plan.
#[allow(clippy::too_many_arguments)]
pub(crate) fn validate_plan_guard(
    app: &PixoraApp,
    doc_id: &DocumentId,
    tx_id: Option<&TransactionId>,
    principal: &crate::types::Principal,
    expected_revision: Option<u64>,
    expected_epoch: Option<&HistoryEpochId>,
    expected_state_hash: Option<&str>,
) -> CoreResult<()> {
    let entry = app.doc(doc_id)?;
    let current_epoch = entry.engine.revision_epoch();
    if let Some(expected) = expected_epoch {
        if expected != current_epoch {
            return Err(epoch_mismatch_error(current_epoch, expected));
        }
    }
    let current_revision = entry.engine.snapshot().revision();
    if let Some(expected) = expected_revision {
        if expected != current_revision {
            return Err(revision_conflict(current_revision, expected));
        }
    }
    if let Some(expected) = expected_state_hash {
        let current_hash = match tx_id {
            Some(tx_id) => {
                let (doc, _, _) = app.read_view_scoped(doc_id, Some(tx_id), principal, false)?;
                compute_state_hash(doc)
            }
            None => entry.engine.snapshot().state_hash().to_string(),
        };
        if expected != current_hash {
            return Err(state_hash_mismatch_error(
                current_revision,
                expected,
                &current_hash,
            ));
        }
    }
    Ok(())
}

/// Phase A captured operation-plan request.
pub struct PreparedPlan {
    pub document: CapturedDocument,
    pub requested_transaction_id: Option<TransactionId>,
    pub policy: Arc<Policy>,
    pub operations: Vec<PlanOp>,
    pub context: EditingContext,
    pub principal_kind: PrincipalKind,
    pub workspace_roots: Vec<crate::files::WorkspaceRoot>,
    pub include_preview: bool,
    pub base_revision: u64,
    pub expected_state_hash: Option<String>,
}

/// Phase A: validates plan structure and captures the base state.
pub(crate) fn prepare_plan(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<PreparedPlan> {
    let doc_id = app.doc_id_from_params(params, true)?;
    let operations = parse_plan(&app.policy, params)?;
    let include_preview = bool_or(params, "include_preview", false)?;
    let expected_revision = PixoraApp::combine_expected_revision(params, options)?;
    let expected_epoch = parse_expected_epoch(params)?;
    let expected_state_hash = parse_expected_state_hash(params)?;
    let tx_id = app.combine_tx_id(params, options)?;
    let context_id = app.combine_context_id(params, options)?;
    let context = app.context_for(&options.principal, &doc_id, context_id.as_ref())?;
    let document = capture_document(app, &doc_id, tx_id.as_ref(), &options.principal, false)?;
    let base_revision = document.revision();
    if let Some(expected) = &expected_epoch {
        if expected != &document.revision_epoch {
            return Err(epoch_mismatch_error(&document.revision_epoch, expected));
        }
    }
    if let Some(expected) = expected_revision {
        if expected != base_revision {
            return Err(revision_conflict(base_revision, expected));
        }
    }
    let workspace_roots = app.workspace_roots.clone();
    let policy = Arc::clone(&app.policy);
    Ok(PreparedPlan {
        document,
        requested_transaction_id: tx_id,
        policy,
        operations,
        context,
        principal_kind: options.principal.kind,
        workspace_roots,
        include_preview,
        base_revision,
        expected_state_hash,
    })
}

/// Phase B: dry-runs the plan on an isolated overlay and builds the result.
pub(crate) fn build_plan(capture: &PreparedPlan) -> CoreResult<PreparedData> {
    let doc_id = capture.document.document_id.clone();
    let state_hash_before = capture.document.state_hash();
    if let Some(expected) = &capture.expected_state_hash {
        if expected != &state_hash_before {
            return Err(state_hash_mismatch_error(
                capture.base_revision,
                expected,
                &state_hash_before,
            ));
        }
    }
    let base_doc = capture.document.document();
    let policy = &capture.policy;
    let mut mutator = DocumentMutator::new(
        base_doc,
        policy.transactions.max_staging_bytes,
        policy.transactions.max_staging_commands,
    );
    let env = OpEnv {
        policy: Arc::clone(policy),
        ids: Arc::new(PlanIdGenerator::new()),
        principal_kind: capture.principal_kind,
        context: capture.context.clone(),
        workspace_roots: capture.workspace_roots.clone(),
    };
    let mut destructive_steps = Vec::new();
    for (index, step) in capture.operations.iter().enumerate() {
        if crate::operations::is_statically_destructive(&step.op) {
            destructive_steps.push(JsonValue::object([
                ("index", index.into()),
                ("op", step.op.clone().into()),
            ]));
        }
    }
    let mut results = Vec::new();
    let mut completed_count = 0usize;
    let mut failed_step: Option<JsonValue> = None;
    for (index, step) in capture.operations.iter().enumerate() {
        match crate::mutations::apply(&env, &mut mutator, &step.op, &step.params) {
            Ok(_) => {
                completed_count += 1;
                results.push(JsonValue::object([
                    ("index", index.into()),
                    ("op", step.op.clone().into()),
                    ("ok", true.into()),
                ]));
            }
            Err(error) => {
                let enriched = plan_error(error, index, completed_count, &step.op, &doc_id);
                let error_json = enriched.to_json();
                results.push(JsonValue::object([
                    ("index", index.into()),
                    ("op", step.op.clone().into()),
                    ("ok", false.into()),
                    ("error", error_json.clone()),
                ]));
                failed_step = Some(JsonValue::object([
                    ("index", index.into()),
                    ("op", step.op.clone().into()),
                    ("error", error_json),
                ]));
                break;
            }
        }
    }
    let valid = failed_step.is_none();
    let mut no_change = false;
    let mut predicted_revision = capture.base_revision;
    let mut impact = JsonValue::Null;
    let mut preview = JsonValue::Null;
    let mut pending_image = None;
    if valid {
        let (simulated_doc, changeset) = mutator.finish()?;
        no_change = changeset.no_op;
        if capture.requested_transaction_id.is_none() && !no_change {
            predicted_revision = capture.base_revision.saturating_add(1);
        }
        let mut summary = crate::context::delta::summarize_difference(
            base_doc,
            &simulated_doc,
            policy.ai_context.max_palette_entry_changes as usize,
        );
        if let Some(obj) = summary.as_object_mut() {
            obj.insert("dirty".to_string(), dirty_summary_json(&changeset.dirty));
        }
        impact = summary;
        if capture.include_preview {
            let frame_id = capture
                .context
                .active_frame_id
                .clone()
                .filter(|id| simulated_doc.sprite.frame_index(id).is_some())
                .or_else(|| simulated_doc.sprite.frames.first().map(|f| f.id.clone()))
                .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))?;
            let surface = render_surface(&simulated_doc, frame_id, None, false, None)?;
            let png_bytes = surface_to_png_bytes(&surface);
            let max_bytes = policy.preview.max_bytes;
            if png_bytes.len() as u64 > max_bytes {
                return Err(CoreError::new(
                    ErrorCode::LimitExceeded,
                    format!(
                        "Planned preview PNG exceeds the byte limit ({max_bytes} bytes); disable include_preview or reduce canvas"
                    ),
                )
                .with_details(JsonValue::object([
                    ("limit", max_bytes.into()),
                    ("actual", (png_bytes.len() as u64).into()),
                ])));
            }
            let png_len = png_bytes.len() as u64;
            preview = JsonValue::object([
                ("media_type", "image/png".into()),
                ("bytes_base64", base64_encode(&png_bytes).into()),
                ("width", u64::from(surface.width()).into()),
                ("height", u64::from(surface.height()).into()),
                ("png_bytes", png_len.into()),
            ]);
            pending_image = Some(PendingImage {
                label: "plan_preview.png".to_string(),
                bytes: png_bytes,
                width: surface.width(),
                height: surface.height(),
                target: PendingImageTarget::PreviewTopLevel,
            });
        }
    }
    let data = JsonValue::object([
        ("plan_version", "1.0".into()),
        ("document_id", doc_id.as_str().to_string().into()),
        ("revision", capture.base_revision.into()),
        (
            "revision_epoch",
            capture.document.revision_epoch.as_str().to_string().into(),
        ),
        ("state_hash_before", state_hash_before.into()),
        ("staged", capture.document.is_staged().into()),
        (
            "base_revision",
            capture
                .document
                .base_revision()
                .map_or(JsonValue::Null, Into::into),
        ),
        (
            "transaction_id",
            capture
                .requested_transaction_id
                .as_ref()
                .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
        ),
        ("valid", valid.into()),
        ("no_change", no_change.into()),
        ("predicted_revision", predicted_revision.into()),
        ("operations_total", capture.operations.len().into()),
        ("completed_count", completed_count.into()),
        ("failed_count", if valid { 0i64 } else { 1 }.into()),
        ("results", JsonValue::Array(results)),
        ("failed_step", failed_step.unwrap_or(JsonValue::Null)),
        ("impact", impact),
        ("destructive_steps", JsonValue::Array(destructive_steps)),
        (
            "contains_destructive",
            capture
                .operations
                .iter()
                .any(|step| crate::operations::is_statically_destructive(&step.op))
                .into(),
        ),
        ("preview", preview),
        ("warnings", JsonValue::Array(Vec::new())),
    ]);
    Ok(PreparedData { data, pending_image })
}
