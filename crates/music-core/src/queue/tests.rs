//! Queue rules from architecture.md §4.3 and the §6.2 matrix.

use proptest::prelude::*;

use super::*;
use crate::model::{RepeatMode, TrackId};

fn ids(values: &[&str]) -> Vec<TrackId> {
    values.iter().map(|id| TrackId(id.to_string())).collect()
}

fn name_list(queue: &Queue) -> Vec<String> {
    queue.items().iter().map(|id| id.0.clone()).collect()
}

fn assert_invariants(queue: &Queue) {
    assert!(
        queue.current.is_none_or(|index| index < queue.items.len()),
        "current index out of bounds: {:?} / {}",
        queue.current,
        queue.items.len()
    );
    let mut unique = std::collections::HashSet::new();
    for id in &queue.items {
        assert!(unique.insert(id.clone()), "duplicate item {id:?}");
    }
    for id in queue.bag.iter().chain(queue.played.iter()) {
        assert!(
            unique.contains(id),
            "bag/played id missing from items: {id:?}"
        );
    }
    assert!(
        queue.bag.iter().all(|id| !queue.played.contains(id)),
        "bag and played overlap"
    );
    let bag_unique: std::collections::HashSet<_> = queue.bag.iter().collect();
    assert_eq!(bag_unique.len(), queue.bag.len(), "duplicate id in bag");
}

#[test]
fn set_items_dedups_and_clamps_start() {
    let mut queue = Queue::new();
    queue.set_items(ids(&["a", "b", "a", "c"]), 99);
    assert_eq!(name_list(&queue), vec!["a", "b", "c"]);
    assert_eq!(queue.current_index(), Some(2));

    queue.set_items(Vec::new(), 0);
    assert!(queue.is_empty());
    assert_eq!(queue.current_index(), None);
    assert_eq!(queue.current_id(), None);
    assert!(queue.next().is_none());
    assert!(queue.prev().is_none());
    assert_invariants(&queue);
}

#[test]
fn from_state_restores_and_sanitizes() {
    let queue = Queue::from_state(ids(&["a", "b"]), Some(9), RepeatMode::All, false);
    assert_eq!(queue.current_index(), Some(0));
    assert_eq!(queue.repeat(), RepeatMode::All);
    assert!(!queue.shuffle());

    let empty = Queue::from_state(Vec::new(), Some(3), RepeatMode::Off, false);
    assert_eq!(empty.current_index(), None);
    assert_eq!(empty.len(), 0);

    let none = Queue::from_state(ids(&["a", "b"]), None, RepeatMode::Off, false);
    assert_eq!(none.current_index(), None);
    assert!(!none.is_empty());

    let shuffled = Queue::from_state(ids(&["a", "b", "c"]), Some(1), RepeatMode::All, true);
    assert!(shuffled.shuffle());
    assert_eq!(shuffled.played().len(), 1);
    assert_eq!(shuffled.bag().len(), 2);
    assert_invariants(&shuffled);
}

#[test]
fn with_seed_is_deterministic() {
    let mut first = Queue::with_seed(7);
    let mut second = Queue::with_seed(7);
    first.set_items(ids(&["a", "b", "c", "d"]), 0);
    second.set_items(ids(&["a", "b", "c", "d"]), 0);
    first.set_shuffle(true);
    second.set_shuffle(true);
    assert_eq!(first.bag(), second.bag());
}

#[test]
fn push_moves_duplicates_to_the_end_and_follows_current() {
    let mut queue = Queue::new();
    queue.set_items(ids(&["a", "b", "c"]), 1);
    queue.push(TrackId("a".into()));
    assert_eq!(name_list(&queue), vec!["b", "c", "a"]);
    assert_eq!(queue.current_id().unwrap().0, "b", "current follows its id");
    assert_eq!(queue.len(), 3);

    queue.push(TrackId("d".into()));
    assert_eq!(name_list(&queue), vec!["b", "c", "a", "d"]);
    assert_eq!(queue.current_id().unwrap().0, "b");
    assert_invariants(&queue);
}

#[test]
fn remove_adjusts_current_and_cleans_bag() {
    let mut queue = Queue::new();
    queue.set_items(ids(&["a", "b", "c"]), 2);
    assert!(queue.remove(9).is_none());
    assert_eq!(queue.remove(0).unwrap().0, "a");
    assert_eq!(queue.current_index(), Some(1));
    assert_eq!(queue.current_id().unwrap().0, "c");

    let removed = queue.remove(1).unwrap();
    assert_eq!(removed.0, "c");
    assert_eq!(
        queue.current_index(),
        Some(0),
        "removing the last current clamps to the new last"
    );
    assert_eq!(queue.current_id().unwrap().0, "b");

    queue.remove(0);
    assert!(queue.is_empty());
    assert_eq!(queue.current_index(), None);
    assert_invariants(&queue);
}

#[test]
fn remove_current_in_shuffle_does_not_replay_the_new_current() {
    let mut queue = Queue::with_seed(3);
    queue.set_repeat(RepeatMode::All);
    queue.set_shuffle(true);
    queue.set_items(ids(&["a", "b", "c", "d"]), 0);
    let next = queue.next().unwrap();
    queue.next();
    let current = queue.current_index().unwrap();
    queue.remove(current);
    let new_current = queue.current_id().cloned().unwrap();
    let _ = next;
    assert!(queue.played().contains(&new_current));
    assert!(!queue.bag().contains(&new_current));
    assert_invariants(&queue);
}

#[test]
fn move_item_bounds_and_current_identity() {
    let mut queue = Queue::new();
    queue.set_items(ids(&["a", "b", "c"]), 0);
    assert!(!queue.move_item(0, 3));
    assert!(!queue.move_item(3, 0));
    assert!(!queue.move_item(1, 1));
    assert!(queue.move_item(0, 2));
    assert_eq!(name_list(&queue), vec!["b", "c", "a"]);
    assert_eq!(
        queue.current_id().unwrap().0,
        "a",
        "P6: current follows TrackId"
    );
    assert_invariants(&queue);
}

#[test]
fn next_matrix_without_shuffle() {
    let cases = [
        (RepeatMode::Off, 0, Some("b")),
        (RepeatMode::Off, 1, Some("c")),
        (RepeatMode::Off, 2, None),
        (RepeatMode::All, 0, Some("b")),
        (RepeatMode::All, 2, Some("a")),
        (RepeatMode::One, 0, Some("b")),
        (RepeatMode::One, 2, None),
    ];
    for (repeat, start, expected) in cases {
        let mut queue = Queue::new();
        queue.set_repeat(repeat);
        queue.set_items(ids(&["a", "b", "c"]), start);
        let got = queue.next().map(|id| id.0);
        assert_eq!(
            got.as_deref(),
            expected,
            "next: repeat={repeat:?} start={start}"
        );
        assert_invariants(&queue);
    }
}

#[test]
fn prev_matrix_ignores_repeat_and_stops_at_the_first() {
    let cases = [
        (RepeatMode::Off, 0, None),
        (RepeatMode::Off, 1, Some("a")),
        (RepeatMode::Off, 2, Some("b")),
        (RepeatMode::All, 0, None),
        (RepeatMode::One, 0, None),
        (RepeatMode::All, 2, Some("b")),
    ];
    for (repeat, start, expected) in cases {
        let mut queue = Queue::new();
        queue.set_repeat(repeat);
        queue.set_items(ids(&["a", "b", "c"]), start);
        let got = queue.prev().map(|id| id.0);
        assert_eq!(
            got.as_deref(),
            expected,
            "prev: repeat={repeat:?} start={start}"
        );
        assert_invariants(&queue);
    }
}

#[test]
fn on_eof_matrix_without_shuffle() {
    let cases = [
        (RepeatMode::One, 0, EofAction::RepeatCurrent),
        (RepeatMode::One, 2, EofAction::RepeatCurrent),
        (RepeatMode::Off, 0, EofAction::Advance),
        (RepeatMode::Off, 1, EofAction::Advance),
        (RepeatMode::Off, 2, EofAction::Stop),
        (RepeatMode::All, 2, EofAction::Advance),
        (RepeatMode::All, 1, EofAction::Advance),
    ];
    for (repeat, start, expected) in cases {
        let mut queue = Queue::new();
        queue.set_repeat(repeat);
        queue.set_items(ids(&["a", "b", "c"]), start);
        assert_eq!(
            queue.on_eof(),
            expected,
            "eof: repeat={repeat:?} start={start}"
        );
        assert_invariants(&queue);
    }

    let mut empty = Queue::new();
    assert_eq!(empty.on_eof(), EofAction::Stop);

    let mut no_current = Queue::from_state(ids(&["a"]), None, RepeatMode::Off, false);
    assert_eq!(no_current.on_eof(), EofAction::Stop);
}

#[test]
fn shuffle_next_plays_every_item_once_then_stops() {
    let mut queue = Queue::with_seed(11);
    queue.set_repeat(RepeatMode::Off);
    queue.set_shuffle(true);
    queue.set_items(ids(&["a", "b", "c", "d"]), 0);
    assert_eq!(queue.bag().len(), 3, "the starting item is already played");

    let mut seen = vec!["a".to_string()];
    for _ in 0..3 {
        let id = queue.next().unwrap();
        assert!(!seen.contains(&id.0), "shuffle repeated {id:?}");
        seen.push(id.0);
        assert_invariants(&queue);
    }
    assert_eq!(queue.bag().len(), 0);
    assert_eq!(queue.played().len(), 4);
    assert!(queue.next().is_none(), "repeat Off stops after one round");
}

#[test]
fn shuffle_eof_repeat_all_starts_a_new_round() {
    let mut queue = Queue::with_seed(5);
    queue.set_repeat(RepeatMode::All);
    queue.set_shuffle(true);
    queue.set_items(ids(&["a", "b"]), 0);

    assert_eq!(queue.on_eof(), EofAction::Advance);
    assert_eq!(queue.current_index(), Some(1));
    assert_invariants(&queue);

    assert_eq!(queue.on_eof(), EofAction::Advance);
    assert_invariants(&queue);

    assert_eq!(queue.on_eof(), EofAction::Advance);
    assert_invariants(&queue);
}

#[test]
fn shuffle_on_eof_off_stops_and_one_repeats() {
    let mut off = Queue::with_seed(5);
    off.set_shuffle(true);
    off.set_items(ids(&["a", "b"]), 0);
    assert_eq!(off.on_eof(), EofAction::Advance);
    assert_eq!(off.on_eof(), EofAction::Stop);

    let mut one = Queue::with_seed(5);
    one.set_repeat(RepeatMode::One);
    one.set_shuffle(true);
    one.set_items(ids(&["a", "b"]), 0);
    assert_eq!(one.on_eof(), EofAction::RepeatCurrent);
}

#[test]
fn shuffle_prev_still_follows_item_order() {
    let mut queue = Queue::with_seed(4);
    queue.set_repeat(RepeatMode::All);
    queue.set_shuffle(true);
    queue.set_items(ids(&["a", "b", "c", "d"]), 2);
    let index = queue.current_index().unwrap();
    assert!(index > 0, "fixture must start past the first item");
    let expected = queue.items()[index - 1].clone();
    assert_eq!(queue.prev(), Some(expected));
    assert_eq!(queue.current_index(), Some(index - 1));
    assert_invariants(&queue);
}

#[test]
fn set_shuffle_toggles_rounds_without_touching_items() {
    let mut queue = Queue::new();
    queue.set_items(ids(&["a", "b", "c"]), 1);
    queue.set_shuffle(true);
    assert_eq!(queue.bag().len(), 2);
    assert_eq!(queue.played().len(), 1);
    queue.set_shuffle(true);
    assert_eq!(queue.bag().len(), 2, "idempotent while already on");
    queue.set_shuffle(false);
    assert!(queue.bag().is_empty());
    assert!(queue.played().is_empty());
    assert_eq!(queue.current_id().unwrap().0, "b");
}

#[test]
fn push_while_shuffling_adds_to_the_bag() {
    let mut queue = Queue::with_seed(2);
    queue.set_repeat(RepeatMode::All);
    queue.set_shuffle(true);
    queue.set_items(ids(&["a", "b"]), 0);
    let before = queue.bag().len();
    queue.push(TrackId("c".into()));
    assert_eq!(queue.bag().len(), before + 1);
    assert_eq!(queue.bag().back().unwrap().0, "c");
    assert_invariants(&queue);
}

#[test]
fn item_mutations_do_not_reshuffle_the_bag() {
    let mut queue = Queue::with_seed(8);
    queue.set_repeat(RepeatMode::All);
    queue.set_shuffle(true);
    queue.set_items(ids(&["a", "b", "c", "d", "e"]), 0);
    let snapshot: Vec<TrackId> = queue.bag().iter().cloned().collect();

    queue.move_item(4, 1);
    assert_eq!(
        queue.bag().iter().cloned().collect::<Vec<_>>(),
        snapshot,
        "move does not reshuffle"
    );
    assert_invariants(&queue);
}

#[test]
fn stale_bag_entries_are_skipped() {
    let mut queue = Queue::new();
    queue.set_items(ids(&["a", "b"]), 0);
    queue.shuffle = true;
    queue.bag.push_front(TrackId("ghost".into()));
    assert_eq!(queue.next(), None, "stale ids are skipped, then Off stops");
    assert_invariants(&queue);
}

#[test]
fn accessors_report_state() {
    let mut queue = Queue::new();
    assert!(queue.is_empty());
    queue.set_items(ids(&["a"]), 0);
    assert!(!queue.is_empty());
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.items().len(), 1);
    assert_eq!(queue.repeat(), RepeatMode::Off);
    assert!(!queue.shuffle());
    assert!(queue.bag().is_empty());
    assert!(queue.played().is_empty());
}

#[derive(Clone, Debug)]
enum Op {
    Set(Vec<u8>, u8),
    Push(u8),
    Remove(u8),
    Move(u8, u8),
    Repeat(u8),
    Shuffle(bool),
    Next,
    Prev,
    Eof,
}

fn op_strategy() -> impl Strategy<Value = Op> {
    prop_oneof![
        (proptest::collection::vec(0_u8..8, 0..6), 0_u8..8)
            .prop_map(|(items, start)| Op::Set(items, start)),
        (0_u8..8).prop_map(Op::Push),
        (0_u8..8).prop_map(Op::Remove),
        ((0_u8..8), (0_u8..8)).prop_map(|(from, to)| Op::Move(from, to)),
        (0_u8..3).prop_map(Op::Repeat),
        any::<bool>().prop_map(Op::Shuffle),
        Just(Op::Next),
        Just(Op::Prev),
        Just(Op::Eof),
    ]
}

fn apply_op(queue: &mut Queue, op: &Op) {
    match op {
        Op::Set(items, start) => {
            let items = items
                .iter()
                .map(|value| TrackId(format!("track-{value}")))
                .collect();
            queue.set_items(items, usize::from(*start));
        }
        Op::Push(value) => queue.push(TrackId(format!("track-{value}"))),
        Op::Remove(index) => {
            let index = usize::from(*index) % (queue.len() + 1);
            queue.remove(index);
        }
        Op::Move(from, to) => {
            let from = usize::from(*from) % (queue.len() + 1);
            let to = usize::from(*to) % (queue.len() + 1);
            queue.move_item(from, to);
        }
        Op::Repeat(value) => queue.set_repeat(match value % 3 {
            0 => RepeatMode::Off,
            1 => RepeatMode::All,
            _ => RepeatMode::One,
        }),
        Op::Shuffle(value) => queue.set_shuffle(*value),
        Op::Next => {
            queue.next();
        }
        Op::Prev => {
            queue.prev();
        }
        Op::Eof => {
            queue.on_eof();
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2, ..ProptestConfig::default() })]

    // acceptance: 10 000 random mutations per case, invariants after every step
    #[test]
    fn queue_invariants_hold_for_10_000_random_operations(ops in proptest::collection::vec(op_strategy(), 10_000)) {
        let mut queue = Queue::with_seed(1);
        for op in ops {
            apply_op(&mut queue, &op);
            assert_invariants(&queue);
        }
    }
}

#[test]
fn refill_keeps_a_partial_round_without_clearing_played() {
    let mut queue = Queue::with_seed(9);
    queue.set_repeat(RepeatMode::All);
    queue.set_shuffle(true);
    queue.set_items(ids(&["a", "b", "c"]), 0);
    queue.bag.clear();
    let next = queue.next().expect("partial round refills");
    assert_ne!(next.0, "a");
    assert!(queue.played().contains(&next));
    assert_invariants(&queue);
}
