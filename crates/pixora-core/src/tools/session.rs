//! Lightweight interactive tool session state machine and change-set payload.
//!
//! The actual document mutation is performed by the Application layer through
//! [`crate::history::DocumentMutator`]; this module owns the portable session
//! state shared by UI and API tool paths.

use crate::history::{Change, DirtySummary};
use crate::util::{CoreError, CoreResult, ErrorCode, JsonValue, ToJson};

/// Lifecycle state of a tool gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolSessionState {
    /// Created, no pointer input yet.
    Idle,
    /// Gesture in progress (`begin`/pointer events seen).
    Active,
    /// Gesture finished successfully.
    Committed,
    /// Gesture cancelled by the caller.
    Cancelled,
    /// Gesture failed and must be rolled back.
    Failed,
}

impl ToolSessionState {
    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            ToolSessionState::Idle => "idle",
            ToolSessionState::Active => "active",
            ToolSessionState::Committed => "committed",
            ToolSessionState::Cancelled => "cancelled",
            ToolSessionState::Failed => "failed",
        }
    }

    /// Returns `true` for terminal states.
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            ToolSessionState::Committed | ToolSessionState::Cancelled | ToolSessionState::Failed
        )
    }
}

/// Pointer event kind in a tool gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerEventKind {
    /// Pointer pressed.
    Down,
    /// Pointer moved (pressed or hover).
    Move,
    /// Pointer released.
    Up,
    /// Gesture cancelled.
    Cancel,
}

impl PointerEventKind {
    /// Parses `down`, `move`, `up`, `cancel`.
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input {
            "down" => Ok(PointerEventKind::Down),
            "move" => Ok(PointerEventKind::Move),
            "up" => Ok(PointerEventKind::Up),
            "cancel" => Ok(PointerEventKind::Cancel),
            other => Err(
                CoreError::invalid_argument(format!("Unknown pointer event kind: {other:?}")).with_details(
                    JsonValue::object([("field", "kind".into()), ("value", other.into())]),
                ),
            ),
        }
    }
}

/// Normalized pointer event in canvas coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct PointerEvent {
    /// Event kind.
    pub kind: PointerEventKind,
    /// Canvas X coordinate (integer pixel).
    pub x: i64,
    /// Canvas Y coordinate (integer pixel).
    pub y: i64,
    /// Optional pen pressure `0.0..=1.0`.
    pub pressure: Option<f64>,
    /// Optional modifier flags (passed through opaquely).
    pub modifiers: Option<JsonValue>,
}

impl PointerEvent {
    /// Creates a pointer event without pressure/modifiers.
    pub const fn new(kind: PointerEventKind, x: i64, y: i64) -> Self {
        Self {
            kind,
            x,
            y,
            pressure: None,
            modifiers: None,
        }
    }
}

/// Ephemeral preview description emitted for a tool gesture.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolPreview {
    /// Tool identifier.
    pub tool_id: String,
    /// Preview kind (`stroke`, `shape`, `selection`, `pick`, ...).
    pub kind: String,
    /// Canvas-space bounding box of the preview, if known.
    pub bounds: Option<crate::geometry::Rect>,
    /// Number of sampled points.
    pub point_count: usize,
    /// Tool-specific preview payload (never stored in the document).
    pub data: JsonValue,
}

impl ToolPreview {
    /// Serializes the preview to JSON.
    pub fn to_json(&self) -> JsonValue {
        let mut obj = JsonValue::object([
            ("tool_id", self.tool_id.clone().into()),
            ("kind", self.kind.clone().into()),
            ("point_count", (self.point_count as u64).into()),
        ]);
        if let Some(bounds) = self.bounds {
            obj.insert("bounds", bounds.to_json());
        }
        if !self.data.is_null() {
            obj.insert("data", self.data.clone());
        }
        obj
    }
}

/// View-only intent produced by view tools (`zoom`); never mutates documents.
pub type ViewIntent = JsonValue;

/// Portable outcome of a finished tool gesture / programmatic primitive.
#[derive(Clone, Debug)]
pub struct ToolChangeSet {
    /// Tool identifier that produced the change set.
    pub tool_id: String,
    /// Ordered core changes (pixel delta + structural commands).
    pub changes: Vec<Change>,
    /// Dirty summary for cache invalidation/events.
    pub dirty: DirtySummary,
    /// Tool-specific summary (`pixels_changed`, `bounds`, ...).
    pub summary: JsonValue,
    /// `true` when nothing changed.
    pub no_op: bool,
}

impl ToolChangeSet {
    /// Creates an empty no-op change set.
    pub fn empty(tool_id: impl Into<String>) -> Self {
        Self {
            tool_id: tool_id.into(),
            changes: Vec::new(),
            dirty: DirtySummary::empty(),
            summary: JsonValue::empty_object(),
            no_op: true,
        }
    }

    /// Number of core changes.
    pub fn len(&self) -> usize {
        self.changes.len()
    }

    /// Returns `true` when no core changes are present.
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }
}

/// State of one interactive gesture for a registered tool.
#[derive(Clone, Debug)]
pub struct ToolSession {
    tool_id: String,
    state: ToolSessionState,
    params: JsonValue,
    points: Vec<PointerEvent>,
    preview: Option<ToolPreview>,
    view_intent: Option<ViewIntent>,
    error: Option<CoreError>,
}

impl ToolSession {
    /// Creates an idle session for `tool_id`.
    pub fn new(tool_id: impl Into<String>) -> Self {
        Self {
            tool_id: tool_id.into(),
            state: ToolSessionState::Idle,
            params: JsonValue::empty_object(),
            points: Vec::new(),
            preview: None,
            view_intent: None,
            error: None,
        }
    }

    /// Tool identifier.
    pub fn tool_id(&self) -> &str {
        &self.tool_id
    }

    /// Current lifecycle state.
    pub fn state(&self) -> ToolSessionState {
        self.state
    }

    /// Gesture parameters (tool-specific JSON object).
    pub fn params(&self) -> &JsonValue {
        &self.params
    }

    /// Recorded pointer events.
    pub fn points(&self) -> &[PointerEvent] {
        &self.points
    }

    /// Latest preview, if emitted.
    pub fn preview(&self) -> Option<&ToolPreview> {
        self.preview.as_ref()
    }

    /// View intent produced by a view tool, if any.
    pub fn view_intent(&self) -> Option<&ViewIntent> {
        self.view_intent.as_ref()
    }

    /// Last failure, if the session is `Failed`.
    pub fn error(&self) -> Option<&CoreError> {
        self.error.as_ref()
    }

    /// Starts the gesture (`Idle -> Active`).
    pub fn begin(&mut self, params: JsonValue) -> CoreResult<()> {
        if self.state != ToolSessionState::Idle {
            return Err(self.invalid_state("begin"));
        }
        if !params.as_object().is_some() {
            return Err(CoreError::invalid_argument(
                "Tool session params must be a JSON object",
            ));
        }
        self.params = params;
        self.state = ToolSessionState::Active;
        Ok(())
    }

    /// Applies a pointer event to an active session.
    pub fn pointer(&mut self, event: PointerEvent) -> CoreResult<()> {
        if self.state != ToolSessionState::Active {
            return Err(self.invalid_state("pointer"));
        }
        if event.kind == PointerEventKind::Cancel {
            self.cancel();
            return Ok(());
        }
        if let Some(pressure) = event.pressure {
            if !(0.0..=1.0).contains(&pressure) {
                self.fail(CoreError::new(
                    ErrorCode::ValueOutOfRange,
                    "Pointer pressure must be in 0.0..=1.0",
                ));
                return Err(self.error.clone().expect("error set"));
            }
        }
        self.points.push(event);
        Ok(())
    }

    /// Marks the gesture as committed (terminal).
    pub fn finish(&mut self) -> CoreResult<()> {
        if self.state != ToolSessionState::Active {
            return Err(self.invalid_state("end"));
        }
        self.state = ToolSessionState::Committed;
        Ok(())
    }

    /// Cancels the gesture (terminal; no document changes are committed).
    pub fn cancel(&mut self) {
        if !self.state.is_terminal() {
            self.state = ToolSessionState::Cancelled;
        }
    }

    /// Marks the gesture as failed and stores the error (terminal).
    pub fn fail(&mut self, error: CoreError) {
        if !self.state.is_terminal() {
            self.state = ToolSessionState::Failed;
            self.error = Some(error);
        }
    }

    /// Stores the latest preview.
    pub fn set_preview(&mut self, preview: ToolPreview) {
        self.preview = Some(preview);
    }

    /// Stores the view intent produced by a view tool.
    pub fn set_view_intent(&mut self, intent: ViewIntent) {
        self.view_intent = Some(intent);
    }

    fn invalid_state(&self, action: &str) -> CoreError {
        CoreError::new(
            ErrorCode::Conflict,
            format!("Cannot {action} tool session in state {}", self.state.as_str()),
        )
        .with_details(JsonValue::object([("state", self.state.as_str().into())]))
    }
}
