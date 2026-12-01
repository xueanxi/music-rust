//! Player state machine rules from architecture.md §6.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::*;
use crate::message::{Command, PlaybackEvent};
use crate::model::{
    AudioEvent, PlaybackState, PlayerState, RepeatMode, SourceSpec, TrackId, TrackProblem,
};
use crate::test_support::FakeTransport;

fn spec() -> SourceSpec {
    SourceSpec {
        sample_rate: 44_100,
        channels: 2,
        duration: Some(Duration::from_secs(10)),
    }
}

struct Rig {
    player: PlayerCore,
    transport: FakeTransport,
}

impl Rig {
    fn new(ids: &[&str]) -> Self {
        Self::starting_at(ids, 0)
    }

    fn starting_at(ids: &[&str], start: usize) -> Self {
        let mut player = PlayerCore::new(72, false);
        for id in ids {
            player.register_track(TrackId((*id).to_string()), format!(r"C:\Music\{id}.mp3"));
        }
        let mut transport = FakeTransport::with_spec(spec());
        let events = player.apply(
            Command::SetQueue {
                items: ids.iter().map(|id| TrackId((*id).to_string())).collect(),
                start,
            },
            &mut transport,
        );
        assert!(!events.is_empty());
        Self { player, transport }
    }

    fn pump(&mut self, at: Instant) -> Vec<PlaybackEvent> {
        self.player.pump(at, &mut self.transport)
    }

    fn apply(&mut self, command: Command) -> Vec<PlaybackEvent> {
        self.player.apply(command, &mut self.transport)
    }
}

fn names(events: &[PlaybackEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            PlaybackEvent::TrackChanged { id, .. } => Some(id.0.clone()),
            _ => None,
        })
        .collect()
}

fn position_events(events: &[PlaybackEvent]) -> Vec<u64> {
    events
        .iter()
        .filter_map(|event| match event {
            PlaybackEvent::Position { position_ms, .. } => Some(*position_ms),
            _ => None,
        })
        .collect()
}

fn has_state(events: &[PlaybackEvent], state: PlaybackState) -> bool {
    events.contains(&PlaybackEvent::State(state))
}

#[test]
fn set_queue_opens_the_start_track_and_reports_playing() {
    let rig = Rig::new(&["a", "b"]);
    assert_eq!(rig.player.state(), PlaybackState::Playing);
    assert_eq!(rig.player.current_id().unwrap().0, "a");
    assert_eq!(rig.player.duration(), Some(Duration::from_secs(10)));
    assert_eq!(rig.transport.opens, vec![PathBuf::from(r"C:\Music\a.mp3")]);
    assert_eq!(rig.transport.gains, vec![crate::volume::volume_to_gain(72)]);
    assert_eq!(rig.player.queue().len(), 2);
    assert!(!rig.player.is_cancelled());
}

#[test]
fn set_queue_empty_stays_idle() {
    let mut player = PlayerCore::new(0, false);
    let mut transport = FakeTransport::new();
    let events = player.apply(
        Command::SetQueue {
            items: Vec::new(),
            start: 0,
        },
        &mut transport,
    );
    assert!(events.contains(&PlaybackEvent::QueueChanged {
        len: 0,
        current: None
    }));
    assert_eq!(player.state(), PlaybackState::Idle);
    assert_eq!(player.current_id(), None);
}

#[test]
fn play_pause_toggle_and_stop_transition_states() {
    let mut rig = Rig::new(&["a"]);
    rig.transport.position = Duration::from_millis(1_500);

    let paused = rig.apply(Command::Pause);
    assert!(has_state(&paused, PlaybackState::Paused));
    assert!(rig.transport.paused, "Pause must pause the transport");
    assert_eq!(rig.player.position(), Duration::from_millis(1_500));

    let resumed = rig.apply(Command::Toggle);
    assert!(has_state(&resumed, PlaybackState::Playing));
    assert!(!rig.transport.paused, "Play from Paused must resume");

    let paused_again = rig.apply(Command::Toggle);
    assert!(has_state(&paused_again, PlaybackState::Paused));
    assert!(rig.transport.paused);

    let stopped = rig.apply(Command::Stop);
    assert!(has_state(&stopped, PlaybackState::Idle));
    assert_eq!(rig.player.position(), Duration::ZERO);

    // Play from Idle opens the current track again (a track change, not a resume).
    let played = rig.apply(Command::Play);
    assert!(has_state(&played, PlaybackState::Playing));
    assert!(!rig.transport.paused);
    assert_eq!(rig.transport.opens.len(), 2);

    // Play while already playing is a no-op.
    assert!(rig.apply(Command::Play).is_empty());

    // Pause in a non-playing state is a no-op.
    rig.apply(Command::Stop);
    assert!(rig.apply(Command::Pause).is_empty());
}

#[test]
fn next_and_prev_follow_the_matrix() {
    let mut rig = Rig::new(&["a", "b", "c"]);
    assert_eq!(names(&rig.apply(Command::Next)), vec!["b"]);
    assert_eq!(names(&rig.apply(Command::Next)), vec!["c"]);
    assert_eq!(rig.player.state(), PlaybackState::Playing);

    // Last item with repeat Off stops.
    let stopped = rig.apply(Command::Next);
    assert!(has_state(&stopped, PlaybackState::Idle));
    assert_eq!(rig.player.position(), Duration::ZERO);

    // Restart at a: Prev at the first item seeks to zero.
    let mut rig = Rig::new(&["a", "b", "c"]);
    let first = rig.apply(Command::Prev);
    assert_eq!(position_events(&first), vec![0]);
    assert_eq!(rig.transport.seeks, vec![Duration::ZERO]);

    // Prev in the middle goes to the previous item.
    let mut rig = Rig::starting_at(&["a", "b", "c"], 2);
    assert_eq!(names(&rig.apply(Command::Prev)), vec!["b"]);

    // Prev after 3 s restarts the current track instead of moving.
    let mut rig = Rig::starting_at(&["a", "b", "c"], 1);
    rig.player.position = Duration::from_secs(4);
    let restarted = rig.apply(Command::Prev);
    assert_eq!(position_events(&restarted), vec![0]);
    assert_eq!(rig.player.current_id().unwrap().0, "b");
    assert_eq!(rig.transport.seeks.last(), Some(&Duration::ZERO));
}

#[test]
fn repeat_matrix_for_manual_next() {
    let mut all = Rig::starting_at(&["a", "b"], 1);
    all.apply(Command::SetRepeat(RepeatMode::All));
    assert_eq!(names(&all.apply(Command::Next)), vec!["a"]);

    let mut one = Rig::starting_at(&["a", "b"], 1);
    one.apply(Command::SetRepeat(RepeatMode::One));
    let stopped = one.apply(Command::Next);
    assert!(has_state(&stopped, PlaybackState::Idle), "One never wraps");

    let mut mid = Rig::new(&["a", "b"]);
    mid.apply(Command::SetRepeat(RepeatMode::One));
    assert_eq!(names(&mid.apply(Command::Next)), vec!["b"]);
}

#[test]
fn commands_set_repeat_and_shuffle() {
    let mut rig = Rig::new(&["a", "b", "c"]);
    rig.apply(Command::SetRepeat(RepeatMode::All));
    assert_eq!(rig.player.queue().repeat(), RepeatMode::All);
    rig.apply(Command::SetShuffle(true));
    assert!(rig.player.queue().shuffle());
    assert_eq!(rig.player.queue().bag().len(), 2);
    rig.apply(Command::SetShuffle(false));
    assert!(!rig.player.queue().shuffle());
}

#[test]
fn seek_updates_position_and_is_ignored_without_a_current_track() {
    let mut rig = Rig::new(&["a"]);
    let events = rig.apply(Command::Seek(Duration::from_secs(5)));
    assert_eq!(position_events(&events), vec![5_000]);
    assert_eq!(rig.player.position(), Duration::from_secs(5));

    rig.apply(Command::Pause);
    let paused_seek = rig.apply(Command::Seek(Duration::from_secs(2)));
    assert_eq!(position_events(&paused_seek), vec![2_000]);

    rig.apply(Command::Stop);
    assert!(rig.apply(Command::Seek(Duration::from_secs(1))).is_empty());

    let mut idle = PlayerCore::new(50, false);
    let mut transport = FakeTransport::new();
    assert!(idle
        .apply(Command::Seek(Duration::from_secs(1)), &mut transport)
        .is_empty());
}

#[test]
fn volume_and_mute_update_the_transport_gain() {
    let mut rig = Rig::new(&["a"]);
    let clamped = rig.apply(Command::SetVolume(150));
    assert_eq!(rig.player.volume(), 100);
    assert_eq!(rig.transport.gains.last().copied(), Some(1.0));
    assert_eq!(
        clamped,
        vec![PlaybackEvent::VolumeChanged {
            volume: 100,
            muted: false
        }]
    );

    let lowered = rig.apply(Command::SetVolume(50));
    assert_eq!(
        rig.transport.gains.last().copied(),
        Some(crate::volume::volume_to_gain(50))
    );
    assert_eq!(
        lowered,
        vec![PlaybackEvent::VolumeChanged {
            volume: 50,
            muted: false
        }]
    );

    let muted = rig.apply(Command::ToggleMute);
    assert!(rig.player.muted());
    assert_eq!(rig.transport.gains.last().copied(), Some(0.0));
    assert_eq!(rig.player.volume(), 50, "mute keeps the volume value");
    assert_eq!(
        muted,
        vec![PlaybackEvent::VolumeChanged {
            volume: 50,
            muted: true
        }]
    );

    let still_muted = rig.apply(Command::SetVolume(80));
    assert_eq!(rig.transport.gains.last().copied(), Some(0.0));
    assert_eq!(
        still_muted,
        vec![PlaybackEvent::VolumeChanged {
            volume: 80,
            muted: true
        }]
    );
    assert!(
        rig.apply(Command::SetVolume(80)).is_empty(),
        "an unchanged volume must not spam events"
    );
}

#[test]
fn shuffle_and_repeat_emit_a_mode_event() {
    // The backend caches `PlayerState` and only rebuilds it on queue/track
    // events, so without this event the two transport icons keep the old colour
    // until the next track change.
    let mut rig = Rig::new(&["a", "b"]);
    assert_eq!(
        rig.apply(Command::SetShuffle(true)),
        vec![PlaybackEvent::ModeChanged {
            repeat: RepeatMode::Off,
            shuffle: true
        }]
    );
    assert!(
        rig.apply(Command::SetShuffle(true)).is_empty(),
        "an unchanged shuffle must not spam events"
    );
    assert_eq!(
        rig.apply(Command::SetRepeat(RepeatMode::All)),
        vec![PlaybackEvent::ModeChanged {
            repeat: RepeatMode::All,
            shuffle: true
        }]
    );
    assert!(
        rig.apply(Command::SetRepeat(RepeatMode::All)).is_empty(),
        "an unchanged repeat must not spam events"
    );
    assert_eq!(rig.player.queue().repeat(), RepeatMode::All);
    assert!(rig.player.queue().shuffle());
}

#[test]
fn delete_track_releases_the_current_decoder_and_removes_only_that_id() {
    let mut rig = Rig::new(&["a", "b", "c"]);
    let id = TrackId("a".into());
    let events = rig.apply(Command::DeleteTrack { id: id.clone() });

    assert_eq!(
        rig.transport.closes, 1,
        "deleting the current track must close it"
    );
    assert!(has_state(&events, PlaybackState::Idle));
    assert!(events.contains(&PlaybackEvent::TrackDeleted { id: id.clone() }));
    assert!(events.contains(&PlaybackEvent::QueueChanged {
        len: 2,
        current: Some(0)
    }));
    assert_eq!(rig.player.queue().len(), 2);
    assert_eq!(rig.player.current_id().map(|id| id.0.as_str()), Some("b"));

    // The closed decoder is replaced when playback starts again.
    let resumed = rig.apply(Command::Play);
    assert!(has_state(&resumed, PlaybackState::Playing));
    assert_eq!(
        rig.transport
            .opens
            .last()
            .map(|path| path.to_string_lossy().into_owned()),
        Some(r"C:\Music\b.mp3".to_owned())
    );

    // A non-current entry disappears without disturbing playback or closing it.
    let closes_before = rig.transport.closes;
    let removed = rig.apply(Command::DeleteTrack {
        id: TrackId("c".into()),
    });
    assert_eq!(rig.transport.closes, closes_before);
    assert!(removed.contains(&PlaybackEvent::TrackDeleted {
        id: TrackId("c".into())
    }));
    assert_eq!(rig.player.current_id().map(|id| id.0.as_str()), Some("b"));

    // Removing the last item clears the queue and current id.
    let last = rig.apply(Command::DeleteTrack {
        id: TrackId("b".into()),
    });
    assert!(has_state(&last, PlaybackState::Idle));
    assert_eq!(rig.player.current_id(), None);
    assert!(rig.player.queue().is_empty());
    assert_eq!(rig.transport.closes, closes_before + 1);

    // Deleting an id that is not queued still acknowledges so the backend can
    // delete a library-only file.
    let orphan = rig.apply(Command::DeleteTrack {
        id: TrackId("z".into()),
    });
    assert_eq!(
        orphan,
        vec![PlaybackEvent::TrackDeleted {
            id: TrackId("z".into())
        }]
    );
}

#[test]
fn update_tags_closes_the_current_decoder_and_keeps_the_queue() {
    let mut rig = Rig::new(&["a", "b"]);
    let id = TrackId("a".into());
    let tags = ("新标题".to_owned(), "新艺术家".to_owned());
    let events = rig.apply(Command::UpdateTrackTags {
        id: id.clone(),
        title: tags.0.clone(),
        artist: tags.1.clone(),
    });

    assert_eq!(
        rig.transport.closes, 1,
        "the current file must be closed before its tag is rewritten"
    );
    assert!(has_state(&events, PlaybackState::Idle));
    assert_eq!(rig.player.state(), PlaybackState::Idle);
    assert_eq!(
        events,
        vec![
            PlaybackEvent::State(PlaybackState::Idle),
            PlaybackEvent::TrackTagsReady {
                id: id.clone(),
                title: tags.0,
                artist: tags.1,
            },
        ]
    );
    // Editing is not deleting: the queue and current id must survive so Play
    // can reopen the same track immediately.
    assert_eq!(rig.player.queue().len(), 2);
    assert_eq!(rig.player.current_id(), Some(&id));

    let resumed = rig.apply(Command::Play);
    assert!(has_state(&resumed, PlaybackState::Playing));
}

#[test]
fn update_tags_for_a_non_current_track_does_not_touch_the_decoder() {
    let mut rig = Rig::new(&["a", "b"]);
    let events = rig.apply(Command::UpdateTrackTags {
        id: TrackId("b".into()),
        title: "新标题".to_owned(),
        artist: "新艺术家".to_owned(),
    });

    assert_eq!(rig.transport.closes, 0);
    assert_eq!(rig.player.state(), PlaybackState::Playing);
    assert_eq!(
        events,
        vec![PlaybackEvent::TrackTagsReady {
            id: TrackId("b".into()),
            title: "新标题".to_owned(),
            artist: "新艺术家".to_owned(),
        }]
    );
}

#[test]
fn queue_move_and_remove_keep_the_current_item_and_emit_queue_changes() {
    let mut rig = Rig::new(&["a", "b", "c"]);
    let moved = rig.apply(Command::QueueMove { from: 0, to: 2 });
    assert!(moved.contains(&PlaybackEvent::QueueChanged {
        len: 3,
        current: Some(2)
    }));
    assert_eq!(rig.player.current_id().unwrap().0, "a");

    // Removing the current track while playing starts the new current track.
    let removed = rig.apply(Command::QueueRemove { index: 2 });
    assert!(removed.contains(&PlaybackEvent::QueueChanged {
        len: 2,
        current: Some(1)
    }));
    assert_eq!(names(&removed), vec!["c"]);
    assert_eq!(rig.player.current_id().unwrap().0, "c");

    // Invalid move/removal is a no-op.
    assert!(rig.apply(Command::QueueMove { from: 0, to: 99 }).is_empty());
    assert!(rig.apply(Command::QueueRemove { index: 99 }).is_empty());

    // Removing a track before the current one keeps the same id (early return).
    let mut rig = Rig::starting_at(&["a", "b", "c"], 1);
    rig.apply(Command::QueueRemove { index: 0 });
    assert_eq!(rig.player.current_id().unwrap().0, "b");

    // Removing the current track while paused drops to Idle.
    rig.apply(Command::Pause);
    let paused_remove = rig.apply(Command::QueueRemove { index: 0 });
    assert!(has_state(&paused_remove, PlaybackState::Idle));

    // Removing the last item empties the queue; the state was already Idle.
    rig.apply(Command::QueueRemove { index: 0 });
    assert_eq!(rig.player.state(), PlaybackState::Idle);
    assert_eq!(rig.player.current_id(), None);
}

#[test]
fn non_player_commands_are_ignored() {
    let mut rig = Rig::new(&["a"]);
    for command in [
        Command::ImportFolders(Vec::new()),
        Command::RemoveFolder(crate::model::FolderId("x".into())),
        Command::RescanAll,
        Command::CleanMissing,
    ] {
        assert!(rig.apply(command).is_empty());
    }
}

#[test]
fn pump_submits_chunks_and_retries_a_rejected_chunk() {
    let mut rig = Rig::new(&["a"]);
    rig.transport.push_chunk_of(16);
    rig.transport.reject_next_submits(1);
    let at = Instant::now();

    let first = rig.pump(at);
    assert!(rig.transport.submitted.is_empty());
    assert_eq!(rig.transport.rejected.len(), 1);
    assert!(!first.is_empty());

    rig.pump(at + Duration::from_millis(50));
    assert_eq!(
        rig.transport.submitted.len(),
        1,
        "pending chunk was retried"
    );

    rig.transport.push_chunk_of(16);
    rig.pump(at + Duration::from_millis(100));
    assert_eq!(rig.transport.submitted.len(), 2);
}

#[test]
fn pump_position_is_throttled_to_200ms() {
    let mut rig = Rig::new(&["a"]);
    for _ in 0..4 {
        rig.transport.push_chunk_of(4);
    }
    let at = Instant::now();
    assert_eq!(position_events(&rig.pump(at)), vec![0]);
    assert!(position_events(&rig.pump(at + Duration::from_millis(100))).is_empty());
    assert_eq!(
        position_events(&rig.pump(at + Duration::from_millis(200))),
        vec![0]
    );
    assert!(
        position_events(&rig.pump(at + Duration::from_millis(50))).is_empty(),
        "a backwards clock must not force a position"
    );
}

#[test]
fn eof_repeat_one_seeks_to_zero_and_keeps_playing() {
    let mut rig = Rig::new(&["a"]);
    rig.apply(Command::SetRepeat(RepeatMode::One));
    rig.transport.push_eof();
    let events = rig.pump(Instant::now());
    assert_eq!(rig.transport.seeks, vec![Duration::ZERO]);
    assert_eq!(names(&events), Vec::<String>::new());
    assert_eq!(rig.player.state(), PlaybackState::Playing);
    assert_eq!(rig.player.position(), Duration::ZERO);
    assert!(!position_events(&events).is_empty());
    assert!(position_events(&events)
        .iter()
        .all(|position| *position == 0));
}

#[test]
fn eof_repeat_all_advances_and_wraps() {
    let mut rig = Rig::new(&["a", "b"]);
    rig.apply(Command::SetRepeat(RepeatMode::All));
    rig.transport.push_eof();
    let advanced = rig.pump(Instant::now());
    assert_eq!(names(&advanced), vec!["b"]);
    assert_eq!(rig.player.state(), PlaybackState::Playing);

    rig.transport.push_eof();
    let wrapped = rig.pump(Instant::now());
    assert_eq!(names(&wrapped), vec!["a"]);
}

#[test]
fn eof_repeat_off_at_the_last_item_goes_idle() {
    let mut rig = Rig::new(&["a"]);
    rig.transport.push_eof();
    let events = rig.pump(Instant::now());
    assert!(has_state(&events, PlaybackState::Idle));
    assert_eq!(rig.player.state(), PlaybackState::Idle);
    assert_eq!(rig.player.position(), Duration::ZERO);
}

#[test]
fn decode_failure_skips_to_the_next_track() {
    let mut rig = Rig::new(&["a", "b"]);
    rig.transport
        .push_decode_error(crate::error::DecodeError::Corrupt("bad".into()));
    let events = rig.pump(Instant::now());
    assert!(events.contains(&PlaybackEvent::TrackFailed {
        id: TrackId("a".into()),
        problem: TrackProblem::DecodeFailed
    }));
    assert_eq!(names(&events), vec!["b"]);
    assert_eq!(rig.player.state(), PlaybackState::Playing);
}

#[test]
fn three_consecutive_failures_stop_with_error() {
    let ids = ["a", "b", "c"];
    let mut player = PlayerCore::new(50, false);
    let mut transport = FakeTransport::new();
    for _ in 0..3 {
        transport.push_open_error(crate::error::DecodeError::Corrupt("bad".into()));
    }
    let events = player.apply(
        Command::SetQueue {
            items: ids.iter().map(|id| TrackId((*id).to_string())).collect(),
            start: 0,
        },
        &mut transport,
    );
    assert_eq!(player.state(), PlaybackState::Error);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, PlaybackEvent::TrackFailed { .. }))
            .count(),
        3
    );

    // Pump is silent in Error.
    assert!(player.pump(Instant::now(), &mut transport).is_empty());
    assert!(transport.submitted.is_empty());
}

#[test]
fn one_open_failure_then_success_resets_the_streak() {
    let mut player = PlayerCore::new(50, false);
    let mut transport = FakeTransport::with_spec(spec());
    player.register_track(TrackId("a".into()), r"C:\Music\a.mp3");
    player.register_track(TrackId("b".into()), r"C:\Music\b.mp3");
    transport.push_open_error(crate::error::DecodeError::Corrupt("bad".into()));
    let events = player.apply(
        Command::SetQueue {
            items: vec![TrackId("a".into()), TrackId("b".into())],
            start: 0,
        },
        &mut transport,
    );
    assert_eq!(player.state(), PlaybackState::Playing);
    assert_eq!(player.current_id().unwrap().0, "b");
    assert_eq!(names(&events), vec!["b"]);
}

#[test]
fn single_open_failure_on_the_last_track_goes_idle() {
    let mut player = PlayerCore::new(50, false);
    let mut transport = FakeTransport::new();
    player.register_track(TrackId("a".into()), r"C:\Music\a.mp3");
    transport.push_open_error(crate::error::DecodeError::Corrupt("bad".into()));
    let events = player.apply(
        Command::SetQueue {
            items: vec![TrackId("a".into())],
            start: 0,
        },
        &mut transport,
    );
    assert!(has_state(&events, PlaybackState::Idle));
    assert_eq!(player.state(), PlaybackState::Idle);
}

#[test]
fn play_after_error_retries_the_current_track() {
    let mut player = PlayerCore::new(50, false);
    let mut transport = FakeTransport::with_spec(spec());
    player.register_track(TrackId("a".into()), r"C:\Music\a.mp3");
    player.register_track(TrackId("b".into()), r"C:\Music\b.mp3");
    player.register_track(TrackId("c".into()), r"C:\Music\c.mp3");
    for _ in 0..3 {
        transport.push_open_error(crate::error::DecodeError::Corrupt("bad".into()));
    }
    player.apply(
        Command::SetQueue {
            items: vec![
                TrackId("a".into()),
                TrackId("b".into()),
                TrackId("c".into()),
            ],
            start: 0,
        },
        &mut transport,
    );
    assert_eq!(player.state(), PlaybackState::Error);
    let events = player.apply(Command::Play, &mut transport);
    assert!(has_state(&events, PlaybackState::Playing));
}

#[test]
fn seek_failure_is_a_track_failure() {
    let mut rig = Rig::new(&["a", "b"]);
    rig.transport.fail_seek = true;
    let events = rig.apply(Command::Seek(Duration::from_secs(1)));
    assert!(events.contains(&PlaybackEvent::TrackFailed {
        id: TrackId("a".into()),
        problem: TrackProblem::DecodeFailed
    }));
    assert_eq!(names(&events), vec!["b"]);
}

#[test]
fn eof_repeat_one_seek_failure_is_a_track_failure() {
    let mut rig = Rig::new(&["a", "b"]);
    rig.apply(Command::SetRepeat(RepeatMode::One));
    rig.transport.fail_seek = true;
    rig.transport.push_eof();
    let events = rig.pump(Instant::now());
    assert!(events.contains(&PlaybackEvent::TrackFailed {
        id: TrackId("a".into()),
        problem: TrackProblem::DecodeFailed
    }));
    assert_eq!(names(&events), vec!["b"]);
}

#[test]
fn audio_events_are_forwarded_and_invalidation_pauses() {
    let mut rig = Rig::new(&["a"]);
    rig.transport.push_event(AudioEvent::Underrun);
    rig.transport.push_event(AudioEvent::DeviceChanged {
        sample_rate: 48_000,
    });
    rig.transport.push_event(AudioEvent::Closed);
    rig.transport.push_event(AudioEvent::DeviceInvalidated);
    let events = rig.pump(Instant::now());
    assert!(has_state(&events, PlaybackState::Paused));
    assert_eq!(rig.player.state(), PlaybackState::Paused);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, PlaybackEvent::Audio(_)))
            .count(),
        4
    );

    // A paused pump only drains events; it never submits.
    rig.transport.push_chunk_of(8);
    assert!(rig.pump(Instant::now()).is_empty());
    assert!(rig.transport.submitted.is_empty());
}

#[test]
fn submit_device_invalidation_pauses_and_other_errors_stop() {
    let mut rig = Rig::new(&["a"]);
    rig.transport.push_chunk_of(8);
    rig.transport
        .fail_next_submit(crate::error::AudioError::DeviceInvalidated);
    let events = rig.pump(Instant::now());
    assert!(has_state(&events, PlaybackState::Paused));
    assert!(events.contains(&PlaybackEvent::Audio(AudioEvent::DeviceInvalidated)));

    let mut rig = Rig::new(&["a"]);
    rig.transport.push_chunk_of(8);
    rig.transport
        .fail_next_submit(crate::error::AudioError::Other("boom".into()));
    let events = rig.pump(Instant::now());
    assert!(has_state(&events, PlaybackState::Error));
    assert_eq!(rig.player.state(), PlaybackState::Error);
}

#[test]
fn shutdown_flushes_and_makes_pump_return_immediately() {
    let mut rig = Rig::new(&["a"]);
    rig.transport.push_chunk_of(8);
    let flushes = rig.transport.flushes;
    let events = rig.apply(Command::Shutdown);
    assert!(has_state(&events, PlaybackState::Idle));
    assert!(rig.player.is_cancelled());
    assert_eq!(rig.transport.flushes, flushes + 1);
    assert!(rig.pump(Instant::now()).is_empty());
    assert!(rig.transport.submitted.is_empty());

    // Every later command is ignored.
    assert!(rig.apply(Command::Play).is_empty());
    assert_eq!(rig.transport.opens.len(), 1);
}

#[test]
fn restore_rebuilds_state_without_playing() {
    let mut player = PlayerCore::new(0, false);
    let state = PlayerState {
        queue: vec![TrackId("a".into()), TrackId("b".into())],
        current: Some(1),
        repeat: RepeatMode::All,
        shuffle: true,
        volume: 150,
        muted: true,
        position_ms: 9_000,
    };
    player.restore(&state);
    assert_eq!(player.state(), PlaybackState::Idle);
    assert_eq!(player.current_id().unwrap().0, "b");
    assert_eq!(player.volume(), 100);
    assert!(player.muted());
    assert_eq!(player.position(), Duration::ZERO);
    assert_eq!(player.queue().repeat(), RepeatMode::All);
    assert!(player.queue().shuffle());

    let mut transport = FakeTransport::with_spec(spec());
    player.apply(Command::Play, &mut transport);
    assert_eq!(transport.opens, vec![PathBuf::from("b")]);
    assert_eq!(transport.gains, vec![0.0]);
}

#[test]
fn register_library_supplies_original_paths() {
    use crate::library::Library;
    use crate::model::{Folder, FolderId, Track};

    let mut library = Library::new();
    library.folders.push(Folder {
        id: FolderId(r"c:\music".into()),
        path: r"C:\Music".into(),
        unavailable: false,
    });
    library.tracks.insert(
        TrackId(r"c:\music\a.mp3".into()),
        Track {
            id: TrackId(r"c:\music\a.mp3".into()),
            path: r"C:\Music\A.mp3".into(),
            title: "A".into(),
            artist: String::new(),
            album: String::new(),
            duration_ms: None,
            size_bytes: None,
            problem: None,
            added_seq: 0,
        },
    );
    let mut player = PlayerCore::new(50, false);
    player.register_library(&library);
    let mut transport = FakeTransport::new();
    player.apply(
        Command::SetQueue {
            items: vec![TrackId(r"c:\music\a.mp3".into())],
            start: 0,
        },
        &mut transport,
    );
    assert_eq!(transport.opens, vec![PathBuf::from(r"C:\Music\A.mp3")]);
}

#[test]
fn missing_path_registration_falls_back_to_the_id() {
    let mut player = PlayerCore::new(50, false);
    let mut transport = FakeTransport::new();
    player.apply(
        Command::SetQueue {
            items: vec![TrackId("a".into())],
            start: 0,
        },
        &mut transport,
    );
    assert_eq!(transport.opens, vec![PathBuf::from("a")]);
}

#[test]
fn private_failure_paths_are_idle_safe() {
    let mut player = PlayerCore::new(50, false);
    let mut transport = FakeTransport::new();
    let mut events = Vec::new();
    player.fail_current(&mut transport, &mut events);
    assert_eq!(player.state(), PlaybackState::Idle);
    assert!(events.is_empty());

    player.enter_idle(&mut events);
    assert_eq!(player.current_id(), None);
}

#[test]
fn unknown_duration_is_reported_as_none() {
    let mut player = PlayerCore::new(50, false);
    let mut transport = FakeTransport::new();
    transport.open_spec = Some(SourceSpec {
        sample_rate: 44_100,
        channels: 2,
        duration: None,
    });
    player.apply(
        Command::SetQueue {
            items: vec![TrackId("a".into())],
            start: 0,
        },
        &mut transport,
    );
    assert_eq!(player.duration(), None);
    transport.push_chunk_of(4);
    assert!(player
        .pump(Instant::now(), &mut transport)
        .iter()
        .any(|event| matches!(
            event,
            PlaybackEvent::Position {
                duration_ms: None,
                ..
            }
        )));
}

#[test]
fn repeated_decode_failures_reach_error_and_then_idle() {
    let mut rig = Rig::new(&["a"]);
    let mut events = Vec::new();
    for _ in 0..3 {
        rig.player.fail_current(&mut rig.transport, &mut events);
    }
    assert_eq!(rig.player.state(), PlaybackState::Error);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, PlaybackEvent::TrackFailed { .. }))
            .count(),
        3
    );
}
