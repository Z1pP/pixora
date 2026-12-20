//! P4 Tasks extension tests (`io.modelcontextprotocol/tasks`): background
//! `apply_operations`, `tasks/get`, `tasks/cancel`, `tasks/update`, the
//! `get_task_status`/`cancel_task` tool facades and per-request progress
//! notifications.

mod common;

use common::*;
use pixora_app::JsonValue;

fn doc_args(created: &JsonValue) -> String {
    s(created, "data.document_id").to_string()
}

fn two_pixel_plan(doc: &str) -> JsonValue {
    obj(vec![
        ("document_id", doc.into()),
        (
            "operations",
            JsonValue::array([
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 1.into()),
                            ("y", 1.into()),
                            ("color", color("#FF0000FF")),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 2.into()),
                            ("y", 2.into()),
                            ("color", color("#0000FFFF")),
                        ]),
                    ),
                ]),
            ]),
        ),
    ])
}

fn with_background(mut args: JsonValue, background: bool) -> JsonValue {
    if let Some(map) = args.as_object_mut() {
        map.insert("background".to_string(), JsonValue::Bool(background));
    }
    args
}

fn with_progress_token(mut request: JsonValue, token: JsonValue) -> JsonValue {
    if let Some(obj) = request.as_object_mut() {
        if let Some(params) = obj.get_mut("params").and_then(JsonValue::as_object_mut) {
            if let Some(meta) = params.get_mut("_meta").and_then(JsonValue::as_object_mut) {
                meta.insert("progressToken".to_string(), token);
            }
        }
    }
    request
}

fn tool_request_with_progress(
    id: i64,
    name: &str,
    arguments: JsonValue,
    client_caps: JsonValue,
    token: JsonValue,
) -> JsonValue {
    with_progress_token(
        tools_call_request(id, name, arguments, client_caps, Vec::new()),
        token,
    )
}

fn rpc_method_request(id: i64, method: &str, mut params: JsonValue, client_caps: JsonValue) -> JsonValue {
    if let Some(map) = params.as_object_mut() {
        map.insert("_meta".to_string(), meta(client_caps));
    }
    obj(vec![
        ("jsonrpc", "2.0".into()),
        ("id", id.into()),
        ("method", method.into()),
        ("params", params),
    ])
}

#[test]
fn tasks_extension_background_plan_poll_result_and_tool_facade() {
    let mut t = artist_server();
    let created = create_document(
        &mut t.server,
        1,
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
        ]),
    );
    let doc = doc_args(&created);
    let plan = with_background(two_pixel_plan(&doc), true);
    let tasks_caps = caps(false, true);

    // With the Tasks extension the call returns a CreateTaskResult, not a CallToolResult.
    let response = tool_call_one(
        &mut t.server,
        2,
        "apply_operations",
        plan.clone(),
        tasks_caps.clone(),
    );
    let result = response_result(&response).clone();
    assert_eq!(s(&result, "resultType"), "task");
    let task_id = s(&result, "taskId").to_string();
    assert!(task_id.starts_with("task_"));
    assert_eq!(s(&result, "status"), "completed");
    assert!(!s(&result, "statusMessage").is_empty());
    assert!(s(&result, "createdAt").ends_with('Z'));
    assert!(s(&result, "lastUpdatedAt").ends_with('Z'));
    assert!(s(&result, "createdAt").contains('T'));
    assert!(n(&result, "ttlMs") > 0);
    assert!(n(&result, "pollIntervalMs") > 0);
    assert!(result.get("content").is_none());
    assert!(result.get("structuredContent").is_none());
    assert!(result.get("isError").is_none());

    // The plan actually ran against the document (one revision, one Undo entry).
    let info = tool_success(
        &mut t.server,
        3,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(n(&info, "data.revision"), 2);

    // tasks/get polls the task and returns the nested CallToolResult when completed.
    let poll = send(
        &mut t.server,
        rpc_method_request(
            4,
            "tasks/get",
            obj(vec![("taskId", task_id.clone().into())]),
            tasks_caps.clone(),
        ),
    );
    let response = find_response(&poll, 4);
    let task = response_result(&response).clone();
    assert_eq!(s(&task, "taskId"), task_id);
    assert_eq!(s(&task, "status"), "completed");
    assert!(s(&task, "createdAt").ends_with('Z'));
    assert!(s(&task, "lastUpdatedAt").ends_with('Z'));
    assert!(n(&task, "ttlMs") > 0);
    assert!(n(&task, "pollIntervalMs") > 0);
    let nested = task.get("result").expect("completed task carries result");
    assert_eq!(s(nested, "resultType"), "complete");
    assert!(!(b(nested, "isError")));
    let content = nested.get("content").and_then(JsonValue::as_array).unwrap();
    assert_eq!(content.len(), 1);
    assert_eq!(s(&content[0], "type"), "text");
    let structured = nested.get("structuredContent").expect("nested structuredContent");
    assert_eq!(s(&content[0], "text"), structured.to_json_string());
    assert!(b(structured, "ok"));
    assert_eq!(s(structured, "meta.tool"), "apply_operations");
    assert_eq!(s(structured, "data.document_id"), doc);
    assert_eq!(n(structured, "data.completed"), 2);
    assert_eq!(n(structured, "data.failed_count"), 0);
    assert!(b(structured, "data.atomic"));
    assert!(s(structured, "data.undo_entry_id").starts_with("undo_"));
    assert_eq!(n(structured, "data.results.0.index"), 0);
    assert_eq!(n(structured, "data.results.1.index"), 1);

    // tasks/get on an unknown task is a protocol invalid-params error.
    let unknown = send(
        &mut t.server,
        rpc_method_request(
            5,
            "tasks/get",
            obj(vec![("taskId", "task_missing".into())]),
            tasks_caps.clone(),
        ),
    );
    let err = assert_rpc_error(&find_response(&unknown, 5), -32602);
    assert_eq!(s(&err, "data.code"), "TASK_NOT_FOUND");
    let missing = send(
        &mut t.server,
        rpc_method_request(6, "tasks/get", JsonValue::empty_object(), tasks_caps.clone()),
    );
    assert_rpc_error(&find_response(&missing, 6), -32602);

    // tasks/cancel acknowledges (even when the task is already terminal and not cancellable).
    let cancel = send(
        &mut t.server,
        rpc_method_request(
            7,
            "tasks/cancel",
            obj(vec![("taskId", task_id.clone().into())]),
            tasks_caps.clone(),
        ),
    );
    let cancel_result = response_result(&find_response(&cancel, 7)).clone();
    assert_eq!(s(&cancel_result, "resultType"), "complete");
    let cancel_unknown = send(
        &mut t.server,
        rpc_method_request(
            8,
            "tasks/cancel",
            obj(vec![("taskId", "task_missing".into())]),
            tasks_caps.clone(),
        ),
    );
    let err = assert_rpc_error(&find_response(&cancel_unknown, 8), -32602);
    assert_eq!(s(&err, "data.code"), "TASK_NOT_FOUND");

    // tasks/update acknowledges and validates its input.
    let update = send(
        &mut t.server,
        rpc_method_request(
            9,
            "tasks/update",
            obj(vec![
                ("taskId", task_id.clone().into()),
                ("inputResponses", JsonValue::empty_object()),
            ]),
            tasks_caps.clone(),
        ),
    );
    let update_result = response_result(&find_response(&update, 9)).clone();
    assert_eq!(s(&update_result, "resultType"), "complete");
    let bad_update = send(
        &mut t.server,
        rpc_method_request(
            10,
            "tasks/update",
            obj(vec![
                ("taskId", task_id.clone().into()),
                ("inputResponses", "nope".into()),
            ]),
            tasks_caps.clone(),
        ),
    );
    assert_rpc_error(&find_response(&bad_update, 10), -32602);
    let missing_update = send(
        &mut t.server,
        rpc_method_request(11, "tasks/update", JsonValue::empty_object(), tasks_caps.clone()),
    );
    assert_rpc_error(&find_response(&missing_update, 11), -32602);

    // Tool facade get_task_status exposes the same task record, with result.
    let status = tool_success(
        &mut t.server,
        12,
        "get_task_status",
        obj(vec![("task_id", task_id.clone().into())]),
    );
    assert_eq!(s(&status, "data.task_id"), task_id);
    assert_eq!(s(&status, "data.status"), "completed");
    assert_eq!(s(&status, "data.kind"), "apply_operations");
    assert!(!(b(&status, "data.cancellable")));
    assert_eq!(n(&status, "data.result.completed"), 2);
    assert_eq!(
        resolve(&status, "data.history_entry_ids")
            .as_array()
            .map(|items| items.len()),
        Some(1)
    );
    assert!(s(&status, "data.history_entry_ids.0").starts_with("undo_"));

    let status_no_result = tool_success(
        &mut t.server,
        13,
        "get_task_status",
        obj(vec![
            ("task_id", task_id.clone().into()),
            ("include_result", false.into()),
        ]),
    );
    assert!(status_no_result
        .get("data")
        .and_then(|data| data.get("result"))
        .is_none());

    // cancel_task on a terminal task is a tool execution error.
    let cancel_tool = tool_error(
        &mut t.server,
        14,
        "cancel_task",
        obj(vec![("task_id", task_id.clone().into())]),
    );
    assert_eq!(error_code(&cancel_tool), "TASK_NOT_CANCELLABLE");
    assert_eq!(s(&cancel_tool, "error.details.task_id"), task_id);
    assert_eq!(s(&cancel_tool, "error.details.status"), "completed");
    let unknown_tool = tool_error(
        &mut t.server,
        15,
        "get_task_status",
        obj(vec![("task_id", "task_missing".into())]),
    );
    assert_eq!(error_code(&unknown_tool), "TASK_NOT_FOUND");
}

#[test]
fn background_plan_failure_and_missing_tasks_capability() {
    let mut t = artist_server();
    let created = create_document(
        &mut t.server,
        1,
        obj(vec![("width", 8.into()), ("height", 8.into())]),
    );
    let doc = doc_args(&created);
    let tasks_caps = caps(false, true);

    // A failing atomic plan becomes a failed task with the error attached.
    let failing = with_background(
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 1.into()),
                                ("y", 1.into()),
                                ("color", color("#FF0000FF")),
                            ]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "draw_pixel".into()),
                        (
                            "params",
                            obj(vec![
                                ("x", 999.into()),
                                ("y", 1.into()),
                                ("color", color("#FF0000FF")),
                            ]),
                        ),
                    ]),
                ]),
            ),
        ]),
        true,
    );
    let response = tool_call_one(&mut t.server, 2, "apply_operations", failing, tasks_caps.clone());
    let created_task = response_result(&response).clone();
    assert_eq!(s(&created_task, "resultType"), "task");
    assert_eq!(s(&created_task, "status"), "failed");
    let failed_task_id = s(&created_task, "taskId").to_string();

    let poll = send(
        &mut t.server,
        rpc_method_request(
            3,
            "tasks/get",
            obj(vec![("taskId", failed_task_id.clone().into())]),
            tasks_caps.clone(),
        ),
    );
    let response = find_response(&poll, 3);
    let task = response_result(&response).clone();
    assert_eq!(s(&task, "status"), "failed");
    assert!(task.get("result").is_none());
    let error = task.get("error").expect("failed task carries error");
    assert_eq!(n(error, "code"), -32603);
    assert_eq!(s(error, "data.code"), "OUT_OF_BOUNDS");
    assert!(!(b(error, "data.retryable")));
    assert_eq!(n(error, "data.details.operation_index"), 1);
    assert!(b(error, "data.details.rolled_back"));

    // The failed plan did not change the document (revision is still 1).
    let info = tool_success(
        &mut t.server,
        4,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(n(&info, "data.revision"), 1);

    // Without the Tasks capability background=true is forced synchronous.
    let plan = with_background(two_pixel_plan(&doc), true);
    let response = tool_call_one(&mut t.server, 5, "apply_operations", plan, caps(false, false));
    let result = response_result(&response);
    assert!(!(b(result, "isError")));
    let envelope = structured(&response).clone();
    assert!(b(&envelope, "ok"));
    // Standard CallToolResult (not a task) with the full synchronous plan result.
    assert!(result
        .get("resultType")
        .is_none_or(|v| v.as_str() == Some("complete")));
    assert!(b(&envelope, "data.atomic"));
    assert_eq!(n(&envelope, "data.completed"), 2);
    assert_eq!(n(&envelope, "data.failed_count"), 0);
    assert!(envelope
        .get("data")
        .and_then(|data| data.get("task_id"))
        .is_none());
    assert_eq!(s(&envelope, "meta.tool"), "apply_operations");
    let info = tool_success(
        &mut t.server,
        6,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(n(&info, "data.revision"), 2);
}

#[test]
fn progress_notifications_for_sync_and_background_tools_calls() {
    let mut t = artist_server();
    let created = create_document(
        &mut t.server,
        1,
        obj(vec![("width", 8.into()), ("height", 8.into())]),
    );
    let doc = doc_args(&created);
    let no_tasks = caps(false, false);

    // Sync apply_operations success: progress notification precedes the response.
    let messages = send(
        &mut t.server,
        tool_request_with_progress(
            2,
            "apply_operations",
            two_pixel_plan(&doc),
            no_tasks.clone(),
            JsonValue::String("plan-token".into()),
        ),
    );
    assert!(messages.len() >= 2, "expected progress + response");
    let notification = &messages[0];
    assert_eq!(s(notification, "method"), "notifications/progress");
    assert!(notification.get("id").is_none());
    assert_eq!(s(notification, "params.progressToken"), "plan-token");
    assert_eq!(n(notification, "params.progress"), 2);
    assert_eq!(n(notification, "params.total"), 2);
    assert_eq!(s(notification, "params.message"), "completed");
    let response = find_response(&messages, 2);
    assert!(!(b(response_result(&response), "isError")));
    assert_eq!(n(structured(&response), "data.completed"), 2);

    // Sync apply_operations failure: progress 0/total with failed message.
    let failing = obj(vec![
        ("document_id", doc.clone().into()),
        (
            "operations",
            JsonValue::array([
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 3.into()),
                            ("y", 3.into()),
                            ("color", color("#00FF00FF")),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 999.into()),
                            ("y", 3.into()),
                            ("color", color("#00FF00FF")),
                        ]),
                    ),
                ]),
            ]),
        ),
    ]);
    let messages = send(
        &mut t.server,
        tool_request_with_progress(
            3,
            "apply_operations",
            failing,
            no_tasks.clone(),
            JsonValue::Int(77),
        ),
    );
    assert_eq!(s(&messages[0], "method"), "notifications/progress");
    assert_eq!(n(&messages[0], "params.progressToken"), 77);
    assert_eq!(n(&messages[0], "params.progress"), 0);
    assert_eq!(n(&messages[0], "params.total"), 2);
    assert_eq!(s(&messages[0], "params.message"), "failed");
    let response = find_response(&messages, 3);
    assert!(b(response_result(&response), "isError"));

    // Single-operation tool: 1/1 on success, 0/1 on error.
    let messages = send(
        &mut t.server,
        tool_request_with_progress(
            4,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 5.into()),
                ("y", 5.into()),
                ("color", color("#FFFFFFFF")),
            ]),
            no_tasks.clone(),
            JsonValue::String("pixel-ok".into()),
        ),
    );
    assert_eq!(s(&messages[0], "method"), "notifications/progress");
    assert_eq!(n(&messages[0], "params.progress"), 1);
    assert_eq!(n(&messages[0], "params.total"), 1);
    assert_eq!(s(&messages[0], "params.message"), "completed");
    let response = find_response(&messages, 4);
    assert!(!(b(response_result(&response), "isError")));

    let messages = send(
        &mut t.server,
        tool_request_with_progress(
            5,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 999.into()),
                ("y", 5.into()),
                ("color", color("#FFFFFFFF")),
            ]),
            no_tasks.clone(),
            JsonValue::String("pixel-fail".into()),
        ),
    );
    assert_eq!(s(&messages[0], "method"), "notifications/progress");
    assert_eq!(n(&messages[0], "params.progress"), 0);
    assert_eq!(n(&messages[0], "params.total"), 1);
    assert_eq!(s(&messages[0], "params.message"), "failed");
    let response = find_response(&messages, 5);
    assert!(b(response_result(&response), "isError"));

    // Background task accepted: one progress notification, then CreateTaskResult.
    let messages = send(
        &mut t.server,
        tool_request_with_progress(
            6,
            "apply_operations",
            with_background(two_pixel_plan(&doc), true),
            caps(false, true),
            JsonValue::String("task-token".into()),
        ),
    );
    assert_eq!(s(&messages[0], "method"), "notifications/progress");
    assert_eq!(s(&messages[0], "params.progressToken"), "task-token");
    assert_eq!(n(&messages[0], "params.progress"), 1);
    assert_eq!(n(&messages[0], "params.total"), 1);
    assert_eq!(s(&messages[0], "params.message"), "task accepted");
    let response = find_response(&messages, 6);
    assert_eq!(s(response_result(&response), "resultType"), "task");

    // Without a progressToken no notifications are emitted.
    let messages = send(
        &mut t.server,
        tools_call_request(
            7,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 6.into()),
                ("y", 6.into()),
                ("color", color("#FFFFFFFF")),
            ]),
            no_tasks,
            Vec::new(),
        ),
    );
    assert_eq!(messages.len(), 1);
    assert_eq!(
        find_response(&messages, 7)
            .get("result")
            .and_then(|r| r.get("isError"))
            .and_then(JsonValue::as_bool),
        Some(false)
    );
}
