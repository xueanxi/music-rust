//! Queue state machine (architecture.md §4.3): repeat, shuffle bag and the
//! next/prev decisions. It stores ids, never indices, for the bag.

use std::collections::{HashSet, VecDeque};

use crate::model::{RepeatMode, TrackId};

/// What [`Queue::on_eof`] decided to do with the current track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EofAction {
    /// Repeat mode is `One`: seek back to zero and keep the same stream open.
    RepeatCurrent,
    /// The queue moved to the next track (`current` already points at it).
    Advance,
    /// The queue is exhausted; the player goes idle.
    Stop,
}

/// Playback queue.
#[derive(Clone, Debug)]
pub struct Queue {
    items: Vec<TrackId>,
    current: Option<usize>,
    repeat: RepeatMode,
    shuffle: bool,
    /// Not-yet-played ids for the current shuffle round.
    bag: VecDeque<TrackId>,
    /// Already-played ids for the current shuffle round.
    played: HashSet<TrackId>,
    rng: u64,
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            current: None,
            repeat: RepeatMode::Off,
            shuffle: false,
            bag: VecDeque::new(),
            played: HashSet::new(),
            rng: 0x9E37_79B9_7F4A_7C15,
        }
    }
}

impl Queue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Deterministic shuffle stream, for tests and reproducible sessions.
    pub fn with_seed(seed: u64) -> Self {
        Self {
            rng: seed | 1,
            ..Self::default()
        }
    }

    /// Replace the queue. Duplicate ids are dropped, `start` is clamped and the
    /// shuffle round restarts at `start` (it becomes the played item).
    pub fn set_items(&mut self, items: Vec<TrackId>, start: usize) {
        self.items = dedup(items);
        self.bag.clear();
        self.played.clear();
        if self.items.is_empty() {
            self.current = None;
            return;
        }
        self.current = Some(start.min(self.items.len() - 1));
        if self.shuffle {
            self.reset_shuffle_round();
        }
    }

    /// Rebuild a persisted queue. Restoring is not a user-visible shuffle, so
    /// the bag starts empty and fills on the first `next`.
    pub fn from_state(
        items: Vec<TrackId>,
        current: Option<usize>,
        repeat: RepeatMode,
        shuffle: bool,
    ) -> Self {
        let mut queue = Self::new();
        queue.items = dedup(items);
        queue.repeat = repeat;
        queue.shuffle = shuffle;
        queue.current = match current {
            Some(index) if index < queue.items.len() => Some(index),
            Some(_) if !queue.items.is_empty() => Some(0),
            _ => None,
        };
        if queue.shuffle {
            queue.reset_shuffle_round();
        }
        queue
    }

    pub fn set_repeat(&mut self, repeat: RepeatMode) {
        self.repeat = repeat;
    }

    pub fn set_shuffle(&mut self, shuffle: bool) {
        if self.shuffle == shuffle {
            return;
        }
        self.shuffle = shuffle;
        if shuffle {
            self.reset_shuffle_round();
        } else {
            self.bag.clear();
            self.played.clear();
        }
    }

    /// Append an id. Pushing an existing id only moves it to the end.
    pub fn push(&mut self, id: TrackId) {
        if let Some(position) = self.items.iter().position(|item| item == &id) {
            self.move_item(position, self.items.len() - 1);
            return;
        }
        self.items.push(id.clone());
        if self.shuffle && !self.played.contains(&id) {
            self.bag.push_back(id);
        }
    }

    pub fn remove(&mut self, index: usize) -> Option<TrackId> {
        if index >= self.items.len() {
            return None;
        }
        let removed = self.items.remove(index);
        self.bag.retain(|item| item != &removed);
        self.played.remove(&removed);
        match self.current {
            Some(current) if current == index => {
                if self.items.is_empty() {
                    self.current = None;
                } else {
                    self.current = Some(current.min(self.items.len() - 1));
                    self.mark_current_played();
                }
            }
            Some(current) if current > index => self.current = Some(current - 1),
            _ => {}
        }
        Some(removed)
    }

    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        if from >= self.items.len() || to >= self.items.len() || from == to {
            return false;
        }
        let current_id = self.current_id().cloned();
        let item = self.items.remove(from);
        self.items.insert(to, item);
        self.current =
            current_id.map(|id| self.items.iter().position(|item| item == &id).unwrap_or(0));
        true
    }

    /// Manual next: shuffle draws from the bag; otherwise step forward, wrapping
    /// only for `RepeatMode::All`. `One` never wraps a manual next.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<TrackId> {
        if self.items.is_empty() {
            return None;
        }
        if self.shuffle {
            return self.take_from_bag();
        }
        let current = self.current?;
        if current + 1 < self.items.len() {
            self.current = Some(current + 1);
            return Some(self.items[current + 1].clone());
        }
        if self.repeat == RepeatMode::All {
            self.current = Some(0);
            return Some(self.items[0].clone());
        }
        None
    }

    /// Manual prev always follows `items` order, even while shuffling (the
    /// specification only shuffles Next/Eof).
    pub fn prev(&mut self) -> Option<TrackId> {
        let current = self.current?;
        if current == 0 {
            return None;
        }
        self.current = Some(current - 1);
        if self.shuffle {
            self.mark_current_played();
        }
        Some(self.items[current - 1].clone())
    }

    /// Decide what happens when the current stream ends.
    pub fn on_eof(&mut self) -> EofAction {
        if self.repeat == RepeatMode::One {
            return EofAction::RepeatCurrent;
        }
        if self.items.is_empty() {
            return EofAction::Stop;
        }
        if self.shuffle {
            return if self.take_from_bag().is_some() {
                EofAction::Advance
            } else {
                EofAction::Stop
            };
        }
        let Some(current) = self.current else {
            return EofAction::Stop;
        };
        if current + 1 < self.items.len() {
            self.current = Some(current + 1);
            return EofAction::Advance;
        }
        if self.repeat == RepeatMode::All {
            self.current = Some(0);
            return EofAction::Advance;
        }
        EofAction::Stop
    }

    pub fn current_id(&self) -> Option<&TrackId> {
        self.current.and_then(|index| self.items.get(index))
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    pub fn items(&self) -> &[TrackId] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn bag(&self) -> &VecDeque<TrackId> {
        &self.bag
    }

    pub fn played(&self) -> &HashSet<TrackId> {
        &self.played
    }

    /// Drop ids that no longer exist and refill the bag. If every item of the
    /// round was played, start a new round from the full item list.
    fn refill_bag(&mut self) {
        self.played.retain(|id| self.items.contains(id));
        if self.items.iter().all(|id| self.played.contains(id)) {
            self.played.clear();
        }
        let mut candidates: Vec<TrackId> = self
            .items
            .iter()
            .filter(|id| !self.played.contains(*id))
            .cloned()
            .collect();
        self.shuffle_ids(&mut candidates);
        self.bag.extend(candidates);
    }

    fn reset_shuffle_round(&mut self) {
        self.bag.clear();
        self.played.clear();
        self.mark_current_played();
        let mut candidates: Vec<TrackId> = self
            .items
            .iter()
            .filter(|id| !self.played.contains(*id))
            .cloned()
            .collect();
        self.shuffle_ids(&mut candidates);
        self.bag.extend(candidates);
    }

    fn mark_current_played(&mut self) {
        if let Some(id) = self.current_id().cloned() {
            self.bag.retain(|item| item != &id);
            self.played.insert(id);
        }
    }

    fn take_from_bag(&mut self) -> Option<TrackId> {
        loop {
            if let Some(id) = self.bag.pop_front() {
                if !self.items.contains(&id) {
                    continue;
                }
                self.played.insert(id.clone());
                self.current = self.items.iter().position(|item| item == &id);
                return Some(id);
            }
            if self.repeat == RepeatMode::Off {
                return None;
            }
            self.refill_bag();
        }
    }

    fn shuffle_ids(&mut self, ids: &mut [TrackId]) {
        for index in (1..ids.len()).rev() {
            let other = (self.next_random() as usize) % (index + 1);
            ids.swap(index, other);
        }
    }

    fn next_random(&mut self) -> u64 {
        self.rng = self
            .rng
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.rng
    }
}

fn dedup(items: Vec<TrackId>) -> Vec<TrackId> {
    let mut unique = Vec::with_capacity(items.len());
    for id in items {
        if !unique.contains(&id) {
            unique.push(id);
        }
    }
    unique
}

#[cfg(test)]
mod tests;
