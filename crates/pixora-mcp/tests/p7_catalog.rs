//! P7 catalog docs-as-code tests: the runtime catalog must match
//! `14_MCP_TOOLS_SPECIFICATION.md` (names, order, annotations, input schema
//! properties/required), exposure by profile, and pagination.

mod common;

use std::collections::BTreeSet;

use common::*;
use pixora_app::JsonValue;
use pixora_mcp::{catalog, catalog_len, Profile};

const TOOLS_SPEC: &str = include_str!("../../../Documentation/Architecture/14_MCP_TOOLS_SPECIFICATION.md");

struct SpecSection {
    name: String,
    body: String,
}

fn spec_sections() -> Vec<SpecSection> {
    let mut sections = Vec::new();
    let mut current: Option<(String, String)> = None;
    for line in TOOLS_SPEC.lines() {
        if line.starts_with("## ") {
            if let Some((name, body)) = current.take() {
                sections.push(SpecSection { name, body });
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("### ") {
            if let Some((name, body)) = current.take() {
                sections.push(SpecSection { name, body });
            }
            let rest = rest.trim();
            let name = rest
                .split_once(". ")
                .filter(|(head, _)| !head.is_empty() && head.chars().all(|c| c.is_ascii_digit() || c == '.'))
                .and_then(|(_, tail)| tail.strip_prefix('`')?.strip_suffix('`'))
                .filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
                .map(str::to_string);
            current = name.map(|name| (name, String::new()));
            continue;
        }
        if let Some((_, body)) = current.as_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    if let Some((name, body)) = current.take() {
        sections.push(SpecSection { name, body });
    }
    sections
}

fn annotation_flag(body: &str, key: &str) -> Option<bool> {
    let line = body.lines().find(|line| line.contains("**Аннотации:**"))?;
    let needle_true = format!("`{key}:true`");
    let needle_false = format!("`{key}:false`");
    if line.contains(&needle_true) {
        Some(true)
    } else if line.contains(&needle_false) {
        Some(false)
    } else {
        None
    }
}

fn input_schema_from_spec(body: &str) -> JsonValue {
    let marker = body
        .find("**Input schema:**")
        .unwrap_or_else(|| panic!("spec section lacks Input schema marker"));
    let after = &body[marker..];
    let fence_start = after
        .find("```json")
        .unwrap_or_else(|| panic!("spec section lacks ```json input schema block"));
    let after_fence = &after[fence_start + "```json".len()..];
    let fence_end = after_fence
        .find("```")
        .unwrap_or_else(|| panic!("unterminated ```json input schema block"));
    JsonValue::parse(after_fence[..fence_end].trim())
        .unwrap_or_else(|_| panic!("invalid input schema JSON in spec section"))
}

fn keys(value: &JsonValue, field: &str) -> BTreeSet<String> {
    value
        .get(field)
        .and_then(JsonValue::as_object)
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default()
}

fn required_fields(schema: &JsonValue) -> Vec<String> {
    schema
        .get("required")
        .and_then(JsonValue::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(JsonValue::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn list_all_names(test: &mut McpTest, caps_value: JsonValue) -> Vec<String> {
    let mut names = Vec::new();
    let mut cursor: Option<String> = None;
    let mut id = 1i64;
    loop {
        let mut params = JsonValue::empty_object();
        if let Some(token) = &cursor {
            params.insert("cursor".to_string(), JsonValue::String(token.clone()));
        }
        let msgs = send(
            &mut test.server,
            request(id, "tools/list", params, caps_value.clone()),
        );
        let response = find_response(&msgs, id);
        let result = response_result(&response);
        for tool in result.get("tools").and_then(JsonValue::as_array).unwrap() {
            names.push(s(tool, "name").to_string());
        }
        cursor = result
            .get("nextCursor")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        if cursor.is_none() {
            break;
        }
        id += 1;
    }
    names
}

#[test]
fn catalog_matches_tool_specification_docs_as_code() {
    let sections = spec_sections();
    assert_eq!(sections.len(), 68, "specification must define 68 tools");
    let tools = catalog();
    assert_eq!(tools.len(), 68);
    assert_eq!(catalog_len(), 68);
    let spec_names: Vec<&str> = sections.iter().map(|section| section.name.as_str()).collect();
    let catalog_names: Vec<&str> = tools.iter().map(|tool| tool.name).collect();
    assert_eq!(catalog_names, spec_names, "catalog order must match spec 14");

    let conditional_tools = [
        "open_document",
        "close_document",
        "save_document",
        "export_png",
        "export_gif",
        "export_spritesheet",
        "export_json_metadata",
        "export_ase",
    ];
    let mut names = BTreeSet::new();
    let mut mismatches: Vec<String> = Vec::new();
    for (tool, section) in tools.iter().zip(sections.iter()) {
        assert!(names.insert(tool.name), "duplicate tool {}", tool.name);
        assert_eq!(tool.name, section.name);
        assert!(!tool.title.is_empty());
        assert!(!tool.description.is_empty());
        let read_only = annotation_flag(&section.body, "readOnlyHint").unwrap_or(false);
        let destructive = annotation_flag(&section.body, "destructiveHint").unwrap_or(false);
        if tool.read_only != read_only {
            mismatches.push(format!(
                "{} readOnlyHint mismatch: actual={} spec={}",
                tool.name, tool.read_only, read_only
            ));
        }
        if tool.destructive != destructive {
            mismatches.push(format!(
                "{} destructiveHint mismatch: actual={} spec={}",
                tool.name, tool.destructive, destructive
            ));
        }
        if let Some(idempotent) = annotation_flag(&section.body, "idempotentHint") {
            if tool.idempotent != idempotent {
                mismatches.push(format!(
                    "{} idempotentHint mismatch: actual={} spec={}",
                    tool.name, tool.idempotent, idempotent
                ));
            }
        }

        let doc_schema = input_schema_from_spec(&section.body);
        assert!(!keys(&doc_schema, "properties").is_empty());
        let doc_props = keys(&doc_schema, "properties");
        let actual_props = keys(&tool.input_schema, "properties");
        let mut extra: BTreeSet<String> = actual_props.difference(&doc_props).cloned().collect();
        if conditional_tools.contains(&tool.name) {
            // Adapter-level explicit confirmation field (policy allows attaching
            // `confirm` to conditionally destructive tools).
            assert!(
                extra.remove("confirm"),
                "{} should only add confirm to spec properties",
                tool.name
            );
        }
        if !extra.is_empty() {
            mismatches.push(format!("{} has extra properties: {extra:?}", tool.name));
        }
        for prop in doc_props.iter() {
            if !actual_props.contains(prop) {
                mismatches.push(format!("{} is missing spec property {prop}", tool.name));
            }
        }
        let actual_required = required_fields(&tool.input_schema);
        let spec_required = required_fields(&doc_schema);
        if actual_required != spec_required {
            mismatches.push(format!(
                "{} required mismatch: actual={actual_required:?} spec={spec_required:?}",
                tool.name
            ));
        }
        assert_eq!(
            tool.input_schema.get("type").and_then(JsonValue::as_str),
            Some("object")
        );
        assert_eq!(
            tool.input_schema
                .get("additionalProperties")
                .and_then(JsonValue::as_bool),
            Some(false)
        );
        assert!(tool.input_schema.get("$defs").is_some());
        assert_eq!(
            tool.output_schema.get("type").and_then(JsonValue::as_str),
            Some("object")
        );
    }
    assert!(
        mismatches.is_empty(),
        "catalog/spec mismatches:\n{}",
        mismatches.join("\n")
    );
}

const RESOURCES_SPEC: &str = include_str!("../../../Documentation/Architecture/15_MCP_RESOURCES_PROMPTS.md");

#[test]
fn resources_templates_and_prompts_match_spec_15() {
    let mut expected_templates: Vec<String> = Vec::new();
    let mut in_templates = false;
    for line in RESOURCES_SPEC.lines() {
        if line.contains("**Шаблоны") {
            in_templates = true;
            continue;
        }
        if in_templates && line.starts_with("### ") {
            break;
        }
        if in_templates && line.starts_with("| `pixora://") {
            if let Some(uri) = line.split('`').nth(1) {
                expected_templates.push(uri.to_string());
            }
        }
    }
    assert_eq!(expected_templates.len(), 9, "spec 15 defines 9 templates");

    let expected_prompts: Vec<String> = RESOURCES_SPEC
        .lines()
        .filter(|line| line.starts_with("### 6."))
        .filter_map(|line| line.split('`').nth(1))
        .filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
        .map(str::to_string)
        .collect();
    assert_eq!(expected_prompts.len(), 8, "spec 15 defines 8 prompts");

    let mut t = artist_server();
    let caps_value = caps(true, true);
    let msgs = send(
        &mut t.server,
        request(
            1,
            "resources/templates/list",
            JsonValue::empty_object(),
            caps_value.clone(),
        ),
    );
    let result = response_result(&find_response(&msgs, 1)).clone();
    let actual_templates: Vec<String> = result
        .get("resourceTemplates")
        .and_then(JsonValue::as_array)
        .expect("resourceTemplates")
        .iter()
        .map(|template| s(template, "uriTemplate").to_string())
        .collect();
    assert_eq!(actual_templates, expected_templates);

    let mut actual_prompts = Vec::new();
    let mut cursor: Option<String> = None;
    let mut id = 10i64;
    loop {
        let mut params = JsonValue::empty_object();
        if let Some(token) = &cursor {
            params.insert("cursor".to_string(), JsonValue::String(token.clone()));
        }
        let msgs = send(
            &mut t.server,
            request(id, "prompts/list", params, caps_value.clone()),
        );
        let result = response_result(&find_response(&msgs, id)).clone();
        for prompt in result
            .get("prompts")
            .and_then(JsonValue::as_array)
            .expect("prompts")
        {
            actual_prompts.push(s(prompt, "name").to_string());
        }
        cursor = result
            .get("nextCursor")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        if cursor.is_none() {
            break;
        }
        id += 1;
    }
    assert_eq!(actual_prompts, expected_prompts);
}

#[test]
fn catalog_exposure_matches_profiles_and_scopes() {
    let caps_value = caps(true, true);
    let viewer_expected = vec![
        "get_document_info",
        "get_document_structure",
        "get_layers",
        "get_pixel",
        "sample_color",
        "get_timeline",
        "get_animation_info",
        "get_palette",
        "get_canvas_info",
        "get_layer_info",
        "get_frame_info",
        "get_document_preview",
        "get_document_context",
        "get_document_changes",
        "get_image_diff",
        "inspect_region",
        "plan_operations",
        "get_history",
        "get_task_status",
    ];
    let exporter_expected = vec![
        "get_document_info",
        "get_document_structure",
        "get_layers",
        "get_pixel",
        "sample_color",
        "get_timeline",
        "get_animation_info",
        "get_palette",
        "export_png",
        "export_gif",
        "export_spritesheet",
        "export_json_metadata",
        "export_ase",
        "get_canvas_info",
        "get_layer_info",
        "get_frame_info",
        "get_document_preview",
        "get_document_context",
        "get_document_changes",
        "get_image_diff",
        "inspect_region",
        "plan_operations",
        "get_history",
        "get_task_status",
    ];
    let mut artist = artist_server();
    let artist_names = list_all_names(&mut artist, caps_value.clone());
    assert_eq!(artist_names.len(), 68);
    assert_eq!(viewer_expected.len(), 19);
    assert_eq!(exporter_expected.len(), 24);

    let mut viewer = build_server(pixora_app::Policy::for_tests(), Profile::Viewer, false, |_| {});
    let viewer_names = list_all_names(&mut viewer, caps_value.clone());
    assert_eq!(viewer_names, viewer_expected);

    let mut read_only = build_server(pixora_app::Policy::for_tests(), Profile::Artist, true, |_| {});
    assert_eq!(
        list_all_names(&mut read_only, caps_value.clone()),
        viewer_expected
    );

    let mut exporter = build_server(pixora_app::Policy::for_tests(), Profile::Exporter, false, |_| {});
    assert_eq!(
        list_all_names(&mut exporter, caps_value.clone()),
        exporter_expected
    );

    // Viewer cannot call export tools; exporter cannot mutate documents.
    let mut viewer = build_server(pixora_app::Policy::for_tests(), Profile::Viewer, false, |_| {});
    let denied = tool_error(
        &mut viewer.server,
        10,
        "export_png",
        obj(vec![("document_id", "doc_missing".into())]),
    );
    assert_eq!(error_code(&denied), "PERMISSION_DENIED");
    let mut exporter = build_server(pixora_app::Policy::for_tests(), Profile::Exporter, false, |_| {});
    let denied_draw = tool_error(
        &mut exporter.server,
        11,
        "draw_pixel",
        obj(vec![
            ("document_id", "doc_missing".into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FF0000FF")),
        ]),
    );
    assert_eq!(error_code(&denied_draw), "READ_ONLY_PRINCIPAL");
    let denied_create = tool_error(
        &mut exporter.server,
        12,
        "create_document",
        obj(vec![("width", 8.into()), ("height", 8.into())]),
    );
    assert_eq!(error_code(&denied_create), "READ_ONLY_PRINCIPAL");
}

#[test]
fn tools_list_pagination_supports_50_and_100_page_sizes() {
    // Explicit 50-tool page size: 50 + 13 deterministic tools.
    let mut t = build_server(
        pixora_app::Policy::for_tests(),
        Profile::Artist,
        false,
        |config| {
            config.policy.mcp.default_tools_page_size = 50;
            config.policy.mcp.max_tools_page_size = 100;
        },
    );
    let caps_value = caps(true, true);
    let first = send(
        &mut t.server,
        request(1, "tools/list", JsonValue::empty_object(), caps_value.clone()),
    );
    let first_result = response_result(&find_response(&first, 1)).clone();
    assert_eq!(s(&first_result, "resultType"), "complete");
    assert_eq!(n(&first_result, "ttlMs"), 300_000);
    assert_eq!(s(&first_result, "cacheScope"), "private");
    let first_tools = first_result.get("tools").and_then(JsonValue::as_array).unwrap();
    assert_eq!(first_tools.len(), 50);
    assert_eq!(s(&first_tools[0], "name"), "create_document");
    let cursor = s(&first_result, "nextCursor").to_string();
    let second = send(
        &mut t.server,
        request(
            2,
            "tools/list",
            obj(vec![("cursor", cursor.clone().into())]),
            caps_value.clone(),
        ),
    );
    let second_result = response_result(&find_response(&second, 2)).clone();
    let second_tools = second_result.get("tools").and_then(JsonValue::as_array).unwrap();
    assert_eq!(second_tools.len(), 18);
    assert!(second_result.get("nextCursor").is_none());
    assert_eq!(s(&second_tools[13], "name"), "cancel_task");
    assert_eq!(s(&second_tools[14], "name"), "draw_pixels");
    assert_eq!(s(&second_tools[15], "name"), "import_image");
    assert_eq!(s(&second_tools[16], "name"), "outline_region");
    assert_eq!(s(&second_tools[17], "name"), "transform_region");
    // The cursor encodes catalog version; altering it fails cleanly.
    let bad = send(
        &mut t.server,
        request(
            3,
            "tools/list",
            obj(vec![("cursor", format!("{cursor}x").into())]),
            caps_value.clone(),
        ),
    );
    assert_rpc_error(&find_response(&bad, 3), -32602);

    // Policy max page size 100: all 63 tools in one page.
    let mut wide = build_server(
        pixora_app::Policy::for_tests(),
        Profile::Artist,
        false,
        |config| {
            config.policy.mcp.default_tools_page_size = 100;
            config.policy.mcp.max_tools_page_size = 100;
        },
    );
    let msgs = send(
        &mut wide.server,
        request(4, "tools/list", JsonValue::empty_object(), caps_value),
    );
    let result = response_result(&find_response(&msgs, 4)).clone();
    let tools = result.get("tools").and_then(JsonValue::as_array).unwrap();
    assert_eq!(tools.len(), 68);
    assert!(result.get("nextCursor").is_none());
}
