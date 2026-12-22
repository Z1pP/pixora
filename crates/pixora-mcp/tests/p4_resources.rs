//! P4 resources, subscriptions/listen and prompt template tests.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::*;
use pixora_app::{base64_decode, JsonValue};
use pixora_mcp::McpServer;

fn palette_document(server: &mut McpServer, id: i64, title: &str) -> (String, String, String) {
    let created = create_document(
        server,
        id,
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "indexed".into()),
            ("name", title.into()),
            (
                "initial_palette",
                obj(vec![
                    (
                        "entries",
                        JsonValue::array([
                            "#00000000".into(),
                            "#FF0000".into(),
                            "#00FF00".into(),
                            "#0000FF".into(),
                        ]),
                    ),
                    ("transparent_index", 0.into()),
                    ("name", "Test palette".into()),
                ]),
            ),
        ]),
    );
    (
        s(&created, "data.document_id").to_string(),
        s(&created, "data.layer_id").to_string(),
        s(&created, "data.frame_id").to_string(),
    )
}

fn list_all_resources(
    server: &mut McpServer,
    start_id: i64,
    client_caps: &JsonValue,
) -> (Vec<JsonValue>, i64) {
    let mut cursor: Option<String> = None;
    let mut entries = Vec::new();
    let mut id = start_id;
    loop {
        let mut params = JsonValue::empty_object();
        if let Some(token) = &cursor {
            params.insert("cursor".to_string(), JsonValue::String(token.clone()));
        }
        let messages = send(server, request(id, "resources/list", params, client_caps.clone()));
        let response = find_response(&messages, id);
        let result = response_result(&response);
        assert_eq!(s(result, "resultType"), "complete");
        assert_eq!(n(result, "ttlMs"), 10_000);
        assert_eq!(s(result, "cacheScope"), "private");
        let page = result
            .get("resources")
            .and_then(JsonValue::as_array)
            .expect("resources array");
        entries.extend(page.iter().cloned());
        cursor = result
            .get("nextCursor")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        id += 1;
        if cursor.is_none() {
            break;
        }
    }
    (entries, id)
}

fn read_resource_ok(server: &mut McpServer, id: i64, uri: &str, client_caps: &JsonValue) -> JsonValue {
    let messages = send(
        server,
        request(
            id,
            "resources/read",
            obj(vec![("uri", uri.into())]),
            client_caps.clone(),
        ),
    );
    let response = find_response(&messages, id);
    response_result(&response).clone()
}

fn read_resource_err(server: &mut McpServer, id: i64, uri: &str, client_caps: &JsonValue) -> JsonValue {
    let messages = send(
        server,
        request(
            id,
            "resources/read",
            obj(vec![("uri", uri.into())]),
            client_caps.clone(),
        ),
    );
    let response = find_response(&messages, id);
    assert_rpc_error(&response, -32602)
}

fn json_text(result: &JsonValue) -> JsonValue {
    assert_eq!(s(result, "resultType"), "complete");
    assert_eq!(s(result, "contents.0.mimeType"), "application/json");
    assert!(resolve(result, "contents.0").get("blob").is_none());
    let text = s(result, "contents.0.text");
    JsonValue::parse(text).unwrap_or_else(|error| panic!("invalid JSON resource text: {error}"))
}

fn notifications_of(messages: &[JsonValue]) -> Vec<(String, String, String)> {
    messages
        .iter()
        .filter(|message| message.get("id").is_none())
        .filter_map(|message| {
            let method = message.get("method").and_then(JsonValue::as_str)?;
            let params = message.get("params")?;
            let subscription = params
                .get("_meta")
                .and_then(|meta| meta.get("io.modelcontextprotocol/subscriptionId"))
                .map(JsonValue::to_json_string)
                .unwrap_or_default();
            let key = params
                .get("uri")
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_string();
            Some((method.to_string(), key, subscription))
        })
        .collect()
}

#[test]
fn resources_list_templates_and_reads() {
    let mut t = limited_page_server();
    let caps = caps(false, false);
    let (doc, layer, _frame) = palette_document(&mut t.server, 1, "Resource Doc");
    let drawn = tool_success(
        &mut t.server,
        2,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("x", 2.into()),
            ("y", 2.into()),
            ("color", obj(vec![("palette_index", 1.into())])),
        ]),
    );
    let revision = n(&drawn, "meta.revision");

    // Preview tool call creates an artifact and returns its resource link.
    let preview_response = tool_call_one(
        &mut t.server,
        3,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_index", 0.into()),
            ("scale", 2.into()),
            ("background", "checker".into()),
        ]),
        caps.clone(),
    );
    let preview_result = response_result(&preview_response);
    let preview_env = preview_result
        .get("structuredContent")
        .expect("preview structuredContent")
        .clone();
    let artifact_id = s(&preview_env, "data.artifact_id").to_string();
    let artifact_uri = format!("pixora://artifacts/{artifact_id}");
    assert_eq!(s(&preview_env, "data.resource_uri"), artifact_uri);
    let preview_png_b64 = s(preview_result, "content.0.data").to_string();
    let png_bytes = base64_decode(&preview_png_b64).expect("preview PNG base64");
    assert_eq!(&png_bytes[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

    // resources/list pagination (page size 3 in this server) covers 17 entries.
    let messages = send(
        &mut t.server,
        request(10, "resources/list", JsonValue::empty_object(), caps.clone()),
    );
    let first_response = find_response(&messages, 10);
    let first = response_result(&first_response);
    assert_eq!(s(first, "cacheScope"), "private");
    assert_eq!(n(first, "ttlMs"), 10_000);
    assert_eq!(
        first
            .get("resources")
            .and_then(JsonValue::as_array)
            .map(|r| r.len()),
        Some(3)
    );
    assert!(first.get("nextCursor").and_then(JsonValue::as_str).is_some());

    let (entries, next_id) = list_all_resources(&mut t.server, 11, &caps);
    assert_eq!(entries.len(), 17);
    let by_uri: BTreeMap<String, &JsonValue> = entries
        .iter()
        .map(|entry| (s(entry, "uri").to_string(), entry))
        .collect();
    let expected_uris = [
        "pixora://workspace/documents".to_string(),
        format!("pixora://documents/{doc}"),
        format!("pixora://documents/{doc}/layers"),
        format!("pixora://documents/{doc}/timeline"),
        format!("pixora://documents/{doc}/palette"),
        format!("pixora://documents/{doc}/metadata"),
        format!("pixora://documents/{doc}/preview"),
        format!("pixora://documents/{doc}/history"),
        format!("pixora://documents/{doc}/context"),
        "pixora://document/current".to_string(),
        "pixora://document/current/layers".to_string(),
        "pixora://document/current/timeline".to_string(),
        "pixora://document/current/palette".to_string(),
        "pixora://document/current/metadata".to_string(),
        "pixora://document/current/preview".to_string(),
        "pixora://document/current/context".to_string(),
        artifact_uri.clone(),
    ];
    for uri in &expected_uris {
        assert!(by_uri.contains_key(uri), "resources/list missing {uri}");
    }
    assert_eq!(by_uri.len(), expected_uris.len());
    for entry in &entries {
        assert!(!s(entry, "name").is_empty());
        assert!(!s(entry, "title").is_empty());
        assert!(!s(entry, "description").is_empty());
        assert!(!s(entry, "mimeType").is_empty());
        assert_eq!(s(entry, "annotations.audience.0"), "assistant");
        assert!(f(entry, "annotations.priority") > 0.0);
    }
    let preview_entry = by_uri
        .get(&format!("pixora://documents/{doc}/preview"))
        .expect("preview resource entry");
    assert_eq!(s(preview_entry, "mimeType"), "image/png");
    assert_eq!(s(preview_entry, "name"), "preview");
    let artifact_entry = by_uri.get(&artifact_uri).expect("artifact entry");
    assert_eq!(s(artifact_entry, "mimeType"), "image/png");
    assert_eq!(s(artifact_entry, "name"), "artifact");
    assert_eq!(n(artifact_entry, "size"), png_bytes.len() as i64);

    // Bad cursor is rejected.
    let bad_cursor = send(
        &mut t.server,
        request(
            next_id,
            "resources/list",
            obj(vec![("cursor", "garbage".into())]),
            caps.clone(),
        ),
    );
    assert_rpc_error(&find_response(&bad_cursor, next_id), -32602);

    // resources/templates/list exposes 9 URI templates.
    let templates_messages = send(
        &mut t.server,
        request(
            next_id + 1,
            "resources/templates/list",
            JsonValue::empty_object(),
            caps.clone(),
        ),
    );
    let response = find_response(&templates_messages, next_id + 1);
    let templates = response_result(&response);
    assert_eq!(s(templates, "resultType"), "complete");
    assert_eq!(s(templates, "cacheScope"), "private");
    assert_eq!(n(templates, "ttlMs"), 300_000);
    let template_items = templates
        .get("resourceTemplates")
        .and_then(JsonValue::as_array)
        .expect("resourceTemplates");
    assert_eq!(template_items.len(), 9);
    let template_uris: BTreeSet<String> = template_items
        .iter()
        .map(|item| s(item, "uriTemplate").to_string())
        .collect();
    assert!(template_uris.contains("pixora://documents/{document_id}"));
    assert!(template_uris.contains("pixora://documents/{document_id}/layers"));
    assert!(template_uris.contains("pixora://documents/{document_id}/timeline"));
    assert!(template_uris.contains("pixora://documents/{document_id}/palette"));
    assert!(template_uris.contains("pixora://documents/{document_id}/metadata"));
    assert!(template_uris
        .contains("pixora://documents/{document_id}/preview{?frame_index,scale,max_width,max_height}"));
    assert!(template_uris.contains("pixora://documents/{document_id}/history"));
    assert!(template_uris.contains("pixora://documents/{document_id}/context{?detail,token_budget,sections}"));
    assert!(template_uris.contains("pixora://artifacts/{artifact_id}"));
    for template in template_items {
        assert!(!s(template, "name").is_empty());
        assert!(!s(template, "title").is_empty());
        assert!(!s(template, "description").is_empty());
        assert!(!s(template, "mimeType").is_empty());
    }

    let mut rid = next_id + 10;

    // Workspace documents resource.
    let workspace = read_resource_ok(&mut t.server, rid, "pixora://workspace/documents", &caps);
    rid += 1;
    let workspace_json = json_text(&workspace);
    assert_eq!(s(&workspace_json, "resource"), "workspace_documents");
    assert_eq!(s(&workspace_json, "resolved_uri"), "pixora://workspace/documents");
    assert_eq!(s(&workspace_json, "active_document_id"), doc);
    assert!(!(b(&workspace_json, "truncated")));
    assert_eq!(s(&workspace_json, "documents.0.document_id"), doc);
    assert_eq!(s(&workspace_json, "documents.0.title"), "Resource Doc");
    assert_eq!(n(&workspace_json, "documents.0.revision"), revision);

    // Alias summary resolves to the explicit document URI with metadata.
    let alias_summary = read_resource_ok(&mut t.server, rid, "pixora://document/current", &caps);
    rid += 1;
    let expected_doc_uri = format!("pixora://documents/{doc}");
    assert_eq!(s(&alias_summary, "contents.0.uri"), expected_doc_uri);
    assert_eq!(s(&alias_summary, "contents.0._meta.document_id"), doc);
    assert_eq!(n(&alias_summary, "contents.0._meta.revision"), revision);
    assert_eq!(
        s(&alias_summary, "contents.0._meta.resolved_from"),
        "pixora://document/current"
    );
    let alias_json = json_text(&alias_summary);
    assert_eq!(s(&alias_json, "resource"), "summary");
    assert_eq!(s(&alias_json, "resolved_uri"), expected_doc_uri);
    assert_eq!(s(&alias_json, "document_id"), doc);
    assert_eq!(n(&alias_json, "revision"), revision);

    let explicit_summary = read_resource_ok(&mut t.server, rid, &expected_doc_uri, &caps);
    rid += 1;
    assert_eq!(s(&explicit_summary, "contents.0.uri"), expected_doc_uri);
    assert!(resolve(&explicit_summary, "contents.0._meta")
        .get("resolved_from")
        .is_none());
    assert_eq!(s(&json_text(&explicit_summary), "document_id"), doc);

    // Layers resource.
    let layers_res = read_resource_ok(&mut t.server, rid, &format!("{expected_doc_uri}/layers"), &caps);
    rid += 1;
    assert_eq!(
        s(&layers_res, "contents.0.uri"),
        format!("{expected_doc_uri}/layers")
    );
    let layers_json = json_text(&layers_res);
    assert_eq!(s(&layers_json, "resource"), "layers");
    assert_eq!(n(&layers_json, "total"), 1);
    assert_eq!(s(&layers_json, "layers.0.id"), layer);
    assert!(!(b(&layers_json, "truncated")));

    // Timeline resource.
    let timeline_res = read_resource_ok(&mut t.server, rid, &format!("{expected_doc_uri}/timeline"), &caps);
    rid += 1;
    let timeline_json = json_text(&timeline_res);
    assert_eq!(s(&timeline_json, "resource"), "timeline");
    assert_eq!(n(&timeline_json, "frame_count"), 1);
    assert_eq!(n(&timeline_json, "frames.0.index"), 0);
    assert_eq!(n(&timeline_json, "frames.0.duration_ms"), 100);
    assert!(!(b(&timeline_json, "truncated")));
    assert!(timeline_json.get("tags").and_then(JsonValue::as_array).is_some());

    // Palette resource (active palette at the first frame).
    let palette_res = read_resource_ok(&mut t.server, rid, &format!("{expected_doc_uri}/palette"), &caps);
    rid += 1;
    let palette_json = json_text(&palette_res);
    assert_eq!(s(&palette_json, "resource"), "palette");
    assert!(s(&palette_json, "palette.palette_id").starts_with("pal_"));
    assert_eq!(n(&palette_json, "palette.entry_count"), 4);
    assert_eq!(n(&palette_json, "palette.transparent_index"), 0);
    assert_eq!(
        resolve(&palette_json, "palette.entries")
            .as_array()
            .map(|e| e.len()),
        Some(4)
    );
    assert!(b(&palette_json, "palettes.0.active"));
    assert_eq!(s(&palette_json, "palettes.0.name"), "Test palette");

    // Metadata resource converts timestamps to ISO-8601.
    let metadata_res = read_resource_ok(&mut t.server, rid, &format!("{expected_doc_uri}/metadata"), &caps);
    rid += 1;
    let metadata_json = json_text(&metadata_res);
    assert_eq!(s(&metadata_json, "resource"), "metadata");
    assert_eq!(s(&metadata_json, "title"), "Resource Doc");
    assert!(s(&metadata_json, "created_at").ends_with('Z'));
    assert!(s(&metadata_json, "created_at").contains('T'));
    assert!(s(&metadata_json, "modified_at").ends_with('Z'));
    assert!(resolve(&metadata_json, "settings").as_object().is_some());

    // History resource.
    let history_res = read_resource_ok(&mut t.server, rid, &format!("{expected_doc_uri}/history"), &caps);
    rid += 1;
    let history_json = json_text(&history_res);
    assert_eq!(s(&history_json, "resource"), "history");
    assert!(history_json.get("state").and_then(JsonValue::as_object).is_some());
    assert!(s(&history_json, "entries.0.id").starts_with("undo_"));
    assert!(b(&history_json, "entries.0.current"));
    assert!(n(&history_json, "state.undo_depth") >= 1);

    // Preview resource (alias, PNG blob, defaults to frame 0 at scale 1).
    let preview_alias = read_resource_ok(&mut t.server, rid, "pixora://document/current/preview", &caps);
    rid += 1;
    let default_preview_uri = format!("{expected_doc_uri}/preview");
    assert_eq!(s(&preview_alias, "contents.0.uri"), default_preview_uri);
    assert_eq!(s(&preview_alias, "contents.0.mimeType"), "image/png");
    assert!(resolve(&preview_alias, "contents.0").get("text").is_none());
    assert_eq!(s(&preview_alias, "contents.0._meta.document_id"), doc);
    assert_eq!(n(&preview_alias, "contents.0._meta.revision"), revision);
    assert_eq!(n(&preview_alias, "contents.0._meta.frame_index"), 0);
    assert_eq!(s(&preview_alias, "contents.0._meta.background"), "transparent");
    assert!(f(&preview_alias, "contents.0._meta.effective_scale") > 0.0);
    let default_blob = s(&preview_alias, "contents.0.blob").to_string();
    let default_png = base64_decode(&default_blob).expect("preview resource blob");
    assert_eq!(
        &default_png[..8],
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
    );
    assert_eq!(n(&preview_alias, "contents.0._meta.width"), 8);
    assert_eq!(n(&preview_alias, "contents.0._meta.height"), 8);
    assert_eq!(n(&preview_env, "data.width"), 16);
    assert_eq!(n(&preview_env, "data.height"), 16);

    // Preview query parameters select frame/scale and change the rendered PNG.
    let query_uri = format!("{expected_doc_uri}/preview?scale=2&max_width=64&max_height=64&frame_index=0");
    let scaled = read_resource_ok(&mut t.server, rid, &query_uri, &caps);
    rid += 1;
    assert_eq!(s(&scaled, "contents.0.uri"), query_uri);
    assert_eq!(n(&scaled, "contents.0._meta.frame_index"), 0);
    assert!(f(&scaled, "contents.0._meta.effective_scale") >= 2.0);
    assert_eq!(n(&scaled, "contents.0._meta.width"), 16);
    assert_eq!(n(&scaled, "contents.0._meta.height"), 16);
    assert!(n(&scaled, "contents.0._meta.width") > n(&preview_alias, "contents.0._meta.width"));
    let scaled_blob = s(&scaled, "contents.0.blob").to_string();
    assert_ne!(scaled_blob, default_blob);
    // The alias with the same query resolves to the explicit URI and renders identically.
    let alias_query = "pixora://document/current/preview?scale=2&max_width=64&max_height=64&frame_index=0";
    let scaled_alias = read_resource_ok(&mut t.server, rid, alias_query, &caps);
    rid += 1;
    assert_eq!(s(&scaled_alias, "contents.0.uri"), query_uri);
    assert_eq!(s(&scaled_alias, "contents.0.blob"), scaled_blob);

    // Stored artifact resource returns the identical PNG plus artifact metadata.
    let artifact_res = read_resource_ok(&mut t.server, rid, &artifact_uri, &caps);
    rid += 1;
    assert_eq!(s(&artifact_res, "contents.0.uri"), artifact_uri);
    assert_eq!(s(&artifact_res, "contents.0.mimeType"), "image/png");
    assert_eq!(s(&artifact_res, "contents.0.blob"), preview_png_b64);
    assert_eq!(n(&artifact_res, "ttlMs"), 300_000);
    assert_eq!(s(&artifact_res, "contents.0._meta.artifact_id"), artifact_id);
    assert_eq!(s(&artifact_res, "contents.0._meta.media_type"), "image/png");
    assert_eq!(n(&artifact_res, "contents.0._meta.bytes"), png_bytes.len() as i64);

    // Error mapping: missing entities are indistinguishable RESOURCE_NOT_FOUND.
    for uri in [
        "pixora://documents/doc_missing".to_string(),
        "pixora://artifacts/art_missing".to_string(),
    ] {
        let err = read_resource_err(&mut t.server, rid, &uri, &caps);
        rid += 1;
        assert_eq!(s(&err, "data.code"), "RESOURCE_NOT_FOUND");
        assert_eq!(s(&err, "data.uri"), uri);
    }
    // Malformed URIs and query strings are INVALID_URI.
    for uri in [
        "https://example.com/document".to_string(),
        format!("{expected_doc_uri}/bogus"),
        format!("{expected_doc_uri}/preview?scale=abc"),
        format!("{expected_doc_uri}/preview?background=checker"),
        format!("{expected_doc_uri}/preview?scale=1&scale=2"),
        format!("{expected_doc_uri}/preview?scale=-1"),
        format!("{expected_doc_uri}/layers?x=1"),
        "pixora://document/other/preview".to_string(),
        "pixora://workspace/documents?x=1".to_string(),
    ] {
        let err = read_resource_err(&mut t.server, rid, &uri, &caps);
        rid += 1;
        assert_eq!(
            s(&err, "data.code"),
            "INVALID_URI",
            "uri {uri}: {}",
            err.to_json_string()
        );
    }
    // Out-of-range frame index maps to FRAME_NOT_FOUND.
    let frame_err = read_resource_err(
        &mut t.server,
        rid,
        &format!("{expected_doc_uri}/preview?frame_index=99"),
        &caps,
    );
    rid += 1;
    assert_eq!(s(&frame_err, "data.code"), "FRAME_NOT_FOUND");
    // Missing uri parameter is a protocol error.
    let missing_uri = send(
        &mut t.server,
        request(rid, "resources/read", JsonValue::empty_object(), caps.clone()),
    );
    assert_rpc_error(&find_response(&missing_uri, rid), -32602);

    // A server without documents: aliases report no_active_document, list has only workspace.
    let mut fresh = viewer_server();
    let err = read_resource_err(&mut fresh.server, 1, "pixora://document/current", &caps);
    assert_eq!(s(&err, "data.code"), "RESOURCE_NOT_FOUND");
    assert_eq!(s(&err, "data.reason"), "no_active_document");
    assert_eq!(s(&err, "data.uri"), "pixora://document/current");
    let err = read_resource_err(&mut fresh.server, 2, "pixora://document/current/preview", &caps);
    assert_eq!(s(&err, "data.code"), "RESOURCE_NOT_FOUND");
    assert_eq!(s(&err, "data.reason"), "no_active_document");
    let (fresh_entries, _) = list_all_resources(&mut fresh.server, 3, &caps);
    assert_eq!(fresh_entries.len(), 1);
    assert_eq!(s(&fresh_entries[0], "uri"), "pixora://workspace/documents");
}

fn rpc_with_meta(id: i64, method: &str, params: JsonValue, client_caps: JsonValue) -> JsonValue {
    request(id, method, params, client_caps)
}

fn subscription_id(message: &JsonValue) -> i64 {
    resolve(message, "params._meta")
        .get("io.modelcontextprotocol/subscriptionId")
        .and_then(JsonValue::as_i64)
        .expect("subscriptionId in _meta")
}

#[test]
fn subscriptions_listen_acknowledged_filters_updates_and_cancellation() {
    let mut t = artist_server();
    let caps_value = caps(false, false);
    let created = create_document(
        &mut t.server,
        1,
        obj(vec![("width", 8.into()), ("height", 8.into())]),
    );
    let doc = s(&created, "data.document_id").to_string();
    let layer = s(&created, "data.layer_id").to_string();
    let doc_preview = format!("pixora://documents/{doc}/preview");
    let alias_preview = "pixora://document/current/preview".to_string();
    let workspace_uri = "pixora://workspace/documents".to_string();
    let artifact_fake = "pixora://artifacts/art_fake".to_string();

    // Initial listen: unsupported notification types are omitted from the ack.
    let listen_params = obj(vec![(
        "notifications",
        obj(vec![
            ("resourcesListChanged", true.into()),
            (
                "resourceSubscriptions",
                JsonValue::array([
                    doc_preview.clone().into(),
                    alias_preview.clone().into(),
                    workspace_uri.clone().into(),
                    artifact_fake.clone().into(),
                ]),
            ),
            ("toolsListChanged", true.into()),
            ("promptsListChanged", true.into()),
            ("taskIds", JsonValue::array(["task_fake".into()])),
        ]),
    )]);
    let messages = send(
        &mut t.server,
        rpc_with_meta(500, "subscriptions/listen", listen_params, caps_value.clone()),
    );
    assert_eq!(messages.len(), 1, "ack must be the first message");
    let ack = &messages[0];
    assert_eq!(s(ack, "method"), "notifications/subscriptions/acknowledged");
    assert!(ack.get("id").is_none());
    assert_eq!(subscription_id(ack), 500);
    assert!(b(ack, "params.notifications.resourcesListChanged"));
    assert_eq!(
        resolve(ack, "params.notifications.resourceSubscriptions")
            .as_array()
            .map(|items| items.len()),
        Some(4)
    );
    let accepted = resolve(ack, "params.notifications")
        .as_object()
        .expect("ack notifications object");
    assert!(!accepted.contains_key("toolsListChanged"));
    assert!(!accepted.contains_key("promptsListChanged"));
    assert!(!accepted.contains_key("taskIds"));
    assert_eq!(
        s(ack, "params.notifications.resourceSubscriptions.0"),
        doc_preview
    );
    assert_eq!(
        s(ack, "params.notifications.resourceSubscriptions.1"),
        alias_preview
    );

    // Draw mutation: only subscribed document URIs are reported as updated.
    let draw_messages = send(
        &mut t.server,
        tools_call_request(
            600,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", layer.clone().into()),
                ("x", 1.into()),
                ("y", 1.into()),
                ("color", color("#FFFFFFFF")),
            ]),
            caps_value.clone(),
            Vec::new(),
        ),
    );
    assert!(!(b(response_result(&find_response(&draw_messages, 600)), "isError")));
    let events = notifications_of(&draw_messages);
    assert_eq!(events.len(), 3, "events: {events:?}");
    let mut updated: BTreeSet<String> = BTreeSet::new();
    for (method, uri, subscription) in &events {
        assert_eq!(method, "notifications/resources/updated");
        assert_eq!(subscription, "500");
        updated.insert(uri.clone());
    }
    let expected_updated: BTreeSet<String> =
        [doc_preview.clone(), alias_preview.clone(), workspace_uri.clone()]
            .into_iter()
            .collect();
    assert_eq!(updated, expected_updated);
    assert!(events
        .iter()
        .all(|(method, _, _)| method != "notifications/resources/list_changed"));

    // A preview call creates an artifact: list_changed + updated workspace docs.
    let preview_messages = send(
        &mut t.server,
        tools_call_request(
            601,
            "get_document_preview",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("target", "frame".into()),
                ("frame_index", 0.into()),
                ("scale", 2.into()),
                ("background", "checker".into()),
            ]),
            caps_value.clone(),
            Vec::new(),
        ),
    );
    let preview_response = find_response(&preview_messages, 601);
    assert!(!(b(response_result(&preview_response), "isError")));
    let preview_env = structured(&preview_response).clone();
    let artifact_uri = s(&preview_env, "data.resource_uri").to_string();
    let preview_notifications = notifications_of(&preview_messages);
    let list_changed: Vec<_> = preview_notifications
        .iter()
        .filter(|(method, _, _)| method == "notifications/resources/list_changed")
        .collect();
    assert_eq!(list_changed.len(), 1);
    assert_eq!(list_changed[0].2, "500");
    let preview_updated: Vec<_> = preview_notifications
        .iter()
        .filter(|(method, _, _)| method == "notifications/resources/updated")
        .collect();
    assert_eq!(preview_updated.len(), 1);
    assert_eq!(preview_updated[0].1, workspace_uri);
    assert_eq!(preview_updated[0].2, "500");

    // A second subscription can be opened within the policy limit; it only asks
    // for list_changed and selected resource URIs.
    let sub2_params = obj(vec![(
        "notifications",
        obj(vec![
            ("resourcesListChanged", true.into()),
            (
                "resourceSubscriptions",
                JsonValue::array([doc_preview.clone().into(), artifact_uri.clone().into()]),
            ),
        ]),
    )]);
    let sub2 = send(
        &mut t.server,
        rpc_with_meta(501, "subscriptions/listen", sub2_params, caps_value.clone()),
    );
    assert_eq!(sub2.len(), 1);
    assert_eq!(
        sub2[0].get("method").and_then(JsonValue::as_str),
        Some("notifications/subscriptions/acknowledged")
    );
    assert_eq!(subscription_id(&sub2[0]), 501);

    // Third subscription exceeds the per-client limit (max_subscriptions = 2).
    let limit_params = obj(vec![(
        "notifications",
        obj(vec![("resourcesListChanged", true.into())]),
    )]);
    let third = send(
        &mut t.server,
        rpc_with_meta(
            502,
            "subscriptions/listen",
            limit_params.clone(),
            caps_value.clone(),
        ),
    );
    let err = assert_rpc_error(&find_response(&third, 502), -32000);
    assert_eq!(s(&err, "data.code"), "LIMIT_EXCEEDED");
    assert_eq!(n(&err, "data.limit"), 2);

    // Invalid listen filters are rejected without consuming subscription slots.
    let missing_filter = send(
        &mut t.server,
        rpc_with_meta(
            503,
            "subscriptions/listen",
            JsonValue::empty_object(),
            caps_value.clone(),
        ),
    );
    assert_rpc_error(&find_response(&missing_filter, 503), -32602);
    let bad_flag = send(
        &mut t.server,
        rpc_with_meta(
            504,
            "subscriptions/listen",
            obj(vec![(
                "notifications",
                obj(vec![("resourcesListChanged", "yes".into())]),
            )]),
            caps_value.clone(),
        ),
    );
    assert_rpc_error(&find_response(&bad_flag, 504), -32602);
    let too_many_uris = send(
        &mut t.server,
        rpc_with_meta(
            505,
            "subscriptions/listen",
            obj(vec![(
                "notifications",
                obj(vec![(
                    "resourceSubscriptions",
                    JsonValue::array(
                        (0..9)
                            .map(|_| JsonValue::String(doc_preview.clone()))
                            .collect::<Vec<_>>(),
                    ),
                )]),
            )]),
            caps_value.clone(),
        ),
    );
    let err = assert_rpc_error(&find_response(&too_many_uris, 505), -32602);
    assert_eq!(s(&err, "data.code"), "LIMIT_EXCEEDED");
    assert_eq!(n(&err, "data.limit"), 8);
    let bad_uri = send(
        &mut t.server,
        rpc_with_meta(
            506,
            "subscriptions/listen",
            obj(vec![(
                "notifications",
                obj(vec![(
                    "resourceSubscriptions",
                    JsonValue::array(["https://example.com/x".into()]),
                )]),
            )]),
            caps_value.clone(),
        ),
    );
    assert_rpc_error(&find_response(&bad_uri, 506), -32602);
    let bad_item = send(
        &mut t.server,
        rpc_with_meta(
            507,
            "subscriptions/listen",
            obj(vec![(
                "notifications",
                obj(vec![(
                    "resourceSubscriptions",
                    JsonValue::array([JsonValue::Int(3)]),
                )]),
            )]),
            caps_value.clone(),
        ),
    );
    assert_rpc_error(&find_response(&bad_item, 507), -32602);

    // With two active subscriptions, a draw notifies each according to its own filter.
    let draw2 = send(
        &mut t.server,
        tools_call_request(
            602,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", layer.clone().into()),
                ("x", 2.into()),
                ("y", 2.into()),
                ("color", color("#00FF00FF")),
            ]),
            caps_value.clone(),
            Vec::new(),
        ),
    );
    assert!(!(b(response_result(&find_response(&draw2, 602)), "isError")));
    let draw2_events = notifications_of(&draw2);
    let mut per_subscription: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (method, uri, subscription) in draw2_events {
        per_subscription
            .entry(subscription)
            .or_default()
            .push((method, uri));
    }
    let sub1_events = per_subscription.get("500").cloned().unwrap_or_default();
    assert_eq!(sub1_events.len(), 3);
    assert!(sub1_events
        .iter()
        .all(|(method, _)| method == "notifications/resources/updated"));
    let sub2_events = per_subscription.get("501").cloned().unwrap_or_default();
    assert_eq!(
        sub2_events,
        vec![("notifications/resources/updated".to_string(), doc_preview.clone())]
    );

    // Another preview: sub1 gets list_changed + workspace update; sub2 gets only
    // the requested list_changed (no update for the new artifact or doc preview).
    let preview2 = send(
        &mut t.server,
        tools_call_request(
            603,
            "get_document_preview",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("target", "frame".into()),
                ("frame_index", 0.into()),
                ("scale", 1.into()),
                ("background", "checker".into()),
            ]),
            caps_value.clone(),
            Vec::new(),
        ),
    );
    assert!(!(b(response_result(&find_response(&preview2, 603)), "isError")));
    let preview2_events = notifications_of(&preview2);
    let mut counts: BTreeMap<(String, String, String), usize> = BTreeMap::new();
    for (method, key, subscription) in preview2_events {
        *counts.entry((subscription, method, key)).or_insert(0) += 1;
    }
    assert_eq!(
        counts
            .get(&(
                "500".into(),
                "notifications/resources/list_changed".into(),
                String::new()
            ))
            .copied(),
        Some(1)
    );
    assert_eq!(
        counts
            .get(&(
                "500".into(),
                "notifications/resources/updated".into(),
                workspace_uri.clone()
            ))
            .copied(),
        Some(1)
    );
    assert_eq!(
        counts
            .get(&(
                "501".into(),
                "notifications/resources/list_changed".into(),
                String::new()
            ))
            .copied(),
        Some(1)
    );
    assert_eq!(counts.len(), 3, "unexpected notifications: {counts:?}");

    // Cancelling the listen request closes the first subscription.
    let cancel_unknown = send(
        &mut t.server,
        notification(
            "notifications/cancelled",
            obj(vec![
                ("requestId", "no-such-request".into()),
                ("reason", "noop".into()),
            ]),
        ),
    );
    assert!(cancel_unknown.is_empty());
    let cancelled = send(
        &mut t.server,
        notification(
            "notifications/cancelled",
            obj(vec![("requestId", 500.into()), ("reason", "done".into())]),
        ),
    );
    assert!(cancelled.is_empty());

    // After cancellation only subscription 501 remains active.
    let draw3 = send(
        &mut t.server,
        tools_call_request(
            604,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", layer.clone().into()),
                ("x", 3.into()),
                ("y", 3.into()),
                ("color", color("#0000FFFF")),
            ]),
            caps_value.clone(),
            Vec::new(),
        ),
    );
    let draw3_events = notifications_of(&draw3);
    assert_eq!(
        draw3_events,
        vec![(
            "notifications/resources/updated".to_string(),
            doc_preview.clone(),
            "501".to_string()
        )]
    );

    // Cancel the second subscription and verify no notifications are emitted.
    assert!(send(
        &mut t.server,
        notification("notifications/cancelled", obj(vec![("requestId", 501.into())]),),
    )
    .is_empty());
    let draw4 = send(
        &mut t.server,
        tools_call_request(
            605,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", layer.clone().into()),
                ("x", 4.into()),
                ("y", 4.into()),
                ("color", color("#FFFF00FF")),
            ]),
            caps_value.clone(),
            Vec::new(),
        ),
    );
    assert_eq!(notifications_of(&draw4).len(), 0);
    assert_eq!(draw4.len(), 1);
    assert!(!(b(response_result(&find_response(&draw4, 605)), "isError")));

    // Capacity is free again after cancellation.
    let relisten = send(
        &mut t.server,
        rpc_with_meta(606, "subscriptions/listen", limit_params, caps_value.clone()),
    );
    assert_eq!(relisten.len(), 1);
    assert_eq!(
        s(&relisten[0], "method"),
        "notifications/subscriptions/acknowledged"
    );
    assert_eq!(subscription_id(&relisten[0]), 606);
    assert!(b(&relisten[0], "params.notifications.resourcesListChanged"));
    assert!(send(
        &mut t.server,
        notification("notifications/cancelled", obj(vec![("requestId", 606.into())]),),
    )
    .is_empty());
}

#[test]
fn prompts_list_and_get_render_templates_and_validate_arguments() {
    let mut t = artist_server();
    let caps_value = caps(false, false);

    let list_messages = send(
        &mut t.server,
        rpc_with_meta(1, "prompts/list", JsonValue::empty_object(), caps_value.clone()),
    );
    let list_response = find_response(&list_messages, 1);
    let list = response_result(&list_response);
    assert_eq!(s(list, "resultType"), "complete");
    assert_eq!(s(list, "cacheScope"), "public");
    assert_eq!(n(list, "ttlMs"), 600_000);
    let prompts = list
        .get("prompts")
        .and_then(JsonValue::as_array)
        .expect("prompts array");
    assert_eq!(prompts.len(), 8);
    let names: Vec<&str> = prompts.iter().map(|prompt| s(prompt, "name")).collect();
    assert_eq!(
        names,
        vec![
            "create_pixel_art_character",
            "create_game_asset",
            "animate_character",
            "inspect_sprite",
            "optimize_sprite_palette",
            "prepare_game_spritesheet",
            "plan_and_apply_edit",
            "review_visual_changes",
        ]
    );
    for prompt in prompts {
        assert!(!s(prompt, "title").is_empty());
        assert!(!s(prompt, "description").is_empty());
        let args = prompt
            .get("arguments")
            .and_then(JsonValue::as_array)
            .expect("prompt arguments");
        assert!(!args.is_empty());
        for arg in args {
            assert!(!s(arg, "name").is_empty());
            assert!(!s(arg, "description").is_empty());
            assert!(arg.get("required").and_then(JsonValue::as_bool).is_some());
        }
    }

    let get_prompt = |server: &mut McpServer, id: i64, name: &str, arguments: JsonValue| -> JsonValue {
        let messages = send(
            server,
            rpc_with_meta(
                id,
                "prompts/get",
                obj(vec![("name", name.into()), ("arguments", arguments)]),
                caps_value.clone(),
            ),
        );
        let response = find_response(&messages, id);
        response_result(&response).clone()
    };
    let prompt_text = |result: &JsonValue| -> String {
        assert_eq!(s(result, "resultType"), "complete");
        assert!(!s(result, "description").is_empty());
        assert_eq!(s(result, "messages.0.role"), "user");
        assert_eq!(s(result, "messages.0.content.type"), "text");
        s(result, "messages.0.content.text").to_string()
    };

    // Defaults are applied when optional arguments are omitted.
    let character = get_prompt(
        &mut t.server,
        2,
        "create_pixel_art_character",
        obj(vec![("character_description", "a brave knight".into())]),
    );
    let text = prompt_text(&character);
    assert!(text.contains("a brave knight"));
    assert!(text.contains("Canvas: 32x32 px"));
    assert!(text.contains("Color mode: indexed"));
    assert!(text.contains("Palette size: 8 colors"));
    assert!(text.contains("Style: 16-bit pixel art"));
    assert!(text.contains("create_document"));
    assert!(text.contains("begin_transaction"));
    assert!(text.contains("get_document_preview"));
    assert!(text.contains("commit_transaction"));
    assert!(text.contains("apply_operations"));
    assert!(text.contains("never write or run Python/Pillow"));
    assert!(!text.contains("{desc}"));

    let custom = get_prompt(
        &mut t.server,
        3,
        "create_pixel_art_character",
        obj(vec![
            ("character_description", "forest archer".into()),
            ("canvas_width", 64.into()),
            ("canvas_height", 48.into()),
            ("color_mode", "rgba".into()),
            ("palette_colors", 16.into()),
            ("style", "NES".into()),
        ]),
    );
    let text = prompt_text(&custom);
    assert!(text.contains("forest archer"));
    assert!(text.contains("Canvas: 64x48 px"));
    assert!(text.contains("Color mode: rgba"));
    assert!(text.contains("Palette size: 16 colors"));
    assert!(text.contains("Style: NES"));

    let asset = get_prompt(
        &mut t.server,
        4,
        "create_game_asset",
        obj(vec![
            ("asset_description", "healing potion".into()),
            ("asset_type", "icon".into()),
            ("background", "#102030".into()),
        ]),
    );
    let text = prompt_text(&asset);
    assert!(text.contains("healing potion"));
    assert!(text.contains("Type: icon"));
    assert!(text.contains("Canvas: 32x32 px"));
    assert!(text.contains("Background: #102030"));

    let animation = get_prompt(
        &mut t.server,
        5,
        "animate_character",
        obj(vec![
            ("animation_description", "slime bounce".into()),
            ("frames", 6.into()),
            ("frame_duration_ms", 200.into()),
            ("loop", false.into()),
            ("direction", "ping_pong".into()),
            ("export", "gif".into()),
        ]),
    );
    let text = prompt_text(&animation);
    assert!(text.contains("slime bounce"));
    assert!(text.contains("document_id=(new document)"));
    assert!(text.contains("frames=6"));
    assert!(text.contains("frame_duration_ms=200ms"));
    assert!(text.contains("loop=false"));
    assert!(text.contains("direction=ping_pong"));
    assert!(text.contains("export=gif"));
    assert!(text.contains("apply_operations"));
    assert!(text.contains("never write or run Python/Pillow"));

    let inspect = get_prompt(
        &mut t.server,
        6,
        "inspect_sprite",
        obj(vec![
            ("document_id", "doc_abc".into()),
            ("focus", "animation".into()),
        ]),
    );
    let text = prompt_text(&inspect);
    assert!(text.contains("document_id=doc_abc"));
    assert!(text.contains("focus=animation"));
    assert!(text.contains("get_document_preview"));

    let optimize = get_prompt(
        &mut t.server,
        7,
        "optimize_sprite_palette",
        obj(vec![
            ("max_colors", 8.into()),
            ("style", "retro".into()),
            ("preserve_transparency", false.into()),
        ]),
    );
    let text = prompt_text(&optimize);
    assert!(text.contains("document_id=active"));
    assert!(text.contains("max_colors=8"));
    assert!(text.contains("style=retro"));
    assert!(text.contains("preserve_transparency=false"));

    let sheet = get_prompt(
        &mut t.server,
        8,
        "prepare_game_spritesheet",
        obj(vec![
            ("layout", "rows".into()),
            ("scale", 3.into()),
            ("padding", 2.into()),
            ("data_format", "array".into()),
            ("duration_ms", 80.into()),
            ("tag_id", "tag_abc".into()),
        ]),
    );
    let text = prompt_text(&sheet);
    assert!(text.contains("tag_id=tag_abc"));
    assert!(text.contains("layout=rows"));
    assert!(text.contains("scale=3"));
    assert!(text.contains("padding=2"));
    assert!(text.contains("data_format=array"));
    assert!(text.contains("duration_ms=80"));
    assert!(text.contains("get_document_preview"));

    let prompt_error = |server: &mut McpServer, id: i64, params: JsonValue| -> JsonValue {
        let messages = send(
            server,
            rpc_with_meta(id, "prompts/get", params, caps_value.clone()),
        );
        let response = find_response(&messages, id);
        assert_rpc_error(&response, -32602)
    };
    // Unknown prompt and missing name.
    let unknown = prompt_error(&mut t.server, 10, obj(vec![("name", "no_such_prompt".into())]));
    assert_eq!(s(&unknown, "data.field"), "name");
    let missing_name = prompt_error(&mut t.server, 11, JsonValue::empty_object());
    assert_eq!(s(&missing_name, "data.field"), "name");
    // Missing required argument.
    let missing_arg = prompt_error(
        &mut t.server,
        12,
        obj(vec![
            ("name", "create_pixel_art_character".into()),
            ("arguments", obj(vec![("color_mode", "rgba".into())])),
        ]),
    );
    assert_eq!(s(&missing_arg, "data.prompt"), "create_pixel_art_character");
    assert_eq!(s(&missing_arg, "data.field"), "character_description");
    // Invalid enum, out-of-range integer, wrong type, non-object arguments.
    let bad_enum = prompt_error(
        &mut t.server,
        13,
        obj(vec![
            ("name", "create_pixel_art_character".into()),
            (
                "arguments",
                obj(vec![
                    ("character_description", "hero".into()),
                    ("color_mode", "cmyk".into()),
                ]),
            ),
        ]),
    );
    assert_eq!(s(&bad_enum, "data.field"), "color_mode");
    let bad_range = prompt_error(
        &mut t.server,
        14,
        obj(vec![
            ("name", "create_pixel_art_character".into()),
            (
                "arguments",
                obj(vec![
                    ("character_description", "hero".into()),
                    ("canvas_width", 4.into()),
                ]),
            ),
        ]),
    );
    assert_eq!(s(&bad_range, "data.field"), "canvas_width");
    let bad_type = prompt_error(
        &mut t.server,
        15,
        obj(vec![
            ("name", "animate_character".into()),
            (
                "arguments",
                obj(vec![
                    ("animation_description", "walk".into()),
                    ("loop", "yes".into()),
                ]),
            ),
        ]),
    );
    assert_eq!(s(&bad_type, "data.field"), "loop");
    let bad_arguments = prompt_error(
        &mut t.server,
        16,
        obj(vec![
            ("name", "inspect_sprite".into()),
            ("arguments", "not-an-object".into()),
        ]),
    );
    assert_eq!(s(&bad_arguments, "data.field"), "arguments");
}
