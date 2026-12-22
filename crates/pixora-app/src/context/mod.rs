//! AI Context API: document facts, context snapshots, structural deltas and
//! visual feedback helpers. Headless-first; MCP/UI are thin adapters.

pub mod delta;
pub mod facts;
pub mod visual;

use std::sync::Arc;

use pixora_core::color::{ColorValue, Rgba8};
use pixora_core::document::{compute_state_hash, DocumentSnapshot};
use pixora_core::model::{Document, RgbColor};
use pixora_core::util::{
    ContextId, CoreError, CoreResult, DocumentId, ErrorCode, HistoryEpochId, JsonValue, TransactionId,
};

use crate::app::PixoraApp;
use crate::params::field_error;

/// AI Context contract version.
pub const AI_CONTEXT_VERSION: &str = "1.0";
/// Deterministic token estimator identifier.
pub const TOKEN_ESTIMATOR_ID: &str = "pixora-token-v1";

/// Context snapshot sections in canonical deterministic order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ContextSection {
    /// Document summary facts.
    Document,
    /// Animation summary facts.
    Animation,
    /// Layer tree facts.
    Layers,
    /// Frame timeline facts.
    Frames,
    /// Tag facts.
    Tags,
    /// Palette facts.
    Palette,
    /// Selection bounds.
    Selection,
    /// History state and recent entries.
    History,
    /// Active write lease.
    Lease,
    /// Editing context.
    EditingContext,
    /// Cel placements.
    Cels,
    /// Derived advisory analysis.
    Analysis,
}

impl ContextSection {
    /// All sections in canonical order.
    pub const ALL: [ContextSection; 12] = [
        ContextSection::Document,
        ContextSection::Animation,
        ContextSection::Layers,
        ContextSection::Frames,
        ContextSection::Tags,
        ContextSection::Palette,
        ContextSection::Selection,
        ContextSection::History,
        ContextSection::Lease,
        ContextSection::EditingContext,
        ContextSection::Cels,
        ContextSection::Analysis,
    ];

    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            ContextSection::Document => "document",
            ContextSection::Animation => "animation",
            ContextSection::Layers => "layers",
            ContextSection::Frames => "frames",
            ContextSection::Tags => "tags",
            ContextSection::Palette => "palette",
            ContextSection::Selection => "selection",
            ContextSection::History => "history",
            ContextSection::Lease => "lease",
            ContextSection::EditingContext => "editing_context",
            ContextSection::Cels => "cels",
            ContextSection::Analysis => "analysis",
        }
    }

    /// Parses a section name.
    pub fn parse(input: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == input)
    }
}

/// Detail level for context snapshots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextDetail {
    /// Minimal skeleton.
    Summary,
    /// Default balanced detail.
    Standard,
    /// Full detail.
    Full,
}

impl ContextDetail {
    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            ContextDetail::Summary => "summary",
            ContextDetail::Standard => "standard",
            ContextDetail::Full => "full",
        }
    }

    /// Parses a detail level.
    pub fn parse(input: &str) -> Option<Self> {
        match input {
            "summary" => Some(ContextDetail::Summary),
            "standard" => Some(ContextDetail::Standard),
            "full" => Some(ContextDetail::Full),
            _ => None,
        }
    }

    /// Default sections for this detail.
    pub fn default_sections(self) -> Vec<ContextSection> {
        use ContextSection::*;
        let mut sections = match self {
            ContextDetail::Summary => vec![Document, Animation, Selection, Lease, EditingContext],
            ContextDetail::Standard => vec![
                Document,
                Animation,
                Layers,
                Frames,
                Tags,
                Palette,
                Selection,
                History,
                Lease,
                EditingContext,
                Analysis,
            ],
            ContextDetail::Full => vec![
                Document,
                Animation,
                Layers,
                Frames,
                Tags,
                Palette,
                Selection,
                History,
                Lease,
                EditingContext,
                Cels,
                Analysis,
            ],
        };
        sections.sort();
        sections
    }
}

/// Captured staged overlay metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedMeta {
    /// Owning transaction id.
    pub transaction_id: TransactionId,
    /// Base committed revision.
    pub base_revision: u64,
    /// Number of commands staged in the overlay.
    pub operation_count: u32,
    /// Staged bytes estimate.
    pub staging_bytes: u64,
    /// Whether the overlay has effective changes.
    pub has_changes: bool,
}

/// Owned immutable document state captured in Phase A.
#[derive(Clone)]
pub struct CapturedDocument {
    /// Resolved document id.
    pub document_id: DocumentId,
    /// Committed snapshot (current, or transaction base for staged).
    pub snapshot: Arc<DocumentSnapshot>,
    /// Staged overlay document, if the target is a transaction overlay.
    pub staged: Option<StagedDocument>,
    /// History generation identifier.
    pub revision_epoch: HistoryEpochId,
}

/// Staged overlay state captured for Phase B.
#[derive(Clone)]
pub struct StagedDocument {
    /// Read-your-writes staged document.
    pub document: Document,
    /// Base revision of the transaction.
    pub base_revision: u64,
    /// Staged metadata.
    pub meta: StagedMeta,
}

impl std::fmt::Debug for CapturedDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CapturedDocument")
            .field("document_id", &self.document_id)
            .field("revision", &self.revision())
            .field("staged", &self.staged.is_some())
            .finish()
    }
}

impl CapturedDocument {
    /// Target document (staged overlay or committed snapshot).
    pub fn document(&self) -> &Document {
        match &self.staged {
            Some(staged) => &staged.document,
            None => self.snapshot.document(),
        }
    }

    /// Target revision (`base_revision` for staged overlays).
    pub fn revision(&self) -> u64 {
        match &self.staged {
            Some(staged) => staged.base_revision,
            None => self.snapshot.revision(),
        }
    }

    /// Whether the target is a staged overlay.
    pub fn is_staged(&self) -> bool {
        self.staged.is_some()
    }

    /// Base revision for staged overlays.
    pub fn base_revision(&self) -> Option<u64> {
        self.staged.as_ref().map(|s| s.base_revision)
    }

    /// Persistent state hash (computed for staged overlays in Phase B).
    pub fn state_hash(&self) -> String {
        match &self.staged {
            Some(staged) => compute_state_hash(&staged.document),
            None => self.snapshot.state_hash().to_string(),
        }
    }
}

/// Captures a document view (committed or owner's staged overlay) under the caller's lock.
pub(crate) fn capture_document(
    app: &PixoraApp,
    doc_id: &DocumentId,
    tx_id: Option<&TransactionId>,
    principal: &crate::types::Principal,
    allow_ui_staged: bool,
) -> CoreResult<CapturedDocument> {
    // Reuse read_view_scoped validation semantics for ownership/state errors.
    let _ = app.read_view_scoped(doc_id, tx_id, principal, allow_ui_staged)?;
    let entry = app.doc(doc_id)?;
    let epoch = entry.engine.revision_epoch().clone();
    if let Some(tx_id) = tx_id {
        let active = entry.active.as_ref().filter(|a| &a.id == tx_id).ok_or_else(|| {
            CoreError::new(
                ErrorCode::TransactionExpired,
                format!("Transaction {tx_id} is not active"),
            )
            .with_details(JsonValue::object([("transaction_id", tx_id.as_str().into())]))
        })?;
        let mutator = active.scope.mutator();
        let meta = StagedMeta {
            transaction_id: tx_id.clone(),
            base_revision: active.base_revision,
            operation_count: mutator.map_or(0, |m| m.command_count()),
            staging_bytes: mutator.map_or(0, |m| m.staging_bytes()),
            has_changes: mutator.is_some_and(|m| m.has_changes()),
        };
        return Ok(CapturedDocument {
            document_id: doc_id.clone(),
            snapshot: Arc::clone(active.scope.base_snapshot()),
            staged: Some(StagedDocument {
                document: active.scope.document().clone(),
                base_revision: active.base_revision,
                meta,
            }),
            revision_epoch: epoch,
        });
    }
    Ok(CapturedDocument {
        document_id: doc_id.clone(),
        snapshot: entry.engine.snapshot(),
        staged: None,
        revision_epoch: epoch,
    })
}

/// Resolves a committed/historical/staged document side for visual operations.
///
/// For historical `revision`, `revision_epoch` is mandatory and must match the
/// current history generation; epoch mismatch / ahead / evicted are reported as
/// `REVISION_CONFLICT`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_captured_side(
    app: &mut PixoraApp,
    doc_id: &DocumentId,
    principal: &crate::types::Principal,
    side_label: &str,
    revision: Option<u64>,
    revision_epoch: Option<&str>,
    transaction_id: Option<&TransactionId>,
    allow_ui_staged: bool,
) -> CoreResult<CapturedDocument> {
    if let Some(rev) = revision {
        if transaction_id.is_some() {
            return Err(field_error(
                &format!("{side_label}.revision"),
                "revision and transaction_id are mutually exclusive",
            ));
        }
        let Some(epoch_raw) = revision_epoch else {
            return Err(field_error(
                &format!("{side_label}.revision_epoch"),
                "revision_epoch is required when revision is specified",
            ));
        };
        let epoch = HistoryEpochId::parse(epoch_raw).map_err(|e| {
            field_error(
                &format!("{side_label}.revision_epoch"),
                format!("Invalid revision_epoch: {e}"),
            )
        })?;
        let entry = app.doc(doc_id)?;
        let current_epoch = entry.engine.revision_epoch().clone();
        let current_revision = entry.engine.snapshot().revision();
        let oldest_available = entry.engine.retained_revision_range().map(|r| r.0);
        if epoch != current_epoch {
            return Err(revision_conflict_error(
                format!("Revision epoch mismatch for {side_label}"),
                JsonValue::object([
                    ("reason", "revision_epoch_mismatch".into()),
                    ("side", side_label.into()),
                    (
                        "current_revision_epoch",
                        current_epoch.as_str().to_string().into(),
                    ),
                    ("requested_revision_epoch", epoch.as_str().to_string().into()),
                ]),
            ));
        }
        if rev > current_revision {
            return Err(revision_conflict_error(
                format!("Revision {rev} is ahead of current revision {current_revision}"),
                JsonValue::object([
                    ("reason", "revision_ahead".into()),
                    ("side", side_label.into()),
                    ("revision", rev.into()),
                    ("current_revision", current_revision.into()),
                ]),
            )
            .retryable(true));
        }
        let Some(snapshot) = entry.engine.snapshot_at_revision(rev) else {
            return Err(revision_conflict_error(
                format!("Revision {rev} is no longer retained"),
                JsonValue::object([
                    ("reason", "revision_evicted".into()),
                    ("side", side_label.into()),
                    ("revision", rev.into()),
                    (
                        "oldest_available_revision",
                        oldest_available.map_or(JsonValue::Null, Into::into),
                    ),
                ]),
            ));
        };
        return Ok(CapturedDocument {
            document_id: doc_id.clone(),
            snapshot,
            staged: None,
            revision_epoch: current_epoch,
        });
    }
    if revision_epoch.is_some() {
        return Err(field_error(
            &format!("{side_label}.revision_epoch"),
            "revision_epoch requires revision",
        ));
    }
    capture_document(app, doc_id, transaction_id, principal, allow_ui_staged)
}

/// Formats a color as canonical uppercase `#RRGGBBAA` for new AI Context DTOs.
pub fn format_rgba8_hex(color: Rgba8) -> String {
    format!("#{:02X}{:02X}{:02X}{:02X}", color.r, color.g, color.b, color.a)
}

/// Formats an opaque RGB tag color as `#RRGGBBFF`.
pub fn format_rgb_hex_opaque(color: RgbColor) -> String {
    format!("#{:02X}{:02X}{:02X}FF", color.r, color.g, color.b)
}

/// Converts an editing-context color into `{hex, palette_index?}` with `#RRGGBBAA`.
pub fn context_color_json(color: &ColorValue) -> JsonValue {
    let rgba = color
        .rgba
        .or_else(|| color.hex.as_deref().and_then(|hex| Rgba8::parse_hex(hex).ok()))
        .unwrap_or(Rgba8::TRANSPARENT);
    let mut obj = JsonValue::object([("hex", format_rgba8_hex(rgba).into())]);
    if let Some(index) = color.palette_index {
        obj.insert("palette_index", i64::from(index));
    }
    obj
}

/// Parses and validates optional `sections` against the known section list.
pub(crate) fn parse_sections(params: &JsonValue) -> CoreResult<Option<Vec<ContextSection>>> {
    let Some(items) = crate::params::opt_array(params, "sections")? else {
        return Ok(None);
    };
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Some(name) = item.as_str() else {
            return Err(field_error(
                &format!("sections[{index}]"),
                "sections items must be strings",
            ));
        };
        let Some(section) = ContextSection::parse(name) else {
            return Err(field_error(
                &format!("sections[{index}]"),
                format!("Unknown context section: {name}"),
            ));
        };
        if out.contains(&section) {
            return Err(field_error(
                &format!("sections[{index}]"),
                format!("Duplicate context section: {name}"),
            ));
        }
        out.push(section);
    }
    out.sort();
    Ok(Some(out))
}

/// Parses optional `detail`.
pub(crate) fn parse_detail(params: &JsonValue) -> CoreResult<ContextDetail> {
    match crate::params::opt_str(params, "detail")? {
        None => Ok(ContextDetail::Standard),
        Some(raw) => ContextDetail::parse(raw)
            .ok_or_else(|| field_error("detail", format!("Unsupported detail level: {raw:?}"))),
    }
}

/// Parses and validates optional `token_budget` against policy bounds.
pub(crate) fn parse_token_budget(params: &JsonValue, policy: &crate::Policy) -> CoreResult<u32> {
    let value = crate::params::opt_i64(params, "token_budget")?;
    let budget = match value {
        None => i64::from(policy.ai_context.default_token_budget),
        Some(v)
            if i64::from(policy.ai_context.min_token_budget) <= v
                && v <= i64::from(policy.ai_context.max_token_budget) =>
        {
            v
        }
        Some(v) => {
            return Err(CoreError::new(
                ErrorCode::ValueOutOfRange,
                format!(
                    "token_budget must be in {}..={}, got {v}",
                    policy.ai_context.min_token_budget, policy.ai_context.max_token_budget
                ),
            )
            .with_details(JsonValue::object([
                ("field", "token_budget".into()),
                ("value", v.into()),
                ("min", i64::from(policy.ai_context.min_token_budget).into()),
                ("max", i64::from(policy.ai_context.max_token_budget).into()),
            ])));
        }
    };
    Ok(budget as u32)
}

/// Canonical estimated token count for a payload (without `budget`).
pub(crate) fn estimate_tokens(data_without_budget: &JsonValue) -> u32 {
    let bytes = data_without_budget.to_json_string().len() as u64;
    let tokens = bytes.div_ceil(4);
    u32::try_from(tokens).unwrap_or(u32::MAX)
}

/// Error helper for revision conflicts in visual/historical operations.
pub(crate) fn revision_conflict_error(message: impl Into<String>, details: JsonValue) -> CoreError {
    CoreError::new(ErrorCode::RevisionConflict, message).with_details(details)
}

/// Resolves an optional explicit context while keeping context_seq behavior.
pub(crate) fn resolve_context_id(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &crate::types::CallOptions,
) -> CoreResult<Option<ContextId>> {
    app.combine_context_id(params, options)
}
