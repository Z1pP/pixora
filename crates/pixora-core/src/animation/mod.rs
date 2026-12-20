//! Animation playback engine: pure `PlaybackPlanner`, clock-driven
//! `PlaybackSession`, frame navigation, onion-skin neighborhood selection and
//! deterministic export timing sequences.
//!
//! Playback never mutates a document and never creates history entries; all
//! state here is ephemeral view/session state owned by the Application layer.

use crate::model::{Document, TagDirection};
use crate::util::{CoreError, CoreResult, ErrorCode, FrameId, JsonValue, TagId};

/// Default limit of emitted frame changes per catch-up tick.
pub const DEFAULT_MAX_CATCHUP_STEPS: u32 = 8;
/// Hard safety cap of simulated frame steps within one tick.
pub const MAX_CATCHUP_TOTAL_STEPS: u32 = 4096;
/// Minimum playback speed multiplier.
pub const MIN_PLAYBACK_SPEED: f64 = 0.05;
/// Maximum playback speed multiplier.
pub const MAX_PLAYBACK_SPEED: f64 = 16.0;

/// Immutable frame entry of a timeline snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineFrame {
    /// Frame identifier.
    pub id: FrameId,
    /// Frame duration in milliseconds (`1..=65535`).
    pub duration_ms: u16,
}

/// Immutable tag entry of a timeline snapshot (resolved frame indices).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineTag {
    /// Tag identifier.
    pub id: TagId,
    /// Tag name.
    pub name: String,
    /// Inclusive start frame index.
    pub start_index: usize,
    /// Inclusive end frame index (`>= start_index`).
    pub end_index: usize,
    /// Tag playback direction.
    pub direction: TagDirection,
    /// Repeat count (`0` = infinite in playback).
    pub repeat: u16,
}

impl TimelineTag {
    /// Number of frames in the inclusive range.
    pub fn frame_count(&self) -> usize {
        self.end_index.saturating_sub(self.start_index) + 1
    }
}

/// Detached timeline snapshot used by planners, sessions and tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timeline {
    /// Frames in playback order (at least one in a valid document).
    pub frames: Vec<TimelineFrame>,
    /// Animation tags in document order.
    pub tags: Vec<TimelineTag>,
}

impl Timeline {
    /// Builds a timeline snapshot from a document (tags with missing frames are skipped).
    pub fn from_document(document: &Document) -> Self {
        let frames = document
            .sprite
            .frames
            .iter()
            .map(|frame| TimelineFrame {
                id: frame.id.clone(),
                duration_ms: frame.duration_ms,
            })
            .collect();
        let mut tags = Vec::new();
        for tag in &document.sprite.tags {
            let (Some(start_index), Some(end_index)) = (
                document.sprite.frame_index(&tag.start_frame_id),
                document.sprite.frame_index(&tag.end_frame_id),
            ) else {
                continue;
            };
            if start_index > end_index {
                continue;
            }
            tags.push(TimelineTag {
                id: tag.id.clone(),
                name: tag.name.clone(),
                start_index,
                end_index,
                direction: tag.direction,
                repeat: tag.repeat,
            });
        }
        Self { frames, tags }
    }

    /// Number of frames.
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Sum of all frame durations in milliseconds.
    pub fn total_duration_ms(&self) -> u64 {
        self.frames.iter().map(|f| u64::from(f.duration_ms)).sum()
    }

    /// Frame rate estimate (`frames / total_seconds`, rounded to 0.01).
    pub fn fps_estimate(&self) -> f64 {
        let total = self.total_duration_ms();
        if total == 0 {
            return 0.0;
        }
        let value = self.frames.len() as f64 * 1000.0 / total as f64;
        (value * 100.0).round() / 100.0
    }

    /// Index of a frame identifier.
    pub fn frame_index(&self, frame_id: &FrameId) -> Option<usize> {
        self.frames.iter().position(|frame| &frame.id == frame_id)
    }

    /// Looks up a tag by identifier.
    pub fn tag(&self, tag_id: &TagId) -> Option<&TimelineTag> {
        self.tags.iter().find(|tag| &tag.id == tag_id)
    }

    /// Looks up a tag by name (first match).
    pub fn tag_by_name(&self, name: &str) -> Option<&TimelineTag> {
        self.tags.iter().find(|tag| tag.name == name)
    }
}

/// Playback loop mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaybackMode {
    /// Play one pass and finish.
    Once,
    /// Loop the whole sprite or an explicit tag.
    Loop,
    /// Loop the active/explicit tag (auto-selected when omitted).
    LoopTag,
    /// Loop all frames, ignoring tags.
    AllFrames,
}

impl PlaybackMode {
    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            PlaybackMode::Once => "once",
            PlaybackMode::Loop => "loop",
            PlaybackMode::LoopTag => "loop_tag",
            PlaybackMode::AllFrames => "all_frames",
        }
    }

    /// Parses a playback mode.
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input {
            "once" => Ok(PlaybackMode::Once),
            "loop" => Ok(PlaybackMode::Loop),
            "loop_tag" => Ok(PlaybackMode::LoopTag),
            "all_frames" => Ok(PlaybackMode::AllFrames),
            other => Err(
                CoreError::invalid_argument(format!("Unknown playback mode: {other:?}")).with_details(
                    JsonValue::object([("field", "mode".into()), ("value", other.into())]),
                ),
            ),
        }
    }
}

/// Playback lifecycle status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaybackStatus {
    /// Not started or stopped.
    Stopped,
    /// Advancing with the clock.
    Playing,
    /// Suspended (no time accumulates).
    Paused,
    /// Reached the end of a finite (`once`/repeat) playback.
    Finished,
}

impl PlaybackStatus {
    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            PlaybackStatus::Stopped => "stopped",
            PlaybackStatus::Playing => "playing",
            PlaybackStatus::Paused => "paused",
            PlaybackStatus::Finished => "finished",
        }
    }
}

/// Selects the active tag for `frame_index`.
///
/// An explicit tag always wins (when present in the timeline). Otherwise the
/// most specific tag containing the frame is chosen: smallest range, then the
/// smaller start index, then the later tag in document order.
pub fn select_tag<'a>(
    timeline: &'a Timeline,
    explicit: Option<&TagId>,
    frame_index: usize,
) -> Option<&'a TimelineTag> {
    if let Some(tag_id) = explicit {
        return timeline.tag(tag_id);
    }
    timeline
        .tags
        .iter()
        .enumerate()
        .filter(|(_, tag)| tag.start_index <= frame_index && frame_index <= tag.end_index)
        .min_by(|(a_index, a), (b_index, b)| {
            let a_len = a.end_index - a.start_index;
            let b_len = b.end_index - b.start_index;
            a_len
                .cmp(&b_len)
                .then_with(|| a.start_index.cmp(&b.start_index))
                .then_with(|| b_index.cmp(a_index))
        })
        .map(|(_, tag)| tag)
}

/// Builds one traversal cycle of `[start, end]` following `direction`.
///
/// `PingPong`/`PingPongReverse` cycles avoid duplicating the boundary frames so
/// consecutive cycles form a continuous ping-pong (`0,1,2,3,2,1,0,1,…`).
pub fn cycle_sequence(start: usize, end: usize, direction: TagDirection) -> Vec<usize> {
    let (start, end) = if start <= end { (start, end) } else { (end, start) };
    let len = end - start + 1;
    if len <= 1 {
        return vec![start];
    }
    match direction {
        TagDirection::Forward => (start..=end).collect(),
        TagDirection::Reverse => (start..=end).rev().collect(),
        TagDirection::PingPong => {
            let mut out: Vec<usize> = (start..=end).collect();
            out.extend((start + 1..end).rev());
            out
        }
        TagDirection::PingPongReverse => {
            let mut out: Vec<usize> = (start..=end).rev().collect();
            out.extend(start + 1..end);
            out
        }
    }
}

/// Immutable play plan: frame sequence, loop/pass budget and tag metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaybackPlan {
    /// Requested mode.
    pub mode: PlaybackMode,
    /// Frame indices in one cycle.
    pub sequence: Vec<usize>,
    /// Whether passes repeat forever.
    pub loop_forever: bool,
    /// Total passes for finite playback (`Some(n)` when `!loop_forever`).
    pub total_passes: Option<u32>,
    /// Active tag (only when the range/direction came from a tag).
    pub tag_id: Option<TagId>,
    /// Effective direction pattern of the sequence.
    pub direction: TagDirection,
}

impl PlaybackPlan {
    /// Builds a plan for `mode`, optional explicit `tag_id` and start frame.
    pub fn build(
        timeline: &Timeline,
        mode: PlaybackMode,
        tag_id: Option<&TagId>,
        start_frame: usize,
    ) -> CoreResult<Self> {
        if timeline.frames.is_empty() {
            return Err(CoreError::invalid_argument("Timeline has no frames"));
        }
        if start_frame >= timeline.frames.len() {
            return Err(CoreError::new(
                ErrorCode::FrameNotFound,
                format!("Frame index {start_frame} is out of range"),
            )
            .with_details(crate::util::JsonValue::object([(
                "frame_index",
                (start_frame as u64).into(),
            )])));
        }
        if let Some(explicit) = tag_id {
            if timeline.tag(explicit).is_none() {
                return Err(
                    CoreError::new(ErrorCode::TagNotFound, format!("Tag {explicit} not found")).with_details(
                        crate::util::JsonValue::object([(
                            "tag_id",
                            crate::util::JsonValue::String(explicit.as_str().to_string()),
                        )]),
                    ),
                );
            }
        }
        let selected_tag: Option<&TimelineTag> = match mode {
            PlaybackMode::AllFrames => None,
            PlaybackMode::Once | PlaybackMode::Loop => tag_id.and_then(|id| timeline.tag(id)),
            PlaybackMode::LoopTag => match tag_id {
                Some(id) => timeline.tag(id),
                None => select_tag(timeline, None, start_frame),
            },
        };
        let (start_index, end_index, direction, plan_tag_id) = match selected_tag {
            Some(tag) => (
                tag.start_index,
                tag.end_index,
                tag.direction,
                Some(tag.id.clone()),
            ),
            None => (
                0,
                timeline.frames.len().saturating_sub(1),
                TagDirection::Forward,
                None,
            ),
        };
        let sequence = cycle_sequence(start_index, end_index, direction);
        let repeat = selected_tag.map_or(0, |tag| tag.repeat);
        let (loop_forever, total_passes) = match mode {
            PlaybackMode::AllFrames => (true, None),
            PlaybackMode::Once => (false, Some(1)),
            PlaybackMode::Loop | PlaybackMode::LoopTag => {
                if selected_tag.is_some() && repeat > 0 {
                    (false, Some(u32::from(repeat)))
                } else {
                    (true, None)
                }
            }
        };
        Ok(Self {
            mode,
            sequence,
            loop_forever,
            total_passes,
            tag_id: plan_tag_id,
            direction,
        })
    }

    /// Inclusive frame index range covered by the plan.
    pub fn range(&self) -> (usize, usize) {
        match (self.sequence.iter().min(), self.sequence.iter().max()) {
            (Some(min), Some(max)) => (*min, *max),
            _ => (0, 0),
        }
    }

    /// Initial direction sign for the plan's direction pattern.
    pub fn initial_direction(&self) -> i8 {
        match self.direction {
            TagDirection::Forward | TagDirection::PingPong => 1,
            TagDirection::Reverse | TagDirection::PingPongReverse => -1,
        }
    }

    /// First position in `sequence` showing `frame_index` (if present).
    pub fn position_of(&self, frame_index: usize) -> Option<usize> {
        self.sequence.iter().position(|&index| index == frame_index)
    }
}

/// Mutable planner state.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackState {
    /// Current plan.
    pub plan: PlaybackPlan,
    /// Position inside `plan.sequence`.
    pub position: usize,
    /// Completed passes (relevant for finite repeat/once playback).
    pub passes_done: u32,
    /// Playback status.
    pub status: PlaybackStatus,
    /// Speed multiplier (`0.05..=16.0`).
    pub speed: f64,
    /// Last movement direction (`+1` forward, `-1` reverse).
    pub direction: i8,
}

impl PlaybackState {
    /// Current frame index.
    pub fn current_index(&self) -> usize {
        self.plan.sequence.get(self.position).copied().unwrap_or(0)
    }
}

/// One planner step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaybackStep {
    /// Frame index before the step.
    pub from_index: usize,
    /// Frame index after the step.
    pub to_index: usize,
    /// Movement direction after the step.
    pub direction: i8,
    /// New position in the plan sequence.
    pub position: usize,
    /// `true` when the step wrapped from the end to the start of a pass.
    pub wrapped: bool,
    /// `true` when a finite playback finished with this step.
    pub finished: bool,
    /// `true` when the step started a new pass.
    pub pass_started: bool,
}

/// Creates an initial state for `plan` starting at `start_frame` when present
/// in the sequence (otherwise at sequence position 0).
pub fn start_state(plan: PlaybackPlan, start_frame: Option<usize>, speed: f64) -> PlaybackState {
    let position = start_frame.and_then(|index| plan.position_of(index)).unwrap_or(0);
    let direction = plan.initial_direction();
    PlaybackState {
        plan,
        position,
        passes_done: 0,
        status: PlaybackStatus::Playing,
        speed,
        direction,
    }
}

/// Advances a playing state by one frame step; finished/stopped/paused states are unchanged.
pub fn planner_advance(state: &mut PlaybackState) -> PlaybackStep {
    let from_index = state.current_index();
    if state.status != PlaybackStatus::Playing || state.plan.sequence.is_empty() {
        return PlaybackStep {
            from_index,
            to_index: from_index,
            direction: state.direction,
            position: state.position,
            wrapped: false,
            finished: false,
            pass_started: false,
        };
    }
    let last_position = state.plan.sequence.len() - 1;
    if state.position < last_position {
        let position = state.position + 1;
        let to_index = state.plan.sequence[position];
        if to_index != from_index {
            state.direction = if to_index > from_index { 1 } else { -1 };
        }
        state.position = position;
        return PlaybackStep {
            from_index,
            to_index,
            direction: state.direction,
            position,
            wrapped: false,
            finished: false,
            pass_started: false,
        };
    }
    let passes_done = state.passes_done.saturating_add(1);
    let finished = state.plan.total_passes.is_some_and(|total| passes_done >= total);
    state.passes_done = passes_done;
    if finished {
        state.status = PlaybackStatus::Finished;
        PlaybackStep {
            from_index,
            to_index: from_index,
            direction: state.direction,
            position: state.position,
            wrapped: false,
            finished: true,
            pass_started: false,
        }
    } else {
        let position = 0;
        let to_index = state.plan.sequence[0];
        if to_index != from_index {
            state.direction = if to_index > from_index { 1 } else { -1 };
        }
        state.position = position;
        PlaybackStep {
            from_index,
            to_index,
            direction: state.direction,
            position,
            wrapped: true,
            finished: false,
            pass_started: true,
        }
    }
}

/// Ephemeral playback event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaybackEvent {
    /// The current frame changed.
    FrameChanged {
        /// New frame identifier.
        frame_id: FrameId,
        /// New frame index.
        index: usize,
        /// Cause (`tick`, `step`, `timeline_changed`, `catch_up`).
        reason: String,
    },
    /// Status/mode changed.
    StateChanged {
        /// New status.
        status: PlaybackStatus,
        /// Cause.
        reason: String,
    },
    /// Finite playback reached its end.
    Finished,
}

/// Neighbor frame used by onion-skin selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NeighborFrame {
    /// Neighbor frame index.
    pub index: usize,
    /// `true` for previous frames, `false` for next frames.
    pub is_previous: bool,
    /// Distance from the current frame (`1` = nearest).
    pub distance: u32,
}

/// Selects onion-skin neighbor frames.
///
/// With `loop_tag == true` and an active tag (explicit or the most specific tag
/// containing the current frame), neighbors wrap inside the tag range.
/// Otherwise they are clipped to the document bounds. Returned order matches
/// painter order: farthest previous to nearest previous, then farthest next to
/// nearest next; the current frame is never included.
pub fn neighbor_frames(
    timeline: &Timeline,
    current_index: usize,
    prev: u32,
    next: u32,
    loop_tag: bool,
    tag_id: Option<&TagId>,
) -> Vec<NeighborFrame> {
    let frame_count = timeline.frames.len();
    if current_index >= frame_count {
        return Vec::new();
    }
    let tag_range: Option<(usize, usize)> = if loop_tag {
        let tag = match tag_id {
            Some(id) => timeline
                .tag(id)
                .filter(|tag| tag.start_index <= current_index && current_index <= tag.end_index),
            None => select_tag(timeline, None, current_index),
        };
        tag.map(|tag| (tag.start_index, tag.end_index))
    } else {
        None
    };
    let mut out = Vec::new();
    for distance in (1..=prev).rev() {
        let index = if let Some((start, end)) = tag_range {
            let len = end - start + 1;
            let shift = (distance as usize) % len;
            if shift == 0 {
                continue;
            }
            start + ((current_index - start + len - shift) % len)
        } else if (distance as usize) <= current_index {
            current_index - distance as usize
        } else {
            continue;
        };
        if index == current_index || index >= frame_count {
            continue;
        }
        out.push(NeighborFrame {
            index,
            is_previous: true,
            distance,
        });
    }
    for distance in (1..=next).rev() {
        let index = if let Some((start, end)) = tag_range {
            let len = end - start + 1;
            let shift = (distance as usize) % len;
            if shift == 0 {
                continue;
            }
            start + ((current_index - start + shift) % len)
        } else if current_index + (distance as usize) < frame_count {
            current_index + distance as usize
        } else {
            continue;
        };
        if index == current_index || index >= frame_count {
            continue;
        }
        out.push(NeighborFrame {
            index,
            is_previous: false,
            distance,
        });
    }
    out
}

/// Frame navigation helper over a timeline snapshot.
pub struct FrameNavigator<'a> {
    timeline: &'a Timeline,
}

impl<'a> FrameNavigator<'a> {
    /// Creates a navigator over `timeline`.
    pub fn new(timeline: &'a Timeline) -> Self {
        Self { timeline }
    }

    /// First frame index (`0`) when the timeline is non-empty.
    pub fn first_index(&self) -> Option<usize> {
        if self.timeline.frames.is_empty() {
            None
        } else {
            Some(0)
        }
    }

    /// Last frame index when the timeline is non-empty.
    pub fn last_index(&self) -> Option<usize> {
        self.timeline.frames.len().checked_sub(1)
    }

    /// First/last frame identifiers.
    pub fn first_id(&self) -> Option<&FrameId> {
        self.timeline.frames.first().map(|frame| &frame.id)
    }

    /// Last frame identifier.
    pub fn last_id(&self) -> Option<&FrameId> {
        self.timeline.frames.last().map(|frame| &frame.id)
    }

    /// Next frame index (clamped or wrapped to the document bounds).
    pub fn next_index(&self, current: usize, wrap: bool) -> Option<usize> {
        let len = self.timeline.frames.len();
        if len == 0 {
            return None;
        }
        if current + 1 < len {
            Some(current + 1)
        } else if wrap {
            Some(0)
        } else {
            Some(len - 1)
        }
    }

    /// Previous frame index (clamped or wrapped to the document bounds).
    pub fn prev_index(&self, current: usize, wrap: bool) -> Option<usize> {
        let len = self.timeline.frames.len();
        if len == 0 {
            return None;
        }
        if current > 0 {
            Some(current - 1)
        } else if wrap {
            Some(len - 1)
        } else {
            Some(0)
        }
    }

    /// Resolves a frame identifier to its index.
    pub fn goto_id(&self, frame_id: &FrameId) -> Option<usize> {
        self.timeline.frame_index(frame_id)
    }

    /// Next tag boundary index in `direction` (`+1`/`-1`), wrapping inside the tag.
    pub fn next_tag_boundary(&self, tag_id: &TagId, current: usize, direction: i8) -> Option<usize> {
        let tag = self.timeline.tag(tag_id)?;
        if current < tag.start_index || current > tag.end_index {
            return None;
        }
        let len = tag.frame_count();
        if direction >= 0 {
            if current == tag.end_index {
                Some(tag.start_index)
            } else {
                Some(current + 1)
            }
        } else if current == tag.start_index {
            Some(tag.end_index)
        } else {
            Some(current - 1)
        }
        .filter(|_| len > 0)
    }

    /// First frame index of a tag.
    pub fn first_in_tag(&self, tag_id: &TagId) -> Option<usize> {
        self.timeline.tag(tag_id).map(|tag| tag.start_index)
    }

    /// Last frame index of a tag.
    pub fn last_in_tag(&self, tag_id: &TagId) -> Option<usize> {
        self.timeline.tag(tag_id).map(|tag| tag.end_index)
    }
}

/// Frame selection for deterministic export timing sequences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameSelection {
    /// All frames in order.
    All,
    /// Frames of a tag expanded by its direction.
    Tag(TagId),
    /// Explicit frame indices in the requested order.
    Indices(Vec<usize>),
}

/// One frame in an export timing sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportFrame {
    /// Frame index.
    pub frame_index: usize,
    /// Frame identifier.
    pub frame_id: FrameId,
    /// Duration in milliseconds.
    pub duration_ms: u16,
    /// GIF-style delay in centiseconds (`clamp(round(ms/10), 1, 65535)`).
    pub delay_cs: u16,
}

/// Deterministic sequence for GIF/spritesheet export (no timers involved).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportSequence {
    /// Frames in playback/export order.
    pub frames: Vec<ExportFrame>,
    /// Non-fatal warnings (`TAG_REPEAT_ZERO_AS_ONE`, `GIF_DELAY_ROUNDED`).
    pub warnings: Vec<String>,
    /// Sum of durations of `frames`.
    pub total_duration_ms: u64,
}

/// Computes the deterministic export sequence for `selection`.
pub fn export_sequence(
    timeline: &Timeline,
    selection: &FrameSelection,
    use_tag_repeat: bool,
) -> CoreResult<ExportSequence> {
    if timeline.frames.is_empty() {
        return Err(CoreError::invalid_argument("Timeline has no frames"));
    }
    let mut warnings = Vec::new();
    let indices: Vec<usize> = match selection {
        FrameSelection::All => (0..timeline.frames.len()).collect(),
        FrameSelection::Indices(indices) => {
            if indices.is_empty() {
                return Err(CoreError::invalid_argument("Frame selection must not be empty"));
            }
            for &index in indices {
                if index >= timeline.frames.len() {
                    return Err(CoreError::new(
                        ErrorCode::FrameNotFound,
                        format!("Frame index {index} is out of range"),
                    ));
                }
            }
            indices.clone()
        }
        FrameSelection::Tag(tag_id) => {
            let tag = timeline
                .tag(tag_id)
                .ok_or_else(|| CoreError::new(ErrorCode::TagNotFound, format!("Tag {tag_id} not found")))?;
            let cycle = cycle_sequence(tag.start_index, tag.end_index, tag.direction);
            let passes: u32 = if !use_tag_repeat {
                1
            } else if tag.repeat == 0 {
                warnings.push("TAG_REPEAT_ZERO_AS_ONE".to_string());
                1
            } else {
                u32::from(tag.repeat)
            };
            let total = cycle.len().saturating_mul(passes as usize);
            if total > 1_000_000 {
                return Err(CoreError::limit_exceeded(
                    "Export sequence exceeds 1000000 frames",
                ));
            }
            let mut out = Vec::with_capacity(total);
            for _ in 0..passes {
                out.extend_from_slice(&cycle);
            }
            out
        }
    };
    let mut frames = Vec::with_capacity(indices.len());
    let mut total_duration_ms = 0u64;
    let mut delay_rounded = false;
    for index in indices {
        let frame = &timeline.frames[index];
        let rounded = (u32::from(frame.duration_ms) + 5) / 10;
        let delay_cs = rounded.clamp(1, u32::from(u16::MAX)) as u16;
        if rounded * 10 != u32::from(frame.duration_ms) {
            delay_rounded = true;
        }
        total_duration_ms += u64::from(frame.duration_ms);
        frames.push(ExportFrame {
            frame_index: index,
            frame_id: frame.id.clone(),
            duration_ms: frame.duration_ms,
            delay_cs,
        });
    }
    if delay_rounded && !warnings.iter().any(|w| w == "GIF_DELAY_ROUNDED") {
        warnings.push("GIF_DELAY_ROUNDED".to_string());
    }
    Ok(ExportSequence {
        frames,
        warnings,
        total_duration_ms,
    })
}

fn validate_speed(speed: f64) -> CoreResult<()> {
    if !speed.is_finite() || !(MIN_PLAYBACK_SPEED..=MAX_PLAYBACK_SPEED).contains(&speed) {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            format!("speed must be in {MIN_PLAYBACK_SPEED}..={MAX_PLAYBACK_SPEED}, got {speed}"),
        )
        .with_details(crate::util::JsonValue::object([(
            "field",
            crate::util::JsonValue::String("speed".to_string()),
        )])));
    }
    Ok(())
}

fn frame_duration_us(duration_ms: u16, speed: f64) -> u64 {
    let micros = f64::from(duration_ms) * 1000.0 / speed;
    if !micros.is_finite() || micros < 1.0 {
        1
    } else if micros > u64::MAX as f64 {
        u64::MAX
    } else {
        micros.round() as u64
    }
}

/// Clock-driven playback session (uses monotonic milliseconds supplied by the caller).
#[derive(Clone, Debug)]
pub struct PlaybackSession {
    timeline: Timeline,
    state: PlaybackState,
    elapsed_us: u64,
    last_tick_ms: u64,
    max_catchup_steps: u32,
}

impl PlaybackSession {
    /// Starts a playing session at `start_frame` (when present in the plan).
    pub fn start(
        timeline: Timeline,
        mode: PlaybackMode,
        tag_id: Option<&TagId>,
        start_frame: Option<usize>,
        speed: f64,
        now_monotonic_ms: u64,
    ) -> CoreResult<Self> {
        validate_speed(speed)?;
        if timeline.frames.is_empty() {
            return Err(CoreError::invalid_argument("Timeline has no frames"));
        }
        let start = start_frame.unwrap_or(0);
        if start >= timeline.frames.len() {
            return Err(CoreError::new(
                ErrorCode::FrameNotFound,
                format!("Frame index {start} is out of range"),
            ));
        }
        let plan = PlaybackPlan::build(&timeline, mode, tag_id, start)?;
        let state = start_state(plan, Some(start), speed);
        Ok(Self {
            timeline,
            state,
            elapsed_us: 0,
            last_tick_ms: now_monotonic_ms,
            max_catchup_steps: DEFAULT_MAX_CATCHUP_STEPS,
        })
    }

    /// Overrides the number of emitted frame changes per tick (tests).
    #[must_use]
    pub fn with_max_catchup_steps(mut self, steps: u32) -> Self {
        self.max_catchup_steps = steps.max(1);
        self
    }

    /// Current planner state.
    pub fn state(&self) -> &PlaybackState {
        &self.state
    }

    /// Last synchronized timeline.
    pub fn timeline(&self) -> &Timeline {
        &self.timeline
    }

    /// Current frame index.
    pub fn current_index(&self) -> usize {
        self.state.current_index()
    }

    /// Current frame identifier.
    pub fn current_frame_id(&self) -> Option<&FrameId> {
        self.timeline
            .frames
            .get(self.current_index())
            .map(|frame| &frame.id)
    }

    /// Accumulated time within the current frame in microseconds.
    pub fn elapsed_us(&self) -> u64 {
        self.elapsed_us
    }

    fn reconcile_timeline(&mut self, timeline: &Timeline, events: &mut Vec<PlaybackEvent>) {
        if &self.timeline == timeline {
            return;
        }
        let old_index = self.current_index();
        let old_frame_id = self.timeline.frames.get(old_index).map(|frame| frame.id.clone());
        let status = self.state.status;
        let mode = self.state.plan.mode;
        let requested_tag = self
            .state
            .plan
            .tag_id
            .clone()
            .filter(|id| timeline.tag(id).is_some());
        if timeline.frames.is_empty() {
            self.timeline = timeline.clone();
            self.state.status = PlaybackStatus::Stopped;
            events.push(PlaybackEvent::StateChanged {
                status: PlaybackStatus::Stopped,
                reason: "timeline_changed".to_string(),
            });
            return;
        }
        let new_index = old_frame_id
            .as_ref()
            .and_then(|id| timeline.frame_index(id))
            .unwrap_or_else(|| old_index.min(timeline.frames.len() - 1));
        let new_plan = match PlaybackPlan::build(timeline, mode, requested_tag.as_ref(), new_index) {
            Ok(plan) => plan,
            Err(_) => {
                self.timeline = timeline.clone();
                return;
            }
        };
        let plan_changed = new_plan != self.state.plan;
        let new_frame_id = timeline.frames.get(new_index).map(|frame| frame.id.clone());
        let frame_changed = new_index != old_index || new_frame_id != old_frame_id;
        if plan_changed {
            self.state.position = new_plan.position_of(new_index).unwrap_or(0);
            self.state.plan = new_plan;
            self.state.passes_done = 0;
            self.state.direction = self.state.plan.initial_direction();
        }
        self.timeline = timeline.clone();
        if plan_changed || frame_changed {
            events.push(PlaybackEvent::StateChanged {
                status,
                reason: "timeline_changed".to_string(),
            });
        }
        if frame_changed {
            if let Some(frame) = timeline.frames.get(new_index) {
                events.push(PlaybackEvent::FrameChanged {
                    frame_id: frame.id.clone(),
                    index: new_index,
                    reason: "timeline_changed".to_string(),
                });
            }
        }
    }

    /// Advances the playing session to `now_monotonic_ms` and returns new events.
    pub fn tick(&mut self, timeline: &Timeline, now_monotonic_ms: u64) -> Vec<PlaybackEvent> {
        let mut events = Vec::new();
        self.reconcile_timeline(timeline, &mut events);
        if self.state.status != PlaybackStatus::Playing || self.timeline.frames.is_empty() {
            self.last_tick_ms = now_monotonic_ms;
            return events;
        }
        let delta_ms = now_monotonic_ms.saturating_sub(self.last_tick_ms);
        self.last_tick_ms = now_monotonic_ms;
        if delta_ms > 0 {
            self.elapsed_us = self.elapsed_us.saturating_add(delta_ms.saturating_mul(1_000));
        }
        let current = self.current_index();
        let mut duration_us = frame_duration_us(self.timeline.frames[current].duration_ms, self.state.speed);
        let budget = self.max_catchup_steps.max(1);
        let mut emitted_frame_changes = 0u32;
        let mut last_emitted_index: Option<usize> = Some(current);
        let mut steps = 0u32;
        while self.state.status == PlaybackStatus::Playing && self.elapsed_us >= duration_us {
            self.elapsed_us -= duration_us;
            let step = planner_advance(&mut self.state);
            steps = steps.saturating_add(1);
            let changed = step.to_index != step.from_index;
            let push_frame_changed = |events: &mut Vec<PlaybackEvent>, index: usize, reason: &str| {
                if let Some(frame) = self.timeline.frames.get(index) {
                    events.push(PlaybackEvent::FrameChanged {
                        frame_id: frame.id.clone(),
                        index,
                        reason: reason.to_string(),
                    });
                }
            };
            if step.finished {
                if changed && last_emitted_index != Some(step.to_index) {
                    push_frame_changed(&mut events, step.to_index, "tick");
                    last_emitted_index = Some(step.to_index);
                }
                events.push(PlaybackEvent::Finished);
                break;
            }
            if changed && emitted_frame_changes < budget {
                push_frame_changed(&mut events, step.to_index, "tick");
                emitted_frame_changes = emitted_frame_changes.saturating_add(1);
                last_emitted_index = Some(step.to_index);
            }
            duration_us = frame_duration_us(
                self.timeline.frames[self.current_index()].duration_ms,
                self.state.speed,
            )
            .max(1);
            if steps >= MAX_CATCHUP_TOTAL_STEPS {
                self.elapsed_us = 0;
                break;
            }
        }
        if self.state.status != PlaybackStatus::Finished {
            let final_index = self.current_index();
            if last_emitted_index != Some(final_index) {
                if let Some(frame) = self.timeline.frames.get(final_index) {
                    events.push(PlaybackEvent::FrameChanged {
                        frame_id: frame.id.clone(),
                        index: final_index,
                        reason: "catch_up".to_string(),
                    });
                }
            }
        }
        events
    }

    /// Pauses playback at `now_monotonic_ms` (time does not accumulate while paused).
    pub fn pause(&mut self, now_monotonic_ms: u64) -> Vec<PlaybackEvent> {
        self.last_tick_ms = now_monotonic_ms;
        if self.state.status != PlaybackStatus::Playing {
            return Vec::new();
        }
        self.state.status = PlaybackStatus::Paused;
        vec![PlaybackEvent::StateChanged {
            status: PlaybackStatus::Paused,
            reason: "pause".to_string(),
        }]
    }

    /// Resumes a paused playback at `now_monotonic_ms`.
    pub fn resume(&mut self, now_monotonic_ms: u64) -> Vec<PlaybackEvent> {
        self.last_tick_ms = now_monotonic_ms;
        if self.state.status != PlaybackStatus::Paused {
            return Vec::new();
        }
        self.state.status = PlaybackStatus::Playing;
        vec![PlaybackEvent::StateChanged {
            status: PlaybackStatus::Playing,
            reason: "resume".to_string(),
        }]
    }

    /// Stops playback (status becomes `Stopped`, elapsed time resets).
    pub fn stop(&mut self) -> Vec<PlaybackEvent> {
        self.state.status = PlaybackStatus::Stopped;
        self.elapsed_us = 0;
        vec![PlaybackEvent::StateChanged {
            status: PlaybackStatus::Stopped,
            reason: "stop".to_string(),
        }]
    }

    /// Changes speed (applies to the current frame duration on the next tick).
    pub fn set_speed(&mut self, speed: f64) -> CoreResult<()> {
        validate_speed(speed)?;
        self.state.speed = speed;
        Ok(())
    }

    /// Steps one frame in `direction` (`+1` next, `-1` previous) while not playing.
    pub fn step(
        &mut self,
        timeline: &Timeline,
        direction: i8,
        tag_id: Option<&TagId>,
    ) -> CoreResult<Vec<PlaybackEvent>> {
        if self.state.status == PlaybackStatus::Playing {
            return Err(CoreError::new(
                ErrorCode::Conflict,
                "Playback is running; pause or stop it before stepping",
            )
            .with_details(crate::util::JsonValue::object([(
                "reason",
                crate::util::JsonValue::String("playback_playing".to_string()),
            )])));
        }
        let mut events = Vec::new();
        self.reconcile_timeline(timeline, &mut events);
        if timeline.frames.is_empty() {
            return Ok(events);
        }
        let range_tag = match tag_id {
            Some(id) => {
                let tag = timeline
                    .tag(id)
                    .ok_or_else(|| CoreError::new(ErrorCode::TagNotFound, format!("Tag {id} not found")))?;
                Some(tag.clone())
            }
            None => self
                .state
                .plan
                .tag_id
                .as_ref()
                .and_then(|id| timeline.tag(id).cloned()),
        };
        let (start, end) = range_tag.as_ref().map_or((0, timeline.frames.len() - 1), |tag| {
            (tag.start_index, tag.end_index)
        });
        let current = self.current_index().clamp(start, end);
        let next = if direction >= 0 {
            (current + 1).min(end)
        } else {
            current.saturating_sub(1).max(start)
        };
        self.elapsed_us = 0;
        if self.state.status == PlaybackStatus::Stopped || self.state.status == PlaybackStatus::Finished {
            self.state.status = PlaybackStatus::Paused;
        }
        let requested_tag = match tag_id {
            Some(id) => Some(id.clone()),
            None => self.state.plan.tag_id.clone(),
        };
        if next != current {
            self.state.plan =
                PlaybackPlan::build(timeline, self.state.plan.mode, requested_tag.as_ref(), next)?;
            self.state.position = self.state.plan.position_of(next).unwrap_or(0);
            self.state.passes_done = 0;
            self.state.direction = self.state.plan.initial_direction();
            if let Some(frame) = timeline.frames.get(next) {
                events.push(PlaybackEvent::FrameChanged {
                    frame_id: frame.id.clone(),
                    index: next,
                    reason: "step".to_string(),
                });
            }
        }
        Ok(events)
    }

    /// Switches loop mode/tag, keeping the current frame and status.
    pub fn set_loop_mode(
        &mut self,
        timeline: &Timeline,
        mode: PlaybackMode,
        tag_id: Option<&TagId>,
    ) -> CoreResult<Vec<PlaybackEvent>> {
        let mut events = Vec::new();
        self.reconcile_timeline(timeline, &mut events);
        if timeline.frames.is_empty() {
            return Ok(events);
        }
        let current = self.current_index();
        let plan = PlaybackPlan::build(timeline, mode, tag_id, current)?;
        self.state.position = plan.position_of(current).unwrap_or(0);
        self.state.plan = plan;
        self.state.passes_done = 0;
        self.state.direction = self.state.plan.initial_direction();
        self.elapsed_us = 0;
        if self.state.status == PlaybackStatus::Finished {
            self.state.status = PlaybackStatus::Paused;
        }
        events.push(PlaybackEvent::StateChanged {
            status: self.state.status,
            reason: "mode_changed".to_string(),
        });
        Ok(events)
    }
}
