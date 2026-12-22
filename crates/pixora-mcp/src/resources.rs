//! Read-only MCP resources: committed document snapshots, previews and artifacts.

use pixora_app::JsonValue;

use crate::jsonrpc::{envelope_error, error_response, success_response, INTERNAL_ERROR, INVALID_PARAMS};
use crate::server::{McpServer, MetaInfo};
use crate::util::{decode_cursor, encode_cursor, iso8601_ms};

const JSON_MIME: &str = "application/json";
const PNG_MIME: &str = "image/png";

#[derive(Clone, Debug)]
struct ApiFailure {
    code: String,
    message: String,
    details: Option<JsonValue>,
    retryable: bool,
}

fn failure_from_envelope(envelope: &JsonValue) -> ApiFailure {
    let Some(error) = envelope.get("error") else {
        return ApiFailure {
            code: "INTERNAL_ERROR".into(),
            message: "Application API returned an error without details".into(),
            details: None,
            retryable: false,
        };
    };
    let (code, message, details, retryable) = envelope_error(error);
    ApiFailure {
        code,
        message,
        details,
        retryable,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResourceKind {
    Summary,
    Layers,
    Timeline,
    Palette,
    Metadata,
    Preview,
    History,
    Context,
}

#[derive(Clone, Debug)]
pub(crate) enum ResourceTarget {
    WorkspaceDocuments,
    Artifact(String),
    Document {
        doc: String,
        kind: ResourceKind,
        query: Option<String>,
        is_alias: bool,
    },
}

fn parse_kind(segment: &str, allow_history: bool) -> Result<ResourceKind, String> {
    match segment {
        "layers" => Ok(ResourceKind::Layers),
        "timeline" => Ok(ResourceKind::Timeline),
        "palette" => Ok(ResourceKind::Palette),
        "metadata" => Ok(ResourceKind::Metadata),
        "preview" => Ok(ResourceKind::Preview),
        "history" if allow_history => Ok(ResourceKind::History),
        "context" => Ok(ResourceKind::Context),
        other => Err(format!("unknown resource kind: {other}")),
    }
}

pub(crate) fn parse_resource_uri(uri: &str) -> Result<ResourceTarget, String> {
    let Some(rest) = uri.strip_prefix("pixora://") else {
        return Err("unsupported URI scheme".into());
    };
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query.to_string())),
        None => (rest, None),
    };
    let mut segments_iter = path.split('/');
    let authority = segments_iter.next().unwrap_or("");
    let segments: Vec<&str> = segments_iter.collect();
    match authority {
        "workspace" => {
            if segments.as_slice() == ["documents"] && query.is_none() {
                Ok(ResourceTarget::WorkspaceDocuments)
            } else {
                Err("unknown workspace resource".into())
            }
        }
        "artifacts" => {
            if segments.len() == 1 && !segments[0].is_empty() && query.is_none() {
                Ok(ResourceTarget::Artifact(segments[0].to_string()))
            } else {
                Err("invalid artifact URI".into())
            }
        }
        "document" => {
            if segments.first().copied() != Some("current") {
                return Err("document alias must start with pixora://document/current".into());
            }
            let kind = if segments.len() == 1 {
                ResourceKind::Summary
            } else if segments.len() == 2 {
                parse_kind(segments[1], false)?
            } else {
                return Err("invalid document alias path".into());
            };
            if query.is_some() && !matches!(kind, ResourceKind::Preview | ResourceKind::Context) {
                return Err("query parameters are only allowed for preview and context".into());
            }
            Ok(ResourceTarget::Document {
                doc: "active".into(),
                kind,
                query,
                is_alias: true,
            })
        }
        "documents" => {
            if segments.is_empty() || segments[0].is_empty() || segments.len() > 2 {
                return Err("invalid documents URI".into());
            }
            let doc = segments[0].to_string();
            let kind = if segments.len() == 1 {
                ResourceKind::Summary
            } else {
                parse_kind(segments[1], true)?
            };
            if query.is_some() && !matches!(kind, ResourceKind::Preview | ResourceKind::Context) {
                return Err("query parameters are only allowed for preview and context".into());
            }
            Ok(ResourceTarget::Document {
                doc,
                kind,
                query,
                is_alias: false,
            })
        }
        _ => Err("unknown resource authority".into()),
    }
}

fn parse_preview_query(query: &str) -> Result<JsonValue, String> {
    let mut out = JsonValue::empty_object();
    if query.is_empty() {
        return Ok(out);
    }
    for pair in query.split('&') {
        if pair.is_empty() {
            return Err("empty query pair".into());
        }
        let Some((key, value)) = pair.split_once('=') else {
            return Err("query item must be key=value".into());
        };
        if !matches!(key, "frame_index" | "scale" | "max_width" | "max_height") {
            return Err(format!("unsupported preview query parameter: {key}"));
        }
        let Ok(number) = value.parse::<i64>() else {
            return Err(format!("query parameter {key} must be an integer"));
        };
        if number < 0 {
            return Err(format!("query parameter {key} must be non-negative"));
        }
        if out.get(key).is_some() {
            return Err(format!("duplicate query parameter: {key}"));
        }
        out.insert(key.to_string(), number);
    }
    Ok(out)
}

const CONTEXT_SECTIONS: &[&str] = &[
    "document",
    "animation",
    "layers",
    "frames",
    "tags",
    "palette",
    "selection",
    "history",
    "lease",
    "editing_context",
    "cels",
    "analysis",
];

fn parse_context_query(query: &str) -> Result<JsonValue, String> {
    let mut out = JsonValue::empty_object();
    if query.is_empty() {
        return Ok(out);
    }
    for pair in query.split('&') {
        if pair.is_empty() {
            return Err("empty query pair".into());
        }
        let Some((key, value)) = pair.split_once('=') else {
            return Err("query item must be key=value".into());
        };
        if out.get(key).is_some() {
            return Err(format!("duplicate query parameter: {key}"));
        }
        match key {
            "detail" => {
                if !matches!(value, "summary" | "standard" | "full") {
                    return Err("query parameter detail must be one of summary, standard, full".into());
                }
                out.insert(key.to_string(), JsonValue::String(value.to_string()));
            }
            "token_budget" => {
                let Ok(number) = value.parse::<i64>() else {
                    return Err("query parameter token_budget must be an integer".into());
                };
                if number <= 0 {
                    return Err("query parameter token_budget must be positive".into());
                }
                out.insert(key.to_string(), number);
            }
            "sections" => {
                if value.is_empty() {
                    return Err("query parameter sections must be a comma-separated list".into());
                }
                let mut sections: Vec<JsonValue> = Vec::new();
                for name in value.split(',') {
                    if !CONTEXT_SECTIONS.contains(&name) {
                        return Err(format!("unsupported context section: {name}"));
                    }
                    if sections.iter().any(|existing| existing.as_str() == Some(name)) {
                        return Err(format!("duplicate context section: {name}"));
                    }
                    sections.push(JsonValue::String(name.to_string()));
                }
                out.insert(key.to_string(), JsonValue::Array(sections));
            }
            other => return Err(format!("unsupported context query parameter: {other}")),
        }
    }
    Ok(out)
}

fn resource_annotation(priority: f64) -> JsonValue {
    JsonValue::object([
        (
            "audience",
            JsonValue::array([JsonValue::String("assistant".into())]),
        ),
        ("priority", JsonValue::Float(priority)),
    ])
}

fn resource_entry(
    uri: String,
    name: &str,
    title: &str,
    description: &str,
    mime_type: &str,
    priority: f64,
    size: Option<u64>,
) -> JsonValue {
    let mut obj = JsonValue::object([
        ("uri", uri.into()),
        ("name", name.into()),
        ("title", title.into()),
        ("description", description.into()),
        ("mimeType", mime_type.into()),
        ("annotations", resource_annotation(priority)),
    ]);
    if let Some(size) = size {
        obj.insert("size", size);
    }
    obj
}

fn document_resource_specs(doc_id: &str) -> Vec<(String, &'static str, &'static str, &'static str, f64)> {
    let base = format!("pixora://documents/{doc_id}");
    vec![
        (base.clone(), "summary", "Document summary", JSON_MIME, 0.9),
        (
            format!("{base}/layers"),
            "layers",
            "Document layers",
            JSON_MIME,
            0.6,
        ),
        (
            format!("{base}/timeline"),
            "timeline",
            "Document timeline",
            JSON_MIME,
            0.6,
        ),
        (
            format!("{base}/palette"),
            "palette",
            "Document palette",
            JSON_MIME,
            0.6,
        ),
        (
            format!("{base}/metadata"),
            "metadata",
            "Document metadata",
            JSON_MIME,
            0.3,
        ),
        (
            format!("{base}/preview"),
            "preview",
            "Document preview",
            PNG_MIME,
            0.9,
        ),
        (
            format!("{base}/history"),
            "history",
            "Document history",
            JSON_MIME,
            0.3,
        ),
        (
            format!("{base}/context"),
            "context",
            "Document AI context",
            JSON_MIME,
            0.9,
        ),
    ]
}

fn alias_resource_specs() -> Vec<(String, &'static str, &'static str, &'static str, f64)> {
    vec![
        (
            "pixora://document/current".into(),
            "summary",
            "Current document summary",
            JSON_MIME,
            0.9,
        ),
        (
            "pixora://document/current/layers".into(),
            "layers",
            "Current document layers",
            JSON_MIME,
            0.6,
        ),
        (
            "pixora://document/current/timeline".into(),
            "timeline",
            "Current document timeline",
            JSON_MIME,
            0.6,
        ),
        (
            "pixora://document/current/palette".into(),
            "palette",
            "Current document palette",
            JSON_MIME,
            0.6,
        ),
        (
            "pixora://document/current/metadata".into(),
            "metadata",
            "Current document metadata",
            JSON_MIME,
            0.3,
        ),
        (
            "pixora://document/current/preview".into(),
            "preview",
            "Current document preview",
            PNG_MIME,
            0.9,
        ),
        (
            "pixora://document/current/context".into(),
            "context",
            "Current document AI context",
            JSON_MIME,
            0.9,
        ),
    ]
}

struct ResourceContent {
    uri: String,
    mime_type: String,
    text: Option<String>,
    blob: Option<String>,
    meta: JsonValue,
    ttl_ms: u64,
}

fn json_resource(uri: String, value: JsonValue, meta: JsonValue, ttl_ms: u64) -> ResourceContent {
    ResourceContent {
        uri,
        mime_type: JSON_MIME.to_string(),
        text: Some(value.to_json_string()),
        blob: None,
        meta,
        ttl_ms,
    }
}

fn meta_fields(entries: impl IntoIterator<Item = (&'static str, JsonValue)>) -> JsonValue {
    JsonValue::object(entries)
}

fn resource_api_error(id: &JsonValue, uri: Option<&str>, failure: &ApiFailure) -> JsonValue {
    let uri_value = uri.map_or(JsonValue::Null, |u| JsonValue::String(u.to_string()));
    match failure.code.as_str() {
        "NO_ACTIVE_DOCUMENT" => error_response(
            id.clone(),
            INVALID_PARAMS,
            "Resource not found",
            Some(JsonValue::object([
                ("uri", uri_value),
                ("code", "RESOURCE_NOT_FOUND".into()),
                ("reason", "no_active_document".into()),
                ("message", failure.message.clone().into()),
            ])),
        ),
        "FRAME_NOT_FOUND" => error_response(
            id.clone(),
            INVALID_PARAMS,
            "Resource not found",
            Some(JsonValue::object([
                ("uri", uri_value),
                ("code", "FRAME_NOT_FOUND".into()),
                ("message", failure.message.clone().into()),
            ])),
        ),
        "LIMIT_EXCEEDED" => {
            let mut data = JsonValue::object([
                ("uri", uri_value),
                ("code", "LIMIT_EXCEEDED".into()),
                ("message", failure.message.clone().into()),
                (
                    "hint",
                    "Reduce the requested scope or use the corresponding tool with explicit limits.".into(),
                ),
            ]);
            if let Some(details) = &failure.details {
                data.insert("details", details.clone());
            }
            error_response(id.clone(), INVALID_PARAMS, "Resource exceeds limits", Some(data))
        }
        "DOCUMENT_NOT_FOUND"
        | "ARTIFACT_NOT_FOUND"
        | "LAYER_NOT_FOUND"
        | "PALETTE_NOT_FOUND"
        | "TAG_NOT_FOUND"
        | "NOT_FOUND"
        | "PERMISSION_DENIED"
        | "TRANSACTION_NOT_OWNER"
        | "TRANSACTION_EXPIRED"
        | "LEASE_REVOKED" => error_response(
            id.clone(),
            INVALID_PARAMS,
            "Resource not found",
            Some(JsonValue::object([
                ("uri", uri_value),
                ("code", "RESOURCE_NOT_FOUND".into()),
                ("domain_code", failure.code.clone().into()),
            ])),
        ),
        "INVALID_URI" => error_response(
            id.clone(),
            INVALID_PARAMS,
            "Invalid resource URI",
            Some(JsonValue::object([
                ("uri", uri_value),
                ("code", "INVALID_URI".into()),
                ("message", failure.message.clone().into()),
            ])),
        ),
        "INVALID_ARGUMENT" | "INVALID_COORDINATES" | "OUT_OF_BOUNDS" | "VALUE_OUT_OF_RANGE" => {
            error_response(
                id.clone(),
                INVALID_PARAMS,
                "Invalid params",
                Some(JsonValue::object([
                    ("uri", uri_value),
                    ("code", "INVALID_ARGUMENT".into()),
                    ("message", failure.message.clone().into()),
                ])),
            )
        }
        _ => error_response(
            id.clone(),
            INTERNAL_ERROR,
            "Internal error",
            Some(JsonValue::object([
                ("uri", uri_value),
                ("code", "INTERNAL_ERROR".into()),
                ("domain_code", failure.code.clone().into()),
                ("retryable", failure.retryable.into()),
            ])),
        ),
    }
}

impl McpServer {
    fn api_data(
        &mut self,
        operation: &str,
        params: JsonValue,
        meta: &MetaInfo,
    ) -> Result<JsonValue, ApiFailure> {
        let envelope = self.call_api_envelope(operation, params, meta);
        if envelope.get("ok").and_then(JsonValue::as_bool) == Some(true) {
            Ok(envelope.get("data").cloned().unwrap_or(JsonValue::Null))
        } else {
            Err(failure_from_envelope(&envelope))
        }
    }

    fn build_resource_list(&mut self, meta: &MetaInfo) -> Result<Vec<JsonValue>, ApiFailure> {
        let mut entries = Vec::new();
        entries.push(resource_entry(
            "pixora://workspace/documents".into(),
            "workspace_documents",
            "Workspace documents",
            "Open documents visible to this principal, with revisions and leases.",
            JSON_MIME,
            0.3,
            None,
        ));
        // A disconnected attached Desktop must not make resources/list fail:
        // OpenCode/OpenChamber list resources during tool/session setup and log
        // transport errors for failed/slow resource requests. Return the static
        // workspace resource and let resources/read report ATTACHED_UNAVAILABLE.
        let workspace = match self.api_data("get_workspace_state", JsonValue::empty_object(), meta) {
            Ok(workspace) => Some(workspace),
            Err(failure) if failure.code == "ATTACHED_UNAVAILABLE" => None,
            Err(failure) => return Err(failure),
        };
        if let Some(workspace) = &workspace {
            let mut active_document: Option<String> = workspace
                .get("active_document_id")
                .and_then(JsonValue::as_str)
                .map(str::to_string);
            if let Some(documents) = workspace.get("documents").and_then(JsonValue::as_array) {
                for document in documents {
                    let Some(doc_id) = document.get("document_id").and_then(JsonValue::as_str) else {
                        continue;
                    };
                    for (uri, name, title, mime, priority) in document_resource_specs(doc_id) {
                        entries.push(resource_entry(
                            uri,
                            name,
                            title,
                            "Read-only committed resource of an open Pixora document.",
                            mime,
                            priority,
                            None,
                        ));
                    }
                    if active_document.is_none() {
                        active_document = Some(doc_id.to_string());
                    }
                }
            }
            if active_document.is_some() {
                for (uri, name, title, mime, priority) in alias_resource_specs() {
                    entries.push(resource_entry(
                        uri,
                        name,
                        title,
                        "Alias for the principal's active document (resolved in content.uri).",
                        mime,
                        priority,
                        None,
                    ));
                }
            }
        }
        let limit = self.config.policy.limits.max_page_size.clamp(1, 200) as i64;
        let artifacts = match self.api_data(
            "list_artifacts",
            JsonValue::object([("limit", limit.into())]),
            meta,
        ) {
            Ok(artifacts) => Some(artifacts),
            Err(failure) if failure.code == "ATTACHED_UNAVAILABLE" => None,
            Err(failure) => return Err(failure),
        };
        if let Some(artifacts) = &artifacts {
            if let Some(items) = artifacts.get("artifacts").and_then(JsonValue::as_array) {
                for artifact in items {
                    let Some(artifact_id) = artifact.get("artifact_id").and_then(JsonValue::as_str) else {
                        continue;
                    };
                    let media_type = artifact
                        .get("media_type")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("application/octet-stream");
                    let title = artifact
                        .get("label")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("Stored artifact");
                    let bytes = artifact
                        .get("bytes")
                        .and_then(JsonValue::as_i64)
                        .and_then(|b| u64::try_from(b).ok());
                    entries.push(resource_entry(
                        format!("pixora://artifacts/{artifact_id}"),
                        "artifact",
                        title,
                        "Stored preview/export artifact (TTL limited).",
                        media_type,
                        0.3,
                        bytes,
                    ));
                }
            }
        }
        Ok(entries)
    }

    pub(crate) fn handle_resources_list(
        &mut self,
        id: &JsonValue,
        params: &JsonValue,
        meta: &MetaInfo,
    ) -> Vec<JsonValue> {
        let cursor = match params.get("cursor") {
            None | Some(JsonValue::Null) => None,
            Some(JsonValue::String(value)) => Some(value.as_str()),
            Some(_) => {
                return vec![error_response(
                    id.clone(),
                    INVALID_PARAMS,
                    "cursor must be a string",
                    Some(JsonValue::object([("field", "cursor".into())])),
                )];
            }
        };
        let entries = match self.build_resource_list(meta) {
            Ok(entries) => entries,
            Err(failure) => {
                return vec![resource_api_error(id, None, &failure)];
            }
        };
        let offset = if let Some(cursor) = cursor {
            match decode_cursor(cursor, "res", 1).and_then(|parts| parts[0].parse::<usize>().ok()) {
                Some(offset) if offset <= entries.len() => offset,
                _ => {
                    return vec![error_response(
                        id.clone(),
                        INVALID_PARAMS,
                        "Invalid resources/list cursor",
                        Some(JsonValue::object([
                            ("code", "INVALID_ARGUMENT".into()),
                            ("field", "cursor".into()),
                        ])),
                    )];
                }
            }
        } else {
            0
        };
        let page_size = if self.is_legacy() {
            entries.len().max(1)
        } else {
            self.config.resource_page_size.clamp(1, 200)
        };
        let end = offset.saturating_add(page_size).min(entries.len());
        let page = entries[offset..end].to_vec();
        let mut result = JsonValue::object([
            ("resultType", "complete".into()),
            ("resources", JsonValue::array(page)),
            ("ttlMs", 10_000i64.into()),
            ("cacheScope", "private".into()),
        ]);
        if end < entries.len() {
            result.insert("nextCursor", encode_cursor("res", &[&end.to_string()]));
        }
        vec![success_response(id.clone(), result)]
    }

    pub(crate) fn handle_resources_templates_list(
        &mut self,
        id: &JsonValue,
        _params: &JsonValue,
        _meta: &MetaInfo,
    ) -> Vec<JsonValue> {
        let template = |uri_template: &str, name: &str, title: &str, description: &str, mime_type: &str| {
            JsonValue::object([
                ("uriTemplate", uri_template.into()),
                ("name", name.into()),
                ("title", title.into()),
                ("description", description.into()),
                ("mimeType", mime_type.into()),
            ])
        };
        let templates = vec![
            template(
                "pixora://documents/{document_id}",
                "document_summary",
                "Document summary",
                "Summary of an open document by resolved id.",
                JSON_MIME,
            ),
            template(
                "pixora://documents/{document_id}/layers",
                "document_layers",
                "Document layers",
                "Layer tree in depth-first bottom-up order.",
                JSON_MIME,
            ),
            template(
                "pixora://documents/{document_id}/timeline",
                "document_timeline",
                "Document timeline",
                "Frames and animation tags of a document.",
                JSON_MIME,
            ),
            template(
                "pixora://documents/{document_id}/palette",
                "document_palette",
                "Document palette",
                "Active palette at the first frame and palette list.",
                JSON_MIME,
            ),
            template(
                "pixora://documents/{document_id}/metadata",
                "document_metadata",
                "Document metadata",
                "Title, timestamps, app version and document settings.",
                JSON_MIME,
            ),
            template(
                "pixora://documents/{document_id}/preview{?frame_index,scale,max_width,max_height}",
                "document_preview",
                "Document preview",
                "Deterministic PNG preview of a frame (query parameters select frame and limits).",
                PNG_MIME,
            ),
            template(
                "pixora://documents/{document_id}/history",
                "document_history",
                "Document history",
                "Undo/Redo state and newest history entries on the current branch.",
                JSON_MIME,
            ),
            template(
                "pixora://documents/{document_id}/context{?detail,token_budget,sections}",
                "document_context",
                "Document AI context",
                "Compact deterministic AI context snapshot with revision/epoch/state hash/context_seq; query selects detail, token budget and sections.",
                JSON_MIME,
            ),
            template(
                "pixora://artifacts/{artifact_id}",
                "artifact",
                "Artifact",
                "Stored preview or export artifact by id.",
                "*/*",
            ),
        ];
        vec![success_response(
            id.clone(),
            JsonValue::object([
                ("resultType", "complete".into()),
                ("resourceTemplates", JsonValue::array(templates)),
                ("ttlMs", 300_000i64.into()),
                ("cacheScope", "private".into()),
            ]),
        )]
    }

    pub(crate) fn handle_resources_read(
        &mut self,
        id: &JsonValue,
        params: &JsonValue,
        meta: &MetaInfo,
    ) -> Vec<JsonValue> {
        let Some(uri) = params.get("uri").and_then(JsonValue::as_str) else {
            return vec![error_response(
                id.clone(),
                INVALID_PARAMS,
                "resources/read requires params.uri",
                Some(JsonValue::object([("field", "uri".into())])),
            )];
        };
        let target = match parse_resource_uri(uri) {
            Ok(target) => target,
            Err(reason) => {
                return vec![error_response(
                    id.clone(),
                    INVALID_PARAMS,
                    "Invalid resource URI",
                    Some(JsonValue::object([
                        ("uri", uri.into()),
                        ("code", "INVALID_URI".into()),
                        ("reason", reason.into()),
                    ])),
                )];
            }
        };
        let outcome = match target {
            ResourceTarget::WorkspaceDocuments => self.read_workspace(uri, meta),
            ResourceTarget::Artifact(artifact_id) => self.read_artifact(uri, &artifact_id, meta),
            ResourceTarget::Document {
                doc,
                kind,
                query,
                is_alias,
            } => self.read_document(uri, &doc, kind, query.as_deref(), is_alias, meta),
        };
        match outcome {
            Ok(content) => {
                let mut item = JsonValue::object([
                    ("uri", content.uri.into()),
                    ("mimeType", content.mime_type.into()),
                ]);
                if let Some(text) = content.text {
                    item.insert("text", text);
                }
                if let Some(blob) = content.blob {
                    item.insert("blob", blob);
                }
                if content.meta.as_object().is_some_and(|obj| !obj.is_empty()) {
                    item.insert("_meta", content.meta);
                }
                vec![success_response(
                    id.clone(),
                    JsonValue::object([
                        ("resultType", "complete".into()),
                        ("contents", JsonValue::array([item])),
                        ("ttlMs", content.ttl_ms.into()),
                        ("cacheScope", "private".into()),
                    ]),
                )]
            }
            Err(failure) => vec![resource_api_error(id, Some(uri), &failure)],
        }
    }

    fn read_document(
        &mut self,
        requested_uri: &str,
        doc_param: &str,
        kind: ResourceKind,
        query: Option<&str>,
        is_alias: bool,
        meta: &MetaInfo,
    ) -> Result<ResourceContent, ApiFailure> {
        let doc_arg = JsonValue::object([("document_id", doc_param.into())]);
        match kind {
            ResourceKind::Summary => {
                let data = self.api_data("get_document_info", doc_arg, meta)?;
                let doc_id = data
                    .get("document_id")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(doc_param)
                    .to_string();
                let revision = data.get("revision").cloned().unwrap_or(JsonValue::Null);
                let resolved = format!("pixora://documents/{doc_id}");
                let mut value = data;
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("resource".to_string(), JsonValue::String("summary".into()));
                    obj.insert("resolved_uri".to_string(), JsonValue::String(resolved.clone()));
                }
                let mut fields = vec![("document_id", doc_id.clone().into()), ("revision", revision)];
                if is_alias || requested_uri != resolved {
                    fields.push(("resolved_from", requested_uri.into()));
                }
                Ok(json_resource(resolved, value, meta_fields(fields), 5_000))
            }
            ResourceKind::Layers => {
                let limit = self.config.policy.limits.max_page_size.clamp(1, 500) as i64;
                let data = self.api_data(
                    "get_layers",
                    JsonValue::object([
                        ("document_id", doc_param.into()),
                        ("limit", limit.into()),
                        ("include_hidden", true.into()),
                    ]),
                    meta,
                )?;
                let doc_id = data
                    .get("document_id")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(doc_param)
                    .to_string();
                let resolved = format!("pixora://documents/{doc_id}/layers");
                let layers = data.get("layers").cloned().unwrap_or(JsonValue::Null);
                let total = data.get("total").cloned().unwrap_or(0.into());
                let truncated = data.get("next_cursor").is_some();
                let value = JsonValue::object([
                    ("resource", "layers".into()),
                    ("resolved_uri", resolved.clone().into()),
                    ("document_id", doc_id.clone().into()),
                    (
                        "revision",
                        data.get("revision").cloned().unwrap_or(JsonValue::Null),
                    ),
                    ("layers", layers),
                    ("total", total),
                    ("truncated", truncated.into()),
                    (
                        "hint",
                        if truncated {
                            "Use get_layers with cursor/limit for pagination.".into()
                        } else {
                            JsonValue::Null
                        },
                    ),
                ]);
                let fields = meta_fields([
                    ("document_id", doc_id.into()),
                    (
                        "revision",
                        data.get("revision").cloned().unwrap_or(JsonValue::Null),
                    ),
                ]);
                Ok(json_resource(resolved, value, fields, 5_000))
            }
            ResourceKind::Timeline => {
                let limit = self.config.policy.limits.max_page_size.clamp(1, 500) as i64;
                let animation = self.api_data("get_animation_info", doc_arg.clone(), meta)?;
                let timeline = self.api_data(
                    "get_timeline",
                    JsonValue::object([
                        ("document_id", doc_param.into()),
                        ("frame_limit", limit.into()),
                        ("include_cels", false.into()),
                    ]),
                    meta,
                )?;
                let doc_id = timeline
                    .get("document_id")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(doc_param)
                    .to_string();
                let revision = timeline.get("revision").cloned().unwrap_or(JsonValue::Null);
                let resolved = format!("pixora://documents/{doc_id}/timeline");
                let frames = timeline.get("frames").cloned().unwrap_or(JsonValue::Null);
                let tags = timeline.get("tags").cloned().unwrap_or(JsonValue::Null);
                let frame_count = animation
                    .get("frame_count")
                    .and_then(JsonValue::as_i64)
                    .unwrap_or(0);
                let shown = frames.as_array().map_or(0, |items| items.len()) as i64;
                let truncated = shown < frame_count;
                let value = JsonValue::object([
                    ("resource", "timeline".into()),
                    ("resolved_uri", resolved.clone().into()),
                    ("document_id", doc_id.clone().into()),
                    ("revision", revision.clone()),
                    (
                        "frame_count",
                        animation.get("frame_count").cloned().unwrap_or(0.into()),
                    ),
                    (
                        "total_duration_ms",
                        animation.get("total_duration_ms").cloned().unwrap_or(0.into()),
                    ),
                    (
                        "fps_estimate",
                        animation
                            .get("fps_estimate")
                            .cloned()
                            .unwrap_or(JsonValue::Float(0.0)),
                    ),
                    ("frames", frames),
                    ("tags", tags),
                    ("truncated", truncated.into()),
                    (
                        "hint",
                        if truncated {
                            "Use get_timeline with frame limits for full pagination.".into()
                        } else {
                            JsonValue::Null
                        },
                    ),
                ]);
                let fields = meta_fields([("document_id", doc_id.into()), ("revision", revision)]);
                Ok(json_resource(resolved, value, fields, 5_000))
            }
            ResourceKind::Palette => {
                let palettes = self.api_data("get_palettes", doc_arg.clone(), meta)?;
                let doc_id = palettes
                    .get("document_id")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(doc_param)
                    .to_string();
                let revision = palettes.get("revision").cloned().unwrap_or(JsonValue::Null);
                let list = palettes
                    .get("palettes")
                    .and_then(JsonValue::as_array)
                    .map(|items| items.to_vec())
                    .unwrap_or_default();
                let active_id = list
                    .iter()
                    .find(|palette| palette.get("active").and_then(JsonValue::as_bool) == Some(true))
                    .and_then(|palette| palette.get("palette_id"))
                    .and_then(JsonValue::as_str)
                    .map(str::to_string);
                let palette_value = if let Some(palette_id) = active_id {
                    self.api_data(
                        "get_palette",
                        JsonValue::object([
                            ("document_id", doc_param.into()),
                            ("palette_id", palette_id.into()),
                            ("entry_limit", 256.into()),
                        ]),
                        meta,
                    )?
                } else {
                    JsonValue::Null
                };
                let resolved = format!("pixora://documents/{doc_id}/palette");
                let note = if palette_value.is_null() {
                    "No palette is active at the first frame; use get_palette or create_palette."
                } else {
                    "palette is the active palette at the first frame; use get_palette for other frames."
                };
                let value = JsonValue::object([
                    ("resource", "palette".into()),
                    ("resolved_uri", resolved.clone().into()),
                    ("document_id", doc_id.clone().into()),
                    ("revision", revision.clone()),
                    ("palette", palette_value),
                    ("palettes", JsonValue::Array(list)),
                    ("note", note.into()),
                ]);
                let fields = meta_fields([("document_id", doc_id.into()), ("revision", revision)]);
                Ok(json_resource(resolved, value, fields, 5_000))
            }
            ResourceKind::Metadata => {
                let info = self.api_data("get_document_info", doc_arg.clone(), meta)?;
                let structure = self.api_data(
                    "get_document_structure",
                    JsonValue::object([
                        ("document_id", doc_param.into()),
                        (
                            "sections",
                            JsonValue::array(["settings".into(), "metadata".into()]),
                        ),
                    ]),
                    meta,
                )?;
                let doc_id = info
                    .get("document_id")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(doc_param)
                    .to_string();
                let revision = info.get("revision").cloned().unwrap_or(JsonValue::Null);
                let resolved = format!("pixora://documents/{doc_id}/metadata");
                let to_iso = |value: Option<&JsonValue>| -> JsonValue {
                    value
                        .and_then(JsonValue::as_i64)
                        .and_then(|ms| u64::try_from(ms).ok())
                        .map_or(JsonValue::Null, |ms| iso8601_ms(ms).into())
                };
                let app_version = info
                    .get("metadata")
                    .and_then(|metadata| metadata.get("app_version"))
                    .cloned()
                    .unwrap_or(JsonValue::Null);
                let title = info.get("title").cloned().unwrap_or(JsonValue::Null);
                let value = JsonValue::object([
                    ("resource", "metadata".into()),
                    ("resolved_uri", resolved.clone().into()),
                    ("document_id", doc_id.clone().into()),
                    ("revision", revision.clone()),
                    ("title", title),
                    ("created_at", to_iso(info.get("created_at"))),
                    ("modified_at", to_iso(info.get("modified_at"))),
                    ("app_version", app_version),
                    (
                        "settings",
                        structure.get("settings").cloned().unwrap_or(JsonValue::Null),
                    ),
                ]);
                let fields = meta_fields([("document_id", doc_id.into()), ("revision", revision)]);
                Ok(json_resource(resolved, value, fields, 5_000))
            }
            ResourceKind::Preview => {
                let mut args = JsonValue::object([
                    ("document_id", doc_param.into()),
                    ("target", "frame".into()),
                    ("frame_index", 0i64.into()),
                ]);
                if let Some(query) = query {
                    let parsed = parse_preview_query(query).map_err(|reason| ApiFailure {
                        code: "INVALID_URI".into(),
                        message: reason,
                        details: None,
                        retryable: false,
                    })?;
                    if let Some(obj) = args.as_object_mut() {
                        if let Some(map) = parsed.as_object() {
                            for (key, value) in map {
                                obj.insert(key.clone(), value.clone());
                            }
                        }
                    }
                }
                let frame_index = args.get("frame_index").and_then(JsonValue::as_i64).unwrap_or(0);
                let data = self.api_data("get_document_preview", args, meta)?;
                let doc_id = data
                    .get("document_id")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(doc_param)
                    .to_string();
                let revision = data.get("revision").cloned().unwrap_or(JsonValue::Null);
                let suffix = query.map_or(String::new(), |q| format!("?{q}"));
                let resolved = format!("pixora://documents/{doc_id}/preview{suffix}");
                let blob = data
                    .get("preview")
                    .and_then(|preview| preview.get("bytes_base64"))
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_string();
                let width = data.get("width").cloned().unwrap_or(0.into());
                let height = data.get("height").cloned().unwrap_or(0.into());
                let effective_scale = data
                    .get("effective_scale")
                    .cloned()
                    .unwrap_or(JsonValue::Float(1.0));
                let meta_obj = meta_fields([
                    ("document_id", doc_id.into()),
                    ("revision", revision),
                    ("frame_index", frame_index.into()),
                    ("width", width),
                    ("height", height),
                    ("effective_scale", effective_scale),
                    ("background", "transparent".into()),
                ]);
                Ok(ResourceContent {
                    uri: resolved,
                    mime_type: PNG_MIME.to_string(),
                    text: None,
                    blob: Some(blob),
                    meta: meta_obj,
                    ttl_ms: 5_000,
                })
            }
            ResourceKind::History => {
                let state = self.api_data("get_undo_redo_state", doc_arg, meta)?;
                let limit = self
                    .config
                    .policy
                    .limits
                    .max_resource_history_entries
                    .clamp(1, 20) as i64;
                let history = self.api_data(
                    "get_history",
                    JsonValue::object([("document_id", doc_param.into()), ("limit", limit.into())]),
                    meta,
                )?;
                let doc_id = state
                    .get("document_id")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(doc_param)
                    .to_string();
                let revision = state.get("revision").cloned().unwrap_or(JsonValue::Null);
                let resolved = format!("pixora://documents/{doc_id}/history");
                let mut value = JsonValue::object([
                    ("resource", "history".into()),
                    ("resolved_uri", resolved.clone().into()),
                    ("document_id", doc_id.clone().into()),
                    ("revision", revision.clone()),
                    ("state", state.get("state").cloned().unwrap_or(JsonValue::Null)),
                    ("entries", history.get("entries").cloned().unwrap_or(JsonValue::Null)),
                    (
                        "hint",
                        "Showing the newest entries on the current branch. Use get_history for full pagination."
                            .into(),
                    ),
                ]);
                if let Some(next) = history.get("next_cursor") {
                    value.insert("next_cursor", next.clone());
                }
                let fields = meta_fields([("document_id", doc_id.into()), ("revision", revision)]);
                Ok(json_resource(resolved, value, fields, 5_000))
            }
            ResourceKind::Context => {
                let mut args = JsonValue::object([("document_id", doc_param.into())]);
                if let Some(query) = query {
                    let parsed = parse_context_query(query).map_err(|reason| ApiFailure {
                        code: "INVALID_URI".into(),
                        message: reason,
                        details: None,
                        retryable: false,
                    })?;
                    if let Some(obj) = args.as_object_mut() {
                        if let Some(map) = parsed.as_object() {
                            for (key, value) in map {
                                obj.insert(key.clone(), value.clone());
                            }
                        }
                    }
                }
                let data = self.api_data("get_document_context", args, meta)?;
                let doc_id = data
                    .get("document_id")
                    .and_then(JsonValue::as_str)
                    .unwrap_or(doc_param)
                    .to_string();
                let revision = data.get("revision").cloned().unwrap_or(JsonValue::Null);
                let revision_epoch = data.get("revision_epoch").cloned().unwrap_or(JsonValue::Null);
                let state_hash = data.get("state_hash").cloned().unwrap_or(JsonValue::Null);
                let context_seq = data.get("context_seq").cloned().unwrap_or(JsonValue::Null);
                let staged = data.get("staged").cloned().unwrap_or(JsonValue::Bool(false));
                let suffix = query
                    .filter(|q| !q.is_empty())
                    .map_or(String::new(), |q| format!("?{q}"));
                let resolved = format!("pixora://documents/{doc_id}/context{suffix}");
                let mut value = data;
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("resource".to_string(), JsonValue::String("context".into()));
                    obj.insert("resolved_uri".to_string(), JsonValue::String(resolved.clone()));
                }
                let mut fields = vec![
                    ("document_id", doc_id.clone().into()),
                    ("revision", revision),
                    ("revision_epoch", revision_epoch),
                    ("state_hash", state_hash),
                    ("context_seq", context_seq),
                    ("staged", staged),
                ];
                if is_alias || requested_uri != resolved {
                    fields.push(("resolved_from", requested_uri.into()));
                }
                Ok(json_resource(resolved, value, meta_fields(fields), 5_000))
            }
        }
    }

    fn read_workspace(
        &mut self,
        _requested_uri: &str,
        meta: &MetaInfo,
    ) -> Result<ResourceContent, ApiFailure> {
        let data = self.api_data("get_workspace_state", JsonValue::empty_object(), meta)?;
        let mut value = data;
        if let Some(obj) = value.as_object_mut() {
            let truncated = obj
                .get("documents")
                .and_then(JsonValue::as_array)
                .is_some_and(|docs| docs.len() >= 200);
            obj.insert(
                "resource".to_string(),
                JsonValue::String("workspace_documents".into()),
            );
            obj.insert(
                "resolved_uri".to_string(),
                JsonValue::String("pixora://workspace/documents".into()),
            );
            obj.insert("truncated".to_string(), JsonValue::Bool(truncated));
        }
        Ok(json_resource(
            "pixora://workspace/documents".into(),
            value,
            JsonValue::empty_object(),
            5_000,
        ))
    }

    fn read_artifact(
        &mut self,
        requested_uri: &str,
        artifact_id: &str,
        meta: &MetaInfo,
    ) -> Result<ResourceContent, ApiFailure> {
        let data = self.api_data(
            "get_artifact",
            JsonValue::object([
                ("artifact_id", artifact_id.into()),
                ("include_bytes", true.into()),
            ]),
            meta,
        )?;
        let artifact = data.get("artifact").cloned().unwrap_or(JsonValue::Null);
        let mime = artifact
            .get("media_type")
            .and_then(JsonValue::as_str)
            .unwrap_or("application/octet-stream")
            .to_string();
        let bytes_base64 = data
            .get("bytes_base64")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_string();
        let (text, blob) = if mime == JSON_MIME {
            match pixora_app::base64_decode(&bytes_base64).and_then(|bytes| String::from_utf8(bytes).ok()) {
                Some(text) => (Some(text), None),
                None => (None, Some(bytes_base64.clone())),
            }
        } else {
            (None, Some(bytes_base64.clone()))
        };
        let meta_obj = meta_fields([
            ("artifact_id", artifact_id.into()),
            ("media_type", mime.clone().into()),
            ("bytes", artifact.get("bytes").cloned().unwrap_or(0.into())),
        ]);
        Ok(ResourceContent {
            uri: requested_uri.to_string(),
            mime_type: mime,
            text,
            blob,
            meta: meta_obj,
            ttl_ms: 300_000,
        })
    }
}
