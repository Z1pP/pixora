//! In-process event bus, subscriptions and event batches.
//!
//! Events are retained in a bounded log; subscribers poll events after their
//! cursor. A subscriber whose cursor fell behind the retained window receives
//! `resync_required: true` and must re-read workspace/document state.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use pixora_core::util::{
    CoreError, CoreResult, DocumentId, ErrorCode, JsonValue, SubscriptionId, TaskId, TransactionId,
};

use crate::params::{field_error, opt_array, parse_document_id};

/// Event category used for subscription filtering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventCategory {
    /// Document content/lifecycle events.
    Document,
    /// Transaction/lease events.
    Transaction,
    /// Task progress/completion events.
    Task,
    /// Workspace-level events.
    Workspace,
}

/// One emitted event stored in the event log.
#[derive(Clone, Debug)]
pub struct EventRecord {
    /// Monotonic global sequence number (starts at 1).
    pub seq: u64,
    /// Event type (`DocumentCommitted`, `TransactionStarted`, ...).
    pub event_type: String,
    /// Category for filtering.
    pub category: EventCategory,
    /// Emission timestamp (ms).
    pub timestamp_ms: u64,
    /// Related document id.
    pub document_id: Option<DocumentId>,
    /// Document revision after/before the event.
    pub revision: Option<u64>,
    /// Related transaction id.
    pub transaction_id: Option<TransactionId>,
    /// Related task id.
    pub task_id: Option<TaskId>,
    /// Event-specific payload.
    pub data: JsonValue,
}

impl EventRecord {
    /// Serializes the event to JSON.
    pub fn to_json(&self) -> JsonValue {
        let mut obj = JsonValue::object([
            ("seq", self.seq.into()),
            ("type", self.event_type.clone().into()),
            ("timestamp_ms", self.timestamp_ms.into()),
            ("data", self.data.clone()),
        ]);
        if let Some(document_id) = &self.document_id {
            obj.insert("document_id", document_id.as_str().to_string());
        }
        if let Some(revision) = self.revision {
            obj.insert("revision", revision);
        }
        if let Some(transaction_id) = &self.transaction_id {
            obj.insert("transaction_id", transaction_id.as_str().to_string());
        }
        if let Some(task_id) = &self.task_id {
            obj.insert("task_id", task_id.as_str().to_string());
        }
        obj
    }
}

/// Subscription filter (all fields optional).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SubscriptionFilter {
    /// Restrict to specific documents.
    pub document_ids: Option<BTreeSet<String>>,
    /// Restrict to specific event types.
    pub event_types: Option<BTreeSet<String>>,
    /// Include ephemeral preview events (none emitted in P3).
    pub include_previews: bool,
    /// Include task events.
    pub include_tasks: bool,
    /// Include workspace events.
    pub include_workspace: bool,
}

impl SubscriptionFilter {
    /// Default filter: all documents, all event types, tasks & workspace included.
    pub fn all() -> Self {
        Self {
            document_ids: None,
            event_types: None,
            include_previews: false,
            include_tasks: true,
            include_workspace: true,
        }
    }

    /// Parses a `filter` JSON object.
    pub fn from_json(value: &JsonValue) -> CoreResult<Self> {
        let mut filter = Self::all();
        if value.is_null() {
            return Ok(Self {
                include_tasks: false,
                include_workspace: false,
                ..filter
            });
        }
        if value.as_object().is_none() {
            return Err(field_error("filter", "filter must be an object"));
        }
        if let Some(docs) = opt_array(value, "document_ids")? {
            let mut set = BTreeSet::new();
            for item in docs {
                let raw = item.as_str().ok_or_else(|| {
                    field_error("filter.document_ids", "document_ids items must be strings")
                })?;
                parse_document_id(raw)?;
                set.insert(raw.to_string());
            }
            filter.document_ids = Some(set);
        }
        if let Some(types) = opt_array(value, "event_types")? {
            let mut set = BTreeSet::new();
            for item in types {
                let raw = item
                    .as_str()
                    .ok_or_else(|| field_error("filter.event_types", "event_types items must be strings"))?;
                set.insert(raw.to_string());
            }
            filter.event_types = Some(set);
        }
        filter.include_previews = opt_bool_field(value, "include_previews")?.unwrap_or(false);
        filter.include_tasks = opt_bool_field(value, "include_tasks")?.unwrap_or(true);
        filter.include_workspace = opt_bool_field(value, "include_workspace")?.unwrap_or(true);
        Ok(filter)
    }

    fn matches(&self, event: &EventRecord) -> bool {
        if let Some(types) = &self.event_types {
            if !types.contains(&event.event_type) {
                return false;
            }
        }
        match event.category {
            EventCategory::Task if !self.include_tasks => return false,
            EventCategory::Workspace if !self.include_workspace => return false,
            _ => {}
        }
        if let Some(docs) = &self.document_ids {
            match &event.document_id {
                Some(doc_id) if docs.contains(doc_id.as_str()) => {}
                _ => return false,
            }
        }
        true
    }
}

fn opt_bool_field(value: &JsonValue, key: &str) -> CoreResult<Option<bool>> {
    crate::params::opt_bool_key(value, key)
}

/// Result of polling a subscription.
#[derive(Clone, Debug)]
pub struct EventBatch {
    /// Subscription id.
    pub subscription_id: SubscriptionId,
    /// Sequence number of the last event delivered/considered.
    pub seq: u64,
    /// Delivered event payloads.
    pub events: Vec<JsonValue>,
    /// `true` when the subscriber missed events and must resync.
    pub resync_required: bool,
}

impl EventBatch {
    /// Serializes the batch to JSON.
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object([
            (
                "subscription_id",
                self.subscription_id.as_str().to_string().into(),
            ),
            ("seq", self.seq.into()),
            ("events", JsonValue::Array(self.events.clone())),
            ("resync_required", self.resync_required.into()),
        ])
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Subscription {
    pub(crate) principal_id: String,
    pub(crate) filter: SubscriptionFilter,
    pub(crate) cursor: u64,
}

/// Bounded in-process event log and subscription registry.
#[derive(Clone, Debug)]
pub struct EventBus {
    next_seq: u64,
    log: VecDeque<EventRecord>,
    capacity: usize,
    pub(crate) subscriptions: BTreeMap<SubscriptionId, Subscription>,
}

impl EventBus {
    /// Creates a bus retaining at most `capacity` most recent events.
    pub fn new(capacity: usize) -> Self {
        Self {
            next_seq: 1,
            log: VecDeque::new(),
            capacity: capacity.max(1),
            subscriptions: BTreeMap::new(),
        }
    }

    /// Last emitted sequence number (`0` when empty).
    pub fn last_seq(&self) -> u64 {
        self.next_seq - 1
    }

    /// Emits an event and returns it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn emit(
        &mut self,
        event_type: &str,
        category: EventCategory,
        timestamp_ms: u64,
        document_id: Option<DocumentId>,
        revision: Option<u64>,
        transaction_id: Option<TransactionId>,
        task_id: Option<TaskId>,
        data: JsonValue,
    ) -> EventRecord {
        let record = EventRecord {
            seq: self.next_seq,
            event_type: event_type.to_string(),
            category,
            timestamp_ms,
            document_id,
            revision,
            transaction_id,
            task_id,
            data,
        };
        self.next_seq += 1;
        if self.log.len() >= self.capacity {
            self.log.pop_front();
        }
        self.log.push_back(record.clone());
        record
    }

    pub(crate) fn first_retained_seq(&self) -> u64 {
        self.log.front().map(|e| e.seq).unwrap_or(self.next_seq)
    }

    /// Creates a subscription. Without a cursor only future events are delivered.
    pub(crate) fn subscribe(
        &mut self,
        id: SubscriptionId,
        principal_id: String,
        filter: SubscriptionFilter,
        cursor: Option<u64>,
    ) -> CoreResult<SubscriptionId> {
        let start = match cursor {
            Some(cursor) => {
                if cursor > self.last_seq() {
                    return Err(field_error(
                        "cursor",
                        format!(
                            "Cursor {cursor} is ahead of the event log (last seq {})",
                            self.last_seq()
                        ),
                    ));
                }
                cursor
            }
            None => self.last_seq(),
        };
        self.subscriptions.insert(
            id.clone(),
            Subscription {
                principal_id,
                filter,
                cursor: start,
            },
        );
        Ok(id)
    }

    /// Removes a subscription owned by `principal_id`.
    pub(crate) fn unsubscribe(&mut self, principal_id: &str, id: &SubscriptionId) -> CoreResult<bool> {
        let Some(sub) = self.subscriptions.get(id) else {
            return Err(
                CoreError::new(ErrorCode::NotFound, format!("Subscription {id} not found")).with_details(
                    JsonValue::object([("entity", "subscription".into()), ("id", id.as_str().into())]),
                ),
            );
        };
        if sub.principal_id != principal_id {
            return Err(CoreError::new(
                ErrorCode::PermissionDenied,
                "Subscription belongs to another principal",
            ));
        }
        self.subscriptions.remove(id);
        Ok(true)
    }

    /// Polls events after the subscription cursor.
    pub(crate) fn poll(
        &mut self,
        principal_id: &str,
        id: &SubscriptionId,
        limit: usize,
    ) -> CoreResult<EventBatch> {
        let Some(sub) = self.subscriptions.get(id) else {
            return Err(
                CoreError::new(ErrorCode::NotFound, format!("Subscription {id} not found")).with_details(
                    JsonValue::object([("entity", "subscription".into()), ("id", id.as_str().into())]),
                ),
            );
        };
        if sub.principal_id != principal_id {
            return Err(CoreError::new(
                ErrorCode::PermissionDenied,
                "Subscription belongs to another principal",
            ));
        }
        let cursor = sub.cursor;
        let first = self.first_retained_seq();
        let last = self.last_seq();
        if cursor < last && cursor + 1 < first {
            if let Some(sub) = self.subscriptions.get_mut(id) {
                sub.cursor = last;
            }
            return Ok(EventBatch {
                subscription_id: id.clone(),
                seq: last,
                events: Vec::new(),
                resync_required: true,
            });
        }
        let filter = sub.filter.clone();
        let mut events = Vec::new();
        let mut new_cursor = cursor;
        let mut delivered = 0usize;
        for event in self.log.iter() {
            if event.seq <= cursor {
                continue;
            }
            if delivered >= limit {
                break;
            }
            new_cursor = event.seq;
            if filter.matches(event) {
                events.push(event.to_json());
                delivered += 1;
            }
        }
        if let Some(sub) = self.subscriptions.get_mut(id) {
            sub.cursor = new_cursor;
        }
        Ok(EventBatch {
            subscription_id: id.clone(),
            seq: new_cursor,
            events,
            resync_required: false,
        })
    }
}
