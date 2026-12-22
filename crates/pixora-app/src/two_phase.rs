//! Two-phase execution for heavy read-only operations:
//! Phase A (`prepare_operation`, lock-held capture) -> Phase B (`run`, owned
//! immutable computation) -> Phase C (`finish_operation`, short finalization).

use pixora_core::util::{ArtifactId, CoreError, CoreResult, DocumentId, ErrorCode, JsonValue};

use crate::app::{
    error_envelope, extract_id, param_id, success_envelope, IdemCheck, IdemKey, IdemRecord, PixoraApp,
};
use crate::context::delta::{build_changes, prepare_changes, PreparedChanges};
use crate::context::facts::{build_context, prepare_context, PreparedContext};
use crate::context::visual::{
    build_image_diff, build_inspect_region, prepare_image_diff, prepare_inspect_region, PreparedImageDiff,
    PreparedInspectRegion,
};
use crate::events::EventCategory;
use crate::operations::operation_spec;
use crate::planner::{build_plan, prepare_plan, PreparedPlan};
use crate::preview::{build_preview, prepare_preview, PreparedPreview};
use crate::support::sha256_hex;
use crate::types::CallOptions;

/// Operations executed through the three-phase path.
pub const TWO_PHASE_OPERATIONS: &[&str] = &[
    "get_document_context",
    "get_document_changes",
    "get_image_diff",
    "inspect_region",
    "get_document_preview",
    "plan_operations",
];

/// Returns `true` when `operation` uses the two-phase execution contract.
pub fn is_two_phase_operation(operation: &str) -> bool {
    TWO_PHASE_OPERATIONS.contains(&operation)
}

/// Where a Phase-C artifact id/resource URI must be attached in the response data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingImageTarget {
    /// Existing preview contract: top-level `artifact_id`/`resource_uri`.
    PreviewTopLevel,
    /// Inside `data.preview` (`get_image_diff`).
    PreviewField,
    /// Inside `data.image` (`inspect_region`).
    ImageField,
}

/// PNG bytes produced in Phase B, waiting for artifact storage in Phase C.
#[derive(Clone, Debug)]
pub struct PendingImage {
    /// Artifact label.
    pub label: String,
    /// Encoded PNG bytes.
    pub bytes: Vec<u8>,
    /// Image width.
    pub width: u32,
    /// Image height.
    pub height: u32,
    /// Attachment target.
    pub target: PendingImageTarget,
}

/// Phase B result payload.
#[derive(Clone, Debug)]
pub struct PreparedData {
    /// Response `data` object.
    pub data: JsonValue,
    /// Optional pending PNG artifact.
    pub pending_image: Option<PendingImage>,
}

/// Phase B outcome handed to Phase C.
#[derive(Clone, Debug)]
pub struct PreparedOutcome {
    /// Operation result (before artifact/envelope finalization).
    pub result: CoreResult<PreparedData>,
}

enum PreparedTask {
    None,
    Context(Box<PreparedContext>),
    Changes(Box<PreparedChanges>),
    ImageDiff(Box<PreparedImageDiff>),
    InspectRegion(Box<PreparedInspectRegion>),
    Preview(Box<PreparedPreview>),
    Plan(Box<PreparedPlan>),
}

#[derive(Clone)]
pub(crate) struct PreparedMeta {
    pub(crate) operation: String,
    pub(crate) params: JsonValue,
    pub(crate) options: CallOptions,
    pub(crate) request_id: String,
    pub(crate) args_digest: String,
    pub(crate) started_ms: u64,
    pub(crate) replay_envelope: Option<JsonValue>,
    pub(crate) pre_error: Option<CoreError>,
    pub(crate) pending_idem: Option<(IdemKey, String)>,
}

/// Opaque owned Phase-A capture. `Send`; Phase B performs no AppHost access.
pub struct PreparedOperation {
    pub(crate) meta: PreparedMeta,
    task: PreparedTask,
}

impl std::fmt::Debug for PreparedOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedOperation")
            .field("operation", &self.meta.operation)
            .finish()
    }
}

impl PreparedOperation {
    /// Phase B: pure computation using only immutable captured data.
    pub fn run(&self) -> PreparedOutcome {
        if let Some(error) = &self.meta.pre_error {
            return PreparedOutcome {
                result: Err(error.clone()),
            };
        }
        let result = match &self.task {
            PreparedTask::None => Ok(PreparedData {
                data: JsonValue::Null,
                pending_image: None,
            }),
            PreparedTask::Context(capture) => build_context(capture).map(|data| PreparedData {
                data,
                pending_image: None,
            }),
            PreparedTask::Changes(capture) => build_changes(capture).map(|data| PreparedData {
                data,
                pending_image: None,
            }),
            PreparedTask::ImageDiff(capture) => build_image_diff(capture),
            PreparedTask::InspectRegion(capture) => build_inspect_region(capture),
            PreparedTask::Preview(capture) => build_preview(capture),
            PreparedTask::Plan(capture) => build_plan(capture),
        };
        PreparedOutcome { result }
    }
}

impl PixoraApp {
    /// Phase A: lock-held capture and validation for a two-phase operation.
    pub fn prepare_operation(
        &mut self,
        operation: &str,
        params: JsonValue,
        options: &CallOptions,
    ) -> PreparedOperation {
        self.housekeeping();
        let started_ms = self.now_ms();
        let args_digest = sha256_hex(params.to_json_string().as_bytes());
        let request_id = self.ids.next_request_id().as_str().to_string();
        let mut meta = PreparedMeta {
            operation: operation.to_string(),
            params: params.clone(),
            options: options.clone(),
            request_id,
            args_digest,
            started_ms,
            replay_envelope: None,
            pre_error: None,
            pending_idem: None,
        };
        if !is_two_phase_operation(operation) {
            meta.pre_error = Some(
                CoreError::new(
                    ErrorCode::UnsupportedOperation,
                    format!("Operation {operation} does not use the two-phase API"),
                )
                .with_details(JsonValue::object([("operation", operation.into())])),
            );
            return PreparedOperation {
                meta,
                task: PreparedTask::None,
            };
        }
        if params.as_object().is_none() {
            meta.pre_error = Some(CoreError::invalid_argument("Parameters must be a JSON object"));
            return PreparedOperation {
                meta,
                task: PreparedTask::None,
            };
        }
        if let Some(raw_key) = &options.idempotency_key {
            match self.check_idempotency(operation, &params, options, raw_key) {
                Ok(IdemCheck::New(key, digest)) => meta.pending_idem = Some((key, digest)),
                Ok(IdemCheck::Replay(envelope)) => meta.replay_envelope = Some(envelope),
                Err(error) => meta.pre_error = Some(error),
            }
        }
        if meta.replay_envelope.is_some() || meta.pre_error.is_some() {
            return PreparedOperation {
                meta,
                task: PreparedTask::None,
            };
        }
        self.housekeeping();
        self.repair_contexts();
        let spec = match operation_spec(operation) {
            Some(spec) => spec,
            None => {
                meta.pre_error = Some(
                    CoreError::new(
                        ErrorCode::UnsupportedOperation,
                        format!("Unknown or unsupported operation: {operation}"),
                    )
                    .with_details(JsonValue::object([("operation", operation.into())])),
                );
                return PreparedOperation {
                    meta,
                    task: PreparedTask::None,
                };
            }
        };
        for required in spec.required_scopes {
            if let Err(error) = self.require_scope(&options.principal, required) {
                meta.pre_error = Some(error);
                return PreparedOperation {
                    meta,
                    task: PreparedTask::None,
                };
            }
        }
        let task = match operation {
            "get_document_context" => {
                prepare_context(self, &params, options).map(|p| PreparedTask::Context(Box::new(p)))
            }
            "get_document_changes" => {
                prepare_changes(self, &params, options).map(|p| PreparedTask::Changes(Box::new(p)))
            }
            "get_image_diff" => {
                prepare_image_diff(self, &params, options).map(|p| PreparedTask::ImageDiff(Box::new(p)))
            }
            "inspect_region" => prepare_inspect_region(self, &params, options)
                .map(|p| PreparedTask::InspectRegion(Box::new(p))),
            "get_document_preview" => {
                prepare_preview(self, &params, options).map(|p| PreparedTask::Preview(Box::new(p)))
            }
            "plan_operations" => {
                prepare_plan(self, &params, options).map(|p| PreparedTask::Plan(Box::new(p)))
            }
            _ => unreachable!("checked by is_two_phase_operation"),
        };
        match task {
            Ok(task) => PreparedOperation { meta, task },
            Err(error) => {
                meta.pre_error = Some(error);
                PreparedOperation {
                    meta,
                    task: PreparedTask::None,
                }
            }
        }
    }

    /// Phase C: short lock-held finalization (artifact, idempotency, envelope, audit).
    pub fn finish_operation(&mut self, prepared: PreparedOperation, outcome: PreparedOutcome) -> JsonValue {
        let PreparedOperation { meta, task: _ } = prepared;
        if let Some(envelope) = meta.replay_envelope {
            self.push_api_audit(
                &meta.operation,
                &meta.options,
                &meta.request_id,
                None,
                meta.options.transaction_id.as_ref().map(|id| id.as_str()),
                None,
                "ok",
                None,
                Some("idempotent_replay"),
                &meta.args_digest,
                meta.started_ms,
                &envelope,
            );
            return envelope;
        }
        let result = match outcome.result {
            Err(error) => Err(error),
            Ok(prepared_data) => self.finalize_prepared_data(&meta, prepared_data),
        };
        let (envelope, audit_doc, audit_tx, audit_task, error_code) = match result {
            Ok(data) => {
                let (envelope, doc, tx, task) = success_envelope(&data, &meta.request_id);
                if let Some((key, digest)) = &meta.pending_idem {
                    self.idempotency.insert(
                        key.clone(),
                        IdemRecord {
                            digest: digest.clone(),
                            envelope: envelope.clone(),
                            created_at_ms: self.now_ms(),
                        },
                    );
                }
                (envelope, doc, tx, task, None)
            }
            Err(error) => {
                let envelope = error_envelope(&error, &meta.request_id);
                let doc = extract_id(&error, "document_id");
                let tx = extract_id(&error, "transaction_id");
                let task = extract_id(&error, "task_id");
                (envelope, doc, tx, task, Some(error.code))
            }
        };
        let document_id = audit_doc.or_else(|| param_id(&meta.params, "document_id"));
        let transaction_id = audit_tx
            .or_else(|| param_id(&meta.params, "transaction_id"))
            .or_else(|| {
                meta.options
                    .transaction_id
                    .as_ref()
                    .map(|id| id.as_str().to_string())
            });
        let task_id = audit_task.or_else(|| param_id(&meta.params, "task_id"));
        self.push_api_audit(
            &meta.operation,
            &meta.options,
            &meta.request_id,
            document_id.as_deref(),
            transaction_id.as_deref(),
            task_id.as_deref(),
            if error_code.is_some() { "error" } else { "ok" },
            error_code.map(|c| c.as_str()),
            None,
            &meta.args_digest,
            meta.started_ms,
            &envelope,
        );
        envelope
    }

    fn finalize_prepared_data(
        &mut self,
        meta: &PreparedMeta,
        prepared: PreparedData,
    ) -> CoreResult<JsonValue> {
        let PreparedData {
            mut data,
            pending_image,
        } = prepared;
        if let Some(pending) = pending_image {
            let document_id = data
                .get("document_id")
                .and_then(JsonValue::as_str)
                .and_then(|raw| DocumentId::parse(raw).ok());
            let revision = data
                .get("revision")
                .and_then(JsonValue::as_i64)
                .and_then(|rev| u64::try_from(rev).ok());
            let artifact = crate::ops_preview::store_artifact(
                self,
                &meta.options.principal.id,
                document_id.clone(),
                Some(pending.label.clone()),
                "image/png",
                pending.bytes.clone(),
                Some(pending.width),
                Some(pending.height),
            )?;
            let artifact_id = artifact.id.clone();
            let resource_uri = format!("pixora://artifacts/{artifact_id}");
            match pending.target {
                PendingImageTarget::PreviewTopLevel => {
                    data.insert("artifact_id", artifact_id.as_str().to_string());
                    data.insert("resource_uri", resource_uri);
                }
                PendingImageTarget::PreviewField => {
                    if let Some(root) = data.as_object_mut() {
                        if let Some(preview) = root.get_mut("preview").and_then(JsonValue::as_object_mut) {
                            preview.insert(
                                "artifact_id".to_string(),
                                JsonValue::String(artifact_id.as_str().to_string()),
                            );
                            preview.insert("resource_uri".to_string(), JsonValue::String(resource_uri));
                        }
                    }
                }
                PendingImageTarget::ImageField => {
                    if let Some(root) = data.as_object_mut() {
                        if let Some(image) = root.get_mut("image").and_then(JsonValue::as_object_mut) {
                            image.insert(
                                "artifact_id".to_string(),
                                JsonValue::String(artifact_id.as_str().to_string()),
                            );
                            image.insert("resource_uri".to_string(), JsonValue::String(resource_uri));
                        }
                    }
                }
            }
            let now = self.now_ms();
            self.events.emit(
                "ArtifactCreated",
                EventCategory::Document,
                now,
                document_id,
                revision,
                None,
                None,
                JsonValue::object([
                    ("artifact_id", artifact_id.as_str().to_string().into()),
                    ("media_type", "image/png".into()),
                ]),
            );
        }
        Ok(data)
    }
}

/// Static assertion that Phase B captures are sendable between worker threads.
pub fn assert_prepared_operation_send<T: Send>() {}

#[allow(dead_code)]
fn _prepared_is_send() {
    assert_prepared_operation_send::<PreparedOperation>();
}

#[allow(dead_code)]
fn _artifact_id_marker(id: &ArtifactId) -> &str {
    id.as_str()
}
