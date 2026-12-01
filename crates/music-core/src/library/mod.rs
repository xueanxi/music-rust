//! Library aggregate (architecture.md §4.2): folders, tracks, favorites and
//! the scan diff that marks vanished files.
//!
//! All decisions live here; the module never touches the disk. `remove_folder`
//! and `clean_missing` only edit the in-memory model (decisions.md P12.1).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::model::{Folder, FolderId, LibraryFile, Track, TrackId, TrackProblem};
use crate::timeline::normalize_id;

/// Result of importing a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddFolder {
    /// A new, unrelated folder was added.
    Added,
    /// The exact folder was already registered.
    AlreadyPresent,
    /// The folder overlaps an existing parent or child; the records were merged.
    Merged,
}

/// In-memory song library.
///
/// `tracks` is keyed by `TrackId`, which gives the canonical ascending order for
/// free. `favorites` is most-recent-first. `next_seq` is the sequence number the
/// next newly seen track receives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Library {
    pub folders: Vec<Folder>,
    pub tracks: BTreeMap<TrackId, Track>,
    pub favorites: Vec<TrackId>,
    pub next_seq: u64,
    /// Tracks reported by `apply_batch` for the folder currently being scanned.
    seen: HashMap<FolderId, HashSet<TrackId>>,
}

impl Library {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuild the aggregate from its persisted form, dropping duplicate tracks
    /// and favorites whose track no longer exists (decisions.md P20 spirit).
    pub fn from_file(file: LibraryFile) -> Self {
        let mut library = Library::new();
        library.folders = file.folders;
        for track in file.tracks {
            let seq = track.added_seq;
            library.next_seq = library.next_seq.max(seq.saturating_add(1));
            library.tracks.entry(track.id.clone()).or_insert(track);
        }
        for id in file.favorites {
            if library.tracks.contains_key(&id) && !library.favorites.contains(&id) {
                library.favorites.push(id);
            }
        }
        library
    }

    pub fn to_file(&self) -> LibraryFile {
        LibraryFile {
            version: 1,
            folders: self.folders.clone(),
            tracks: self.tracks.values().cloned().collect(),
            favorites: self.favorites.clone(),
        }
    }

    /// Import `path`. Exact duplicates only reactivate the record; nested
    /// folders are allowed (decisions.md §4.1 step 6) and reported as merged
    /// because their tracks belong to the same path subtree.
    pub fn add_folder(&mut self, path: PathBuf) -> AddFolder {
        let id = FolderId(normalize_id(&path).0);
        if let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == id) {
            folder.unavailable = false;
            return AddFolder::AlreadyPresent;
        }
        let nested = self
            .folders
            .iter()
            .any(|folder| is_under(&id.0, &folder.id.0) || is_under(&folder.id.0, &id.0));
        self.folders.push(Folder {
            id,
            path: absolute_path(&path),
            unavailable: false,
        });
        if nested {
            AddFolder::Merged
        } else {
            AddFolder::Added
        }
    }

    /// Drop a folder record and every track that no remaining folder covers.
    /// Files on disk are never touched (decisions.md P12.1).
    pub fn remove_folder(&mut self, id: &FolderId) -> Vec<TrackId> {
        let Some(position) = self.folders.iter().position(|folder| folder.id == *id) else {
            return Vec::new();
        };
        self.folders.remove(position);
        let removed: Vec<TrackId> = self
            .tracks
            .keys()
            .filter(|track| {
                !self
                    .folders
                    .iter()
                    .any(|folder| is_under(&track.0, &folder.id.0))
            })
            .cloned()
            .collect();
        for track in &removed {
            self.tracks.remove(track);
            self.favorites.retain(|favorite| favorite != track);
        }
        removed
    }

    /// Merge one scanned batch. A new id gets the next `added_seq`; an existing
    /// id keeps its identity and sequence. Fresh metadata replaces the stored
    /// text so a rescan is also how a tag fix (decoder, edited file) reaches an
    /// existing library. A batch whose own tags were unreadable never overwrites
    /// text the file had before.
    pub fn apply_batch(&mut self, folder: &FolderId, tracks: Vec<Track>) {
        let seen = self.seen.entry(folder.clone()).or_default();
        for mut track in tracks {
            seen.insert(track.id.clone());
            if let Some(existing) = self.tracks.get_mut(&track.id) {
                if existing.problem == Some(TrackProblem::Missing) {
                    existing.problem = None;
                }
                if track.problem.is_none() {
                    existing.title = track.title;
                    existing.artist = track.artist;
                    existing.album = track.album;
                    existing.duration_ms = track.duration_ms;
                    existing.size_bytes = track.size_bytes;
                }
                continue;
            }
            track.added_seq = self.next_seq;
            self.next_seq = self.next_seq.saturating_add(1);
            self.tracks.insert(track.id.clone(), track);
        }
    }

    /// Finish a scan. Only a successful scan may run the diff; a failed scan
    /// leaves every `problem` untouched (decisions.md T10).
    pub fn finish_scan(&mut self, folder: &FolderId, ok: bool) {
        let seen = self.seen.remove(folder).unwrap_or_default();
        if !ok {
            return;
        }
        for (id, track) in self.tracks.iter_mut() {
            if is_under(&id.0, &folder.0) && !seen.contains(id) && track.problem.is_none() {
                track.problem = Some(TrackProblem::Missing);
            }
        }
    }

    /// Toggle favorite state; newly favorited tracks go to the front.
    /// Remove one track and its favorite entry. Returns whether it existed.
    pub fn remove_track(&mut self, id: &TrackId) -> bool {
        let existed = self.tracks.remove(id).is_some();
        self.favorites.retain(|favorite| favorite != id);
        existed
    }

    pub fn toggle_favorite(&mut self, id: &TrackId) {
        if !self.tracks.contains_key(id) {
            return;
        }
        if let Some(position) = self.favorites.iter().position(|favorite| favorite == id) {
            self.favorites.remove(position);
        } else {
            self.favorites.insert(0, id.clone());
        }
    }

    pub fn is_favorite(&self, id: &TrackId) -> bool {
        self.favorites.iter().any(|favorite| favorite == id)
    }

    /// Remove every track flagged `Missing` and its favorite entry. Only the
    /// records are deleted (decisions.md P19).
    pub fn clean_missing(&mut self) -> Vec<TrackId> {
        let removed: Vec<TrackId> = self
            .tracks
            .iter()
            .filter(|(_, track)| track.problem == Some(TrackProblem::Missing))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &removed {
            self.tracks.remove(id);
            self.favorites.retain(|favorite| favorite != id);
        }
        removed
    }

    pub fn set_problem(&mut self, id: &TrackId, problem: TrackProblem) {
        if let Some(track) = self.tracks.get_mut(id) {
            track.problem = Some(problem);
        }
    }

    pub fn track(&self, id: &TrackId) -> Option<&Track> {
        self.tracks.get(id)
    }

    pub fn track_mut(&mut self, id: &TrackId) -> Option<&mut Track> {
        self.tracks.get_mut(id)
    }

    pub fn folder(&self, id: &FolderId) -> Option<&Folder> {
        self.folders.iter().find(|folder| folder.id == *id)
    }

    pub fn set_folder_unavailable(&mut self, id: &FolderId, unavailable: bool) {
        if let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == *id) {
            folder.unavailable = unavailable;
        }
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }
}

impl From<LibraryFile> for Library {
    fn from(file: LibraryFile) -> Self {
        Library::from_file(file)
    }
}

impl From<&Library> for LibraryFile {
    fn from(library: &Library) -> Self {
        library.to_file()
    }
}

/// True when `id` is `parent` itself or a descendant of it. Both values are
/// normalized ids, so a plain separator check is enough.
fn is_under(id: &str, parent: &str) -> bool {
    if id == parent {
        return true;
    }
    id.strip_prefix(parent)
        .is_some_and(|rest| rest.starts_with('\\'))
}

fn absolute_path(path: &Path) -> String {
    std::path::absolute(path)
        .unwrap_or_else(|_| PathBuf::from(path))
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests;
