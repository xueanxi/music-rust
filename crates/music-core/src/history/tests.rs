//! Table-driven tests for the recency list (`docs/decisions.md` P22).

use super::*;

fn id(name: &str) -> TrackId {
    TrackId(name.to_owned())
}

fn ids(names: &[&str]) -> Vec<TrackId> {
    names.iter().map(|name| id(name)).collect()
}

fn names(history: &History) -> Vec<&str> {
    history.ids().iter().map(|id| id.0.as_str()).collect()
}

#[test]
fn new_is_empty() {
    let history = History::new();
    assert!(history.is_empty());
    assert_eq!(history.len(), 0);
    assert!(history.ids().is_empty());
}

#[test]
fn recording_keeps_the_newest_first() {
    let mut history = History::new();
    history.record(id("a"));
    history.record(id("b"));
    history.record(id("c"));
    assert_eq!(names(&history), ["c", "b", "a"]);
    assert_eq!(history.len(), 3);
    assert!(!history.is_empty());
}

#[test]
fn replaying_a_track_moves_it_to_the_front_without_duplicating() {
    let mut history = History::from_ids(ids(&["c", "b", "a"]));
    history.record(id("a"));
    assert_eq!(names(&history), ["a", "c", "b"]);
    assert_eq!(history.len(), 3);
}

#[test]
fn the_cap_evicts_the_oldest_silently() {
    let mut history = History::new();
    for index in 0..=HISTORY_CAP {
        history.record(id(&format!("t{index:03}")));
    }
    assert_eq!(history.len(), HISTORY_CAP);
    // The first recorded id is the one that fell off.
    assert_eq!(history.ids().first(), Some(&id("t200")));
    assert!(!history.ids().contains(&id("t000")));
}

#[test]
fn one_track_recorded_forever_stays_a_single_row() {
    let mut history = History::new();
    for _ in 0..(HISTORY_CAP * 2) {
        history.record(id("same"));
    }
    assert_eq!(names(&history), ["same"]);
}

#[test]
fn from_ids_drops_duplicates_keeping_the_newest_position() {
    let history = History::from_ids(ids(&["a", "b", "a", "c", "b"]));
    assert_eq!(names(&history), ["a", "b", "c"]);
}

#[test]
fn from_ids_truncates_past_the_cap() {
    let persisted: Vec<TrackId> = (0..(HISTORY_CAP + 50))
        .map(|index| id(&format!("t{index:03}")))
        .collect();
    let history = History::from_ids(persisted);
    assert_eq!(history.len(), HISTORY_CAP);
    assert_eq!(history.ids().first(), Some(&id("t000")));
    assert_eq!(history.ids().last(), Some(&id("t199")));
}

#[test]
fn from_ids_of_an_empty_list_is_empty() {
    assert!(History::from_ids(Vec::new()).is_empty());
}

#[test]
fn retain_keeps_order_and_drops_rejected_ids() {
    let mut history = History::from_ids(ids(&["c", "b", "a", "d"]));
    history.retain(|id| id.0 != "b" && id.0 != "d");
    assert_eq!(names(&history), ["c", "a"]);
}

#[test]
fn retain_can_empty_the_list_and_recording_starts_again() {
    let mut history = History::from_ids(ids(&["b", "a"]));
    history.retain(|_| false);
    assert!(history.is_empty());
    history.record(id("z"));
    assert_eq!(names(&history), ["z"]);
}
