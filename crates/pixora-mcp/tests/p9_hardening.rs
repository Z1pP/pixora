//! P9 adapter hardening: tools/list response cache (B16), deterministic pages
//! and cursor validation alongside the existing security suites.

mod common;

use common::*;
use pixora_app::{JsonValue, Policy};
use pixora_mcp::Profile;

#[test]
fn tools_list_cache_serves_identical_pages_and_rejects_stale_cursors() {
    let mut t = build_server(Policy::for_tests(), Profile::Artist, false, |config| {
        config.policy.mcp.default_tools_page_size = 50;
        config.policy.mcp.max_tools_page_size = 100;
    });
    let caps_value = caps(true, true);
    let first = send(
        &mut t.server,
        request(1, "tools/list", JsonValue::empty_object(), caps_value.clone()),
    );
    let first_result = response_result(&find_response(&first, 1)).clone();
    assert_eq!(s(&first_result, "resultType"), "complete");
    assert_eq!(s(&first_result, "cacheScope"), "private");
    assert_eq!(n(&first_result, "ttlMs"), 300_000);
    let cursor = s(&first_result, "nextCursor").to_string();
    assert_eq!(
        first_result
            .get("tools")
            .and_then(JsonValue::as_array)
            .map(|tools| tools.len()),
        Some(50)
    );

    // Identical requests are served from the per-server cache.
    for id in 2..6 {
        let again = send(
            &mut t.server,
            request(id, "tools/list", JsonValue::empty_object(), caps_value.clone()),
        );
        let again_result = response_result(&find_response(&again, id)).clone();
        assert_eq!(again_result, first_result, "cached tools/list page {id} differs");
    }

    // Cursor pages are cached too and stay byte-identical.
    let page2_params = obj(vec![("cursor", cursor.clone().into())]);
    let page2 = send(
        &mut t.server,
        request(10, "tools/list", page2_params.clone(), caps_value.clone()),
    );
    let page2_result = response_result(&find_response(&page2, 10)).clone();
    assert_eq!(
        page2_result
            .get("tools")
            .and_then(JsonValue::as_array)
            .map(|tools| tools.len()),
        Some(17)
    );
    for id in 11..14 {
        let again = send(
            &mut t.server,
            request(id, "tools/list", page2_params.clone(), caps_value.clone()),
        );
        assert_eq!(
            response_result(&find_response(&again, id)),
            &page2_result,
            "cached cursor page {id} differs"
        );
    }

    // Corrupted/stale cursors are rejected without poisoning the cache.
    for (index, bad_cursor) in ["not-a-cursor", "tools:wrong:0", "tools:abc:xyz"]
        .iter()
        .enumerate()
    {
        let id = 20 + index as i64;
        let bad = send(
            &mut t.server,
            request(
                id,
                "tools/list",
                obj(vec![("cursor", (*bad_cursor).into())]),
                caps_value.clone(),
            ),
        );
        assert_rpc_error(&find_response(&bad, id), -32602);
    }
    let healthy = send(
        &mut t.server,
        request(30, "tools/list", page2_params, caps_value.clone()),
    );
    assert_eq!(response_result(&find_response(&healthy, 30)), &page2_result);
}
