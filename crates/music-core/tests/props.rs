//! Queue invariants over a 10 000-step pseudo-random walk (T09).
//!
//! No `rand` dependency: a small xorshift keeps the run reproducible, so a
//! failure can be replayed from the printed seed and step.

use music_core::{EofAction, Queue, RepeatMode, TrackId};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

fn check(queue: &Queue, step: usize) {
    let items = queue.items();
    let mut seen = std::collections::HashSet::new();
    for id in items {
        assert!(seen.insert(id.clone()), "step {step}: duplicate {id:?}");
    }
    if let Some(index) = queue.current_index() {
        assert!(index < items.len(), "step {step}: current out of range");
        assert_eq!(
            queue.current_id(),
            Some(&items[index]),
            "step {step}: current_id disagrees"
        );
    } else {
        assert!(
            queue.current_id().is_none(),
            "step {step}: current_id without index"
        );
    }

    let played = queue.played();
    for id in queue.bag() {
        assert!(seen.contains(id), "step {step}: bag has a foreign id");
    }
    if queue.shuffle() {
        let mut bag = std::collections::HashSet::new();
        for id in queue.bag() {
            assert!(bag.insert(id), "step {step}: duplicate in the shuffle bag");
        }
        for id in played {
            assert!(seen.contains(id), "step {step}: played has a foreign id");
        }
    }
}

#[test]
fn ten_thousand_random_operations_keep_the_queue_consistent() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut queue = Queue::with_seed(42);
    let mut next_id = 0u64;

    for step in 0..10_000 {
        match rng.below(10) {
            0 | 1 => {
                next_id += 1;
                queue.push(TrackId(format!("t{next_id:05}")));
            }
            2 => {
                if !queue.is_empty() {
                    queue.remove(rng.below(queue.len()));
                }
            }
            3 => {
                queue.next();
            }
            4 => {
                queue.prev();
            }
            5 => {
                queue.set_shuffle(!queue.shuffle());
            }
            6 => {
                queue.set_repeat(match rng.below(3) {
                    0 => RepeatMode::Off,
                    1 => RepeatMode::All,
                    _ => RepeatMode::One,
                });
            }
            7 => {
                if queue.len() > 1 {
                    let from = rng.below(queue.len());
                    let to = rng.below(queue.len());
                    queue.move_item(from, to);
                }
            }
            8 => {
                let _ = queue.on_eof();
            }
            _ => {
                let count = rng.below(8);
                let items: Vec<TrackId> = (0..count)
                    .map(|i| TrackId(format!("s{step}-{i}")))
                    .collect();
                if items.is_empty() {
                    queue.set_items(Vec::new(), 0);
                } else {
                    let start = rng.below(items.len());
                    queue.set_items(items, start);
                }
            }
        }
        check(&queue, step);
    }

    // A final drain must always terminate and never panic.
    let mut guard = 0;
    while queue.next().is_some() {
        guard += 1;
        assert!(guard <= queue.len() + 1, "next() did not terminate");
        check(&queue, 10_000);
    }
}

#[test]
fn eof_policy_is_stable_for_an_empty_queue() {
    let mut queue = Queue::new();
    assert_eq!(queue.on_eof(), EofAction::Stop);
    assert!(queue.next().is_none());
    assert!(queue.prev().is_none());
}
