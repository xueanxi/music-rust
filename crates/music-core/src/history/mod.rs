//! Recently played tracks (`docs/decisions.md` P22).
//!
//! A pure recency list: newest first, one row per track, capped at
//! [`HISTORY_CAP`]. It stores ids only, exactly like the queue, because a track
//! can disappear from the library between sessions and the caller filters those
//! ids through the library anyway.

use crate::model::TrackId;

/// How many distinct tracks the recency list keeps.
pub const HISTORY_CAP: usize = 200;

/// Playback history, most recent first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    ids: Vec<TrackId>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuild from the persisted list. Duplicates are dropped keeping the
    /// first (newest) position and anything past the cap is discarded, so a
    /// hand-edited `state.json` cannot grow the list.
    pub fn from_ids(ids: Vec<TrackId>) -> Self {
        let mut history = Self::new();
        for id in ids {
            if history.ids.len() == HISTORY_CAP {
                break;
            }
            if !history.ids.contains(&id) {
                history.ids.push(id);
            }
        }
        history
    }

    /// Record a play: the track moves to the front and the oldest entry falls
    /// off the end once the list is full (P22, silent eviction).
    pub fn record(&mut self, id: TrackId) {
        if let Some(index) = self.ids.iter().position(|known| known == &id) {
            self.ids.remove(index);
        }
        self.ids.insert(0, id);
        self.ids.truncate(HISTORY_CAP);
    }

    /// Keep only ids the predicate accepts. The backend uses this after a
    /// track, folder or missing-file cleanup removed rows from the library.
    pub fn retain(&mut self, mut keep: impl FnMut(&TrackId) -> bool) {
        self.ids.retain(|id| keep(id));
    }

    pub fn ids(&self) -> &[TrackId] {
        &self.ids
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}

#[cfg(test)]
mod tests;
