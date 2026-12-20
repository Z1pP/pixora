//! P5 animation engine tests: tables for `PlaybackPlanner`, virtual-clock
//! `PlaybackSession`, frame navigation, onion neighbors and export sequences.

use pixora_core::animation::{
    cycle_sequence, export_sequence, neighbor_frames, planner_advance, select_tag, start_state,
    ExportSequence, FrameNavigator, FrameSelection, PlaybackEvent, PlaybackMode, PlaybackPlan,
    PlaybackSession, PlaybackState, PlaybackStatus, Timeline, TimelineFrame, TimelineTag,
};
use pixora_core::model::TagDirection;
use pixora_core::util::{FrameId, TagId};

fn fid(index: usize) -> FrameId {
    FrameId::parse(&format!("frm_{index}")).unwrap()
}

fn tid(name: &str) -> TagId {
    TagId::parse(&format!("tag_{name}")).unwrap()
}

fn timeline_with(durations: &[u16]) -> Timeline {
    Timeline {
        frames: durations
            .iter()
            .enumerate()
            .map(|(index, duration)| TimelineFrame {
                id: fid(index),
                duration_ms: *duration,
            })
            .collect(),
        tags: Vec::new(),
    }
}

fn tag(
    name: &str,
    start_index: usize,
    end_index: usize,
    direction: TagDirection,
    repeat: u16,
) -> TimelineTag {
    TimelineTag {
        id: tid(name),
        name: name.to_string(),
        start_index,
        end_index,
        direction,
        repeat,
    }
}

fn frame_events(events: &[PlaybackEvent]) -> Vec<(usize, String)> {
    events
        .iter()
        .filter_map(|event| match event {
            PlaybackEvent::FrameChanged { index, reason, .. } => Some((*index, reason.clone())),
            _ => None,
        })
        .collect()
}

fn state_indices(mut state: PlaybackState, steps: usize) -> Vec<usize> {
    let mut visited = Vec::new();
    for _ in 0..steps {
        let step = planner_advance(&mut state);
        visited.push(step.to_index);
        if step.finished {
            break;
        }
    }
    visited
}

#[test]
fn playback_plan_cycle_sequences_and_states_table() {
    // Cycle sequences for range 1..=3.
    assert_eq!(cycle_sequence(1, 3, TagDirection::Forward), vec![1, 2, 3]);
    assert_eq!(cycle_sequence(1, 3, TagDirection::Reverse), vec![3, 2, 1]);
    assert_eq!(cycle_sequence(1, 3, TagDirection::PingPong), vec![1, 2, 3, 2]);
    assert_eq!(
        cycle_sequence(1, 3, TagDirection::PingPongReverse),
        vec![3, 2, 1, 2]
    );
    assert_eq!(cycle_sequence(2, 2, TagDirection::PingPong), vec![2]);
    assert_eq!(cycle_sequence(0, 1, TagDirection::Reverse), vec![1, 0]);

    let mut timeline = timeline_with(&[100, 200, 100, 200, 100]);
    timeline.tags = vec![
        tag("all", 0, 4, TagDirection::Forward, 0),
        tag("rev", 0, 4, TagDirection::Reverse, 0),
        tag("pp", 1, 3, TagDirection::PingPong, 2),
        tag("ppr", 1, 3, TagDirection::PingPongReverse, 0),
        tag("inner", 2, 2, TagDirection::Forward, 0),
    ];

    // Loop without a tag: whole sprite, infinite.
    let plan = PlaybackPlan::build(&timeline, PlaybackMode::Loop, None, 0).unwrap();
    assert_eq!(plan.sequence, vec![0, 1, 2, 3, 4]);
    assert!(plan.loop_forever);
    assert_eq!(plan.total_passes, None);
    assert_eq!(plan.tag_id, None);

    // AllFrames ignores an explicit tag.
    let plan = PlaybackPlan::build(&timeline, PlaybackMode::AllFrames, Some(&tid("pp")), 2).unwrap();
    assert_eq!(plan.sequence, vec![0, 1, 2, 3, 4]);
    assert!(plan.loop_forever);
    assert_eq!(plan.tag_id, None);

    // Explicit tag with repeat=2: finite two passes.
    let plan = PlaybackPlan::build(&timeline, PlaybackMode::Loop, Some(&tid("pp")), 1).unwrap();
    assert_eq!(plan.sequence, vec![1, 2, 3, 2]);
    assert!(!plan.loop_forever);
    assert_eq!(plan.total_passes, Some(2));
    assert_eq!(plan.tag_id, Some(tid("pp")));
    assert_eq!(plan.direction, TagDirection::PingPong);

    // LoopTag auto-selects the most specific tag containing the start frame.
    let plan = PlaybackPlan::build(&timeline, PlaybackMode::LoopTag, None, 2).unwrap();
    assert_eq!(plan.tag_id, Some(tid("inner")));
    assert_eq!(plan.sequence, vec![2]);
    assert!(plan.loop_forever);
    // Equal ranges tie-break to the tag later in document order (ppr after pp).
    let plan = PlaybackPlan::build(&timeline, PlaybackMode::LoopTag, None, 1).unwrap();
    assert_eq!(plan.tag_id, Some(tid("ppr")));
    assert_eq!(plan.sequence, vec![3, 2, 1, 2]);
    assert!(plan.loop_forever);
    assert_eq!(plan.total_passes, None);
    // Explicit tag pp still selects ping-pong with repeat=2.
    let plan = PlaybackPlan::build(&timeline, PlaybackMode::LoopTag, Some(&tid("pp")), 1).unwrap();
    assert_eq!(plan.tag_id, Some(tid("pp")));
    assert_eq!(plan.sequence, vec![1, 2, 3, 2]);
    assert_eq!(plan.total_passes, Some(2));

    // Once without tag: one forward pass, finite; missing/unknown tags error.
    let plan = PlaybackPlan::build(&timeline, PlaybackMode::Once, None, 0).unwrap();
    assert_eq!(plan.sequence, vec![0, 1, 2, 3, 4]);
    assert_eq!(plan.total_passes, Some(1));
    assert!(!plan.loop_forever);
    let err = PlaybackPlan::build(&timeline, PlaybackMode::Loop, Some(&tid("missing")), 0).unwrap_err();
    assert_eq!(err.code, pixora_core::util::ErrorCode::TagNotFound);
    let err = PlaybackPlan::build(&timeline, PlaybackMode::Loop, None, 99).unwrap_err();
    assert_eq!(err.code, pixora_core::util::ErrorCode::FrameNotFound);

    // Once start at frame 2: visits 2 -> 3 -> 4 -> finished (stays at 4).
    let mut state = start_state(plan, Some(2), 1.0);
    assert_eq!(state.status, PlaybackStatus::Playing);
    assert_eq!(state.current_index(), 2);
    let step = planner_advance(&mut state);
    assert_eq!((step.from_index, step.to_index), (2, 3));
    assert!(!step.finished);
    let step = planner_advance(&mut state);
    assert_eq!((step.from_index, step.to_index), (3, 4));
    let step = planner_advance(&mut state);
    assert_eq!(step.to_index, 4);
    assert!(step.finished);
    assert_eq!(state.status, PlaybackStatus::Finished);
    assert_eq!(state.passes_done, 1);
    // Further advances are no-ops.
    let step = planner_advance(&mut state);
    assert!(!step.finished);
    assert_eq!(state.current_index(), 4);

    // Ping-pong loop tag repeat=2: sequence 1,2,3,2 repeated twice then finished.
    let plan = PlaybackPlan::build(&timeline, PlaybackMode::LoopTag, Some(&tid("pp")), 1).unwrap();
    let mut state = start_state(plan, Some(1), 1.0);
    let mut visited = vec![state.current_index()];
    let mut wrapped_at = Vec::new();
    for _ in 0..20 {
        let step = planner_advance(&mut state);
        if step.finished {
            break;
        }
        if step.wrapped {
            wrapped_at.push(visited.len());
        }
        visited.push(step.to_index);
    }
    assert_eq!(visited, vec![1, 2, 3, 2, 1, 2, 3, 2]);
    assert_eq!(wrapped_at, vec![4]);
    assert_eq!(state.status, PlaybackStatus::Finished);
    assert_eq!(state.passes_done, 2);

    // Ping-pong reverse cycle loops as 3,2,1,2,3,...
    let plan = PlaybackPlan::build(&timeline, PlaybackMode::LoopTag, Some(&tid("ppr")), 3).unwrap();
    let mut state = start_state(plan, Some(3), 1.0);
    let mut visited = vec![state.current_index()];
    for _ in 0..5 {
        visited.push(planner_advance(&mut state).to_index);
    }
    assert_eq!(visited, vec![3, 2, 1, 2, 3, 2]);

    // Reverse tag with repeat=1 starting at frame 3: 3 -> 2 -> 1 -> 0 -> finished.
    let plan = PlaybackPlan::build(&timeline, PlaybackMode::Once, Some(&tid("rev")), 3).unwrap();
    let mut state = start_state(plan, Some(3), 1.0);
    let mut visited = vec![state.current_index()];
    loop {
        let step = planner_advance(&mut state);
        if step.finished {
            break;
        }
        visited.push(step.to_index);
    }
    assert_eq!(visited, vec![3, 2, 1, 0]);
    assert_eq!(state.status, PlaybackStatus::Finished);

    // Single-frame sequence: once finishes after one pass; loop wraps on itself.
    let single = timeline_with(&[100]);
    let plan = PlaybackPlan::build(&single, PlaybackMode::Loop, None, 0).unwrap();
    assert_eq!(plan.sequence, vec![0]);
    let mut state = start_state(plan, Some(0), 1.0);
    let step = planner_advance(&mut state);
    assert!(step.wrapped);
    assert_eq!(step.to_index, 0);
    assert!(!step.finished);
    let plan = PlaybackPlan::build(&single, PlaybackMode::Once, None, 0).unwrap();
    let mut state = start_state(plan, Some(0), 1.0);
    let step = planner_advance(&mut state);
    assert!(step.finished);
    assert_eq!(state.status, PlaybackStatus::Finished);

    // Simple state helper sanity.
    let plan = PlaybackPlan::build(&timeline, PlaybackMode::Once, None, 0).unwrap();
    let visited = state_indices(start_state(plan, None, 1.0), 10);
    assert_eq!(visited, vec![1, 2, 3, 4, 4]);
}

#[test]
fn select_tag_specificity_and_explicit_priority() {
    let timeline = Timeline {
        frames: timeline_with(&[100, 100, 100, 100, 100, 100]).frames,
        tags: vec![
            tag("big", 0, 4, TagDirection::Forward, 0),
            tag("smallA", 1, 2, TagDirection::Forward, 0),
            tag("smallB", 1, 2, TagDirection::Forward, 0),
            tag("tiny", 2, 2, TagDirection::Forward, 0),
        ],
    };
    // Most specific (smallest range) wins; ties pick the later tag.
    assert_eq!(select_tag(&timeline, None, 1).unwrap().id, tid("smallB"));
    assert_eq!(select_tag(&timeline, None, 2).unwrap().id, tid("tiny"));
    assert_eq!(select_tag(&timeline, None, 3).unwrap().id, tid("big"));
    assert!(select_tag(&timeline, None, 5).is_none());
    // Explicit tag always wins, even if less specific.
    assert_eq!(
        select_tag(&timeline, Some(&tid("big")), 2).unwrap().id,
        tid("big")
    );
    // Unknown explicit tag yields None from select_tag.
    assert!(select_tag(&timeline, Some(&tid("nope")), 2).is_none());
    // Earlier-start tie-break when range lengths are equal.
    let tie = Timeline {
        frames: timeline_with(&[100, 100, 100, 100, 100, 100]).frames,
        tags: vec![
            tag("laterStart", 2, 3, TagDirection::Forward, 0),
            tag("earlierStart", 1, 2, TagDirection::Forward, 0),
        ],
    };
    assert_eq!(select_tag(&tie, None, 2).unwrap().id, tid("earlierStart"));
}

#[test]
fn playback_session_virtual_clock_speed_pause_step_and_coalescing() {
    let timeline = timeline_with(&[100, 100, 100, 100]);
    let mut session =
        PlaybackSession::start(timeline.clone(), PlaybackMode::Loop, None, Some(0), 1.0, 1_000).unwrap();
    assert!(session.tick(&timeline, 1_000).is_empty());
    assert!(session.tick(&timeline, 1_050).is_empty());
    let events = session.tick(&timeline, 1_100);
    assert_eq!(frame_events(&events), vec![(1, "tick".to_string())]);
    assert_eq!(session.current_index(), 1);
    // 400 ms delta = 4 frames: index 1 -> 2 -> 3 -> 0 -> 1.
    let events = session.tick(&timeline, 1_500);
    assert_eq!(
        frame_events(&events)
            .into_iter()
            .map(|(index, _)| index)
            .collect::<Vec<_>>(),
        vec![2, 3, 0, 1]
    );
    assert_eq!(session.current_index(), 1);

    // Speed 2.0: 50 ms of real time advances one 100 ms frame.
    session.set_speed(2.0).unwrap();
    let events = session.tick(&timeline, 1_550);
    assert_eq!(frame_events(&events), vec![(2, "tick".to_string())]);
    assert_eq!(session.current_index(), 2);
    let err = session.set_speed(0.0).unwrap_err();
    assert_eq!(err.code, pixora_core::util::ErrorCode::ValueOutOfRange);
    let err = session.set_speed(f64::NAN).unwrap_err();
    assert_eq!(err.code, pixora_core::util::ErrorCode::ValueOutOfRange);

    // Pause freezes time; resume continues from the same frame.
    assert_eq!(
        session.pause(1_550)[0],
        PlaybackEvent::StateChanged {
            status: PlaybackStatus::Paused,
            reason: "pause".to_string()
        }
    );
    assert!(session.tick(&timeline, 5_000).is_empty());
    assert_eq!(session.current_index(), 2);
    let resumed = session.resume(5_000);
    assert_eq!(
        resumed[0],
        PlaybackEvent::StateChanged {
            status: PlaybackStatus::Playing,
            reason: "resume".to_string()
        }
    );
    let events = session.tick(&timeline, 5_050);
    assert_eq!(frame_events(&events), vec![(3, "tick".to_string())]);
    assert_eq!(session.current_index(), 3);

    // Step only while paused; steps respect tag range and move the active frame.
    let mut tag_timeline = timeline.clone();
    tag_timeline.tags = vec![tag("seg", 1, 2, TagDirection::Forward, 0)];
    session.pause(5_050);
    // Clamped to the end of tag "seg" (1..=2) first, then stepped to frame 1.
    let events = session.step(&tag_timeline, -1, Some(&tid("seg"))).unwrap();
    assert_eq!(frame_events(&events), vec![(1, "step".to_string())]);
    assert_eq!(session.current_index(), 1);
    let events = session.step(&tag_timeline, -1, Some(&tid("seg"))).unwrap();
    assert!(events.is_empty(), "clamped at tag start");
    assert_eq!(session.current_index(), 1);
    let events = session.step(&tag_timeline, 1, Some(&tid("seg"))).unwrap();
    assert_eq!(frame_events(&events), vec![(2, "step".to_string())]);
    assert_eq!(session.current_index(), 2);
    let events = session.step(&tag_timeline, 1, Some(&tid("seg"))).unwrap();
    assert!(events.is_empty(), "clamped at tag end");
    assert_eq!(session.current_index(), 2);
    let events = session.step(&tag_timeline, -1, Some(&tid("seg"))).unwrap();
    assert_eq!(frame_events(&events), vec![(1, "step".to_string())]);
    assert_eq!(session.current_index(), 1);
    let err = session.step(&tag_timeline, 1, Some(&tid("missing"))).unwrap_err();
    assert_eq!(err.code, pixora_core::util::ErrorCode::TagNotFound);
    session.resume(5_050);
    let err = session.step(&tag_timeline, 1, None).unwrap_err();
    assert_eq!(err.code, pixora_core::util::ErrorCode::Conflict);

    // Once finishes exactly after the last frame duration and stops advancing.
    let mut once =
        PlaybackSession::start(timeline.clone(), PlaybackMode::Once, None, Some(0), 1.0, 0).unwrap();
    let events = once.tick(&timeline, 400);
    let frames = frame_events(&events);
    assert_eq!(frames.iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![1, 2, 3]);
    assert_eq!(events.last(), Some(&PlaybackEvent::Finished));
    assert_eq!(once.state().status, PlaybackStatus::Finished);
    assert_eq!(once.current_index(), 3);
    assert!(once.tick(&timeline, 10_000).is_empty());

    // Catch-up coalescing: only `max_catchup_steps` frame events are emitted.
    let mut capped = PlaybackSession::start(timeline.clone(), PlaybackMode::Loop, None, Some(0), 1.0, 0)
        .unwrap()
        .with_max_catchup_steps(2);
    let events = capped.tick(&timeline, 1_100); // 11 steps: final index 3
    let frames = frame_events(&events);
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0].0, 1);
    assert_eq!(frames[1].0, 2);
    assert_eq!(frames[2], (3, "catch_up".to_string()));
    assert_eq!(capped.current_index(), 3);
    // 12 steps from 0 -> index 0 == last emitted? after fresh session: final 0.
    let mut capped2 = PlaybackSession::start(timeline.clone(), PlaybackMode::Loop, None, Some(0), 1.0, 0)
        .unwrap()
        .with_max_catchup_steps(2);
    let events = capped2.tick(&timeline, 800); // 8 steps: final index 0
    let frames = frame_events(&events);
    let _ = frames;

    // Mode switch while paused resets position/passes and keeps the frame.
    let mut tagged = timeline.clone();
    tagged.tags = vec![tag("ping", 1, 3, TagDirection::PingPong, 0)];
    let mut switcher =
        PlaybackSession::start(timeline.clone(), PlaybackMode::Loop, None, Some(2), 1.0, 0).unwrap();
    switcher.pause(0);
    let events = switcher
        .set_loop_mode(&tagged, PlaybackMode::LoopTag, Some(&tid("ping")))
        .unwrap();
    assert_eq!(
        events,
        vec![PlaybackEvent::StateChanged {
            status: PlaybackStatus::Paused,
            reason: "mode_changed".to_string()
        }]
    );
    assert_eq!(switcher.state().plan.mode, PlaybackMode::LoopTag);
    assert_eq!(switcher.state().plan.tag_id, Some(tid("ping")));
    assert_eq!(switcher.current_index(), 2);
    let err = switcher
        .set_loop_mode(&tagged, PlaybackMode::LoopTag, Some(&tid("nope")))
        .unwrap_err();
    assert_eq!(err.code, pixora_core::util::ErrorCode::TagNotFound);
}

#[test]
fn playback_session_timeline_sync_on_frame_changes_and_duration_edits() {
    let timeline = timeline_with(&[100, 100, 100]);
    let mut session =
        PlaybackSession::start(timeline.clone(), PlaybackMode::Loop, None, Some(1), 1.0, 0).unwrap();
    // Duration change of the current frame applies on the next tick.
    let mut edited = timeline.clone();
    edited.frames[1].duration_ms = 200;
    assert!(session.tick(&edited, 150).is_empty());
    let events = session.tick(&edited, 250);
    assert_eq!(frame_events(&events), vec![(2, "tick".to_string())]);

    // Removing the current frame (index 2) moves to the nearest valid frame.
    let mut shorter = edited.clone();
    shorter.frames.remove(2); // frames frm_0, frm_1
    let events = session.tick(&shorter, 250);
    assert!(events.iter().any(|event| matches!(
        event,
        PlaybackEvent::StateChanged { status: PlaybackStatus::Playing, reason } if reason == "timeline_changed"
    )));
    assert_eq!(session.current_index(), 1);
    assert_eq!(session.current_frame_id(), Some(&fid(1)));
    let frames = frame_events(&events);
    assert!(frames
        .iter()
        .any(|(index, reason)| *index == 1 && reason == "timeline_changed"));

    // Removing a tag while playing loop_tag falls back to the whole sprite.
    let mut tagged = timeline_with(&[100, 100, 100]);
    tagged.tags = vec![tag("a", 0, 1, TagDirection::Forward, 0)];
    let mut tagged_session =
        PlaybackSession::start(tagged.clone(), PlaybackMode::LoopTag, None, Some(0), 1.0, 0).unwrap();
    assert_eq!(tagged_session.state().plan.tag_id, Some(tid("a")));
    let untagged = timeline_with(&[100, 100, 100]);
    let events = tagged_session.tick(&untagged, 10);
    assert!(events.iter().any(|event| matches!(
        event,
        PlaybackEvent::StateChanged { reason, .. } if reason == "timeline_changed"
    )));
    assert_eq!(tagged_session.state().plan.tag_id, None);
    assert_eq!(tagged_session.state().plan.sequence, vec![0, 1, 2]);
    // The session continues looping across the whole sprite.
    let events = tagged_session.tick(&untagged, 110);
    assert_eq!(frame_events(&events)[0].0, 1);
}

#[test]
fn neighbor_frames_and_frame_navigator() {
    let timeline = Timeline {
        frames: timeline_with(&[100; 6]).frames,
        tags: vec![
            tag("big", 1, 5, TagDirection::Forward, 0),
            tag("small", 2, 3, TagDirection::Forward, 0),
        ],
    };
    // Linear clipping without tags.
    let linear = neighbor_frames(&timeline, 2, 2, 2, false, None);
    assert_eq!(
        linear,
        vec![
            pixora_core::animation::NeighborFrame {
                index: 0,
                is_previous: true,
                distance: 2
            },
            pixora_core::animation::NeighborFrame {
                index: 1,
                is_previous: true,
                distance: 1
            },
            pixora_core::animation::NeighborFrame {
                index: 4,
                is_previous: false,
                distance: 2
            },
            pixora_core::animation::NeighborFrame {
                index: 3,
                is_previous: false,
                distance: 1
            },
        ]
    );
    let edge = neighbor_frames(&timeline, 0, 2, 2, false, None);
    let previous: Vec<usize> = edge.iter().filter(|n| n.is_previous).map(|n| n.index).collect();
    let next: Vec<usize> = edge.iter().filter(|n| !n.is_previous).map(|n| n.index).collect();
    assert!(previous.is_empty());
    assert_eq!(next, vec![2, 1]);

    // Loop inside the most specific tag (small: 2..=3).
    let wrapped = neighbor_frames(&timeline, 2, 2, 2, true, None);
    let prev_wrapped: Vec<(usize, u32)> = wrapped
        .iter()
        .filter(|n| n.is_previous)
        .map(|n| (n.index, n.distance))
        .collect();
    let next_wrapped: Vec<(usize, u32)> = wrapped
        .iter()
        .filter(|n| !n.is_previous)
        .map(|n| (n.index, n.distance))
        .collect();
    assert_eq!(prev_wrapped, vec![(3, 1)]);
    assert_eq!(next_wrapped, vec![(3, 1)]);

    // Explicit tag "big" wraps within 1..=5.
    let big = neighbor_frames(&timeline, 5, 2, 2, true, Some(&tid("big")));
    let prev_big: Vec<usize> = big.iter().filter(|n| n.is_previous).map(|n| n.index).collect();
    let next_big: Vec<usize> = big.iter().filter(|n| !n.is_previous).map(|n| n.index).collect();
    assert_eq!(prev_big, vec![3, 4]);
    assert_eq!(next_big, vec![2, 1]);
    // loop_tag=false ignores the tag.
    let no_loop = neighbor_frames(&timeline, 5, 2, 2, false, Some(&tid("big")));
    assert_eq!(
        no_loop
            .iter()
            .filter(|n| !n.is_previous)
            .map(|n| n.index)
            .collect::<Vec<_>>(),
        Vec::<usize>::new()
    );
    assert_eq!(
        no_loop
            .iter()
            .filter(|n| n.is_previous)
            .map(|n| n.index)
            .collect::<Vec<_>>(),
        vec![3, 4]
    );

    // FrameNavigator basics.
    let nav = FrameNavigator::new(&timeline);
    assert_eq!(nav.first_index(), Some(0));
    assert_eq!(nav.last_index(), Some(5));
    assert_eq!(nav.first_id(), Some(&fid(0)));
    assert_eq!(nav.last_id(), Some(&fid(5)));
    assert_eq!(nav.next_index(5, false), Some(5));
    assert_eq!(nav.next_index(5, true), Some(0));
    assert_eq!(nav.prev_index(0, false), Some(0));
    assert_eq!(nav.prev_index(0, true), Some(5));
    assert_eq!(nav.goto_id(&fid(4)), Some(4));
    assert_eq!(nav.next_tag_boundary(&tid("big"), 5, 1), Some(1));
    assert_eq!(nav.next_tag_boundary(&tid("big"), 1, -1), Some(5));
    assert_eq!(nav.next_tag_boundary(&tid("big"), 3, 1), Some(4));
    assert_eq!(nav.next_tag_boundary(&tid("big"), 0, 1), None);
    assert_eq!(nav.first_in_tag(&tid("big")), Some(1));
    assert_eq!(nav.last_in_tag(&tid("big")), Some(5));
    assert_eq!(nav.first_in_tag(&tid("missing")), None);
}

#[test]
fn export_sequence_directions_repeat_warning_and_delays() {
    let mut timeline = timeline_with(&[100, 125, 33, 50]);
    timeline.tags = vec![
        tag("walk", 0, 3, TagDirection::PingPong, 2),
        tag("rev", 0, 2, TagDirection::Reverse, 0),
        tag("fwd", 0, 2, TagDirection::Forward, 3),
    ];

    let all = export_sequence(&timeline, &FrameSelection::All, false).unwrap();
    assert_eq!(all.frames.len(), 4);
    assert_eq!(
        all.frames.iter().map(|f| f.frame_index).collect::<Vec<_>>(),
        vec![0, 1, 2, 3]
    );
    assert_eq!(
        all.frames.iter().map(|f| f.delay_cs).collect::<Vec<_>>(),
        vec![10, 13, 3, 5]
    );
    assert!(all.warnings.contains(&"GIF_DELAY_ROUNDED".to_string()));
    assert_eq!(all.total_duration_ms, 308);

    // Ping-pong cycle avoiding duplicated boundary frames, once without repeat.
    let once = export_sequence(&timeline, &FrameSelection::Tag(tid("walk")), false).unwrap();
    assert_eq!(
        once.frames.iter().map(|f| f.frame_index).collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 2, 1]
    );
    assert_eq!(once.total_duration_ms, 100 + 125 + 33 + 50 + 33 + 125);
    // With use_tag_repeat=true and repeat=2: two full cycles.
    let twice = export_sequence(&timeline, &FrameSelection::Tag(tid("walk")), true).unwrap();
    assert_eq!(
        twice.frames.iter().map(|f| f.frame_index).collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 2, 1, 0, 1, 2, 3, 2, 1]
    );
    // repeat=3 forward: three passes.
    let fwd = export_sequence(&timeline, &FrameSelection::Tag(tid("fwd")), true).unwrap();
    assert_eq!(
        fwd.frames.iter().map(|f| f.frame_index).collect::<Vec<_>>(),
        vec![0, 1, 2, 0, 1, 2, 0, 1, 2]
    );
    // repeat=0 + use_tag_repeat => one pass + warning.
    let rev = export_sequence(&timeline, &FrameSelection::Tag(tid("rev")), true).unwrap();
    assert_eq!(
        rev.frames.iter().map(|f| f.frame_index).collect::<Vec<_>>(),
        vec![2, 1, 0]
    );
    assert!(rev.warnings.contains(&"TAG_REPEAT_ZERO_AS_ONE".to_string()));

    let explicit = export_sequence(&timeline, &FrameSelection::Indices(vec![2, 0]), false).unwrap();
    assert_eq!(
        explicit
            .frames
            .iter()
            .map(|f| f.frame_id.clone())
            .collect::<Vec<_>>(),
        vec![fid(2), fid(0)]
    );
    assert_eq!(explicit.total_duration_ms, 133);

    // Errors.
    let err = export_sequence(&timeline, &FrameSelection::Tag(tid("missing")), false).unwrap_err();
    assert_eq!(err.code, pixora_core::util::ErrorCode::TagNotFound);
    let err = export_sequence(&timeline, &FrameSelection::Indices(vec![9]), false).unwrap_err();
    assert_eq!(err.code, pixora_core::util::ErrorCode::FrameNotFound);
    let err = export_sequence(&timeline, &FrameSelection::Indices(Vec::new()), false).unwrap_err();
    assert_eq!(err.code, pixora_core::util::ErrorCode::InvalidArgument);

    // ExportSequence is plain data (compile-time shape check).
    let _: ExportSequence = all;
}
