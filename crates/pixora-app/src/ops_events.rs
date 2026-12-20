//! Event subscriptions: `subscribe`, `unsubscribe`, `poll_events`.

use pixora_core::util::{CoreError, CoreResult, ErrorCode, JsonValue};

use crate::app::PixoraApp;
use crate::events::SubscriptionFilter;
use crate::params::{field_error, opt_i64, opt_object, parse_subscription_ref};
use crate::types::{scope, CallOptions};

fn subscribe(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let filter = match opt_object(params, "filter")? {
        Some(value) => SubscriptionFilter::from_json(value)?,
        None => SubscriptionFilter::all(),
    };
    let cursor = match opt_i64(params, "cursor")? {
        Some(value) if value >= 0 => Some(value as u64),
        Some(_) => {
            return Err(field_error("cursor", "cursor must be a non-negative integer"));
        }
        None => None,
    };
    let id = app.ids.next_subscription_id();
    let last_seq = app.events.last_seq();
    app.events
        .subscribe(id.clone(), options.principal.id.clone(), filter, cursor)?;
    Ok(JsonValue::object([
        ("subscription_id", id.as_str().to_string().into()),
        ("seq", last_seq.into()),
    ]))
}

fn unsubscribe(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let id = parse_subscription_ref(params)?;
    app.events.unsubscribe(&options.principal.id, &id)?;
    Ok(JsonValue::object([
        ("subscription_id", id.as_str().to_string().into()),
        ("unsubscribed", true.into()),
    ]))
}

fn poll_events(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let id = parse_subscription_ref(params)?;
    let limit = opt_i64(params, "limit")?.unwrap_or(i64::from(app.policy.limits.default_page_size));
    let max = i64::from(app.policy.limits.max_page_size);
    if limit < 1 || limit > max {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            format!("limit must be in 1..={max}"),
        ));
    }
    let batch = app.events.poll(&options.principal.id, &id, limit as usize)?;
    Ok(batch.to_json())
}

pub(crate) fn dispatch(
    app: &mut PixoraApp,
    op: &str,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    match op {
        "subscribe" => subscribe(app, params, options),
        "unsubscribe" => unsubscribe(app, params, options),
        "poll_events" => poll_events(app, params, options),
        other => Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            format!("Unknown event operation: {other}"),
        )),
    }
}
