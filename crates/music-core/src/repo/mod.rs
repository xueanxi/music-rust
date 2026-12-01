//! JSON implementations of [`LibraryRepo`] and [`StateRepo`]
//! (architecture.md §9.1–§9.2, decisions.md P12.1 and P20).
//!
//! All disk writes go through the injected [`AtomicWriter`]; this module never
//! creates, truncates or deletes files itself. Corrupt data is moved aside with
//! `rename` only (P12.1): the newest three archives are kept under the
//! documented `*.corrupt-<ts>.json` names and older ones are renamed onto a
//! single `*.corrupt.old.json` slot, because core has no delete API.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::error::RepoError;
use crate::history::History;
use crate::model::{LibraryFile, RepeatMode, StateFile, TrackId, WindowState};
use crate::ports::{AtomicWriter, LibraryRepo, StateRepo};

/// Version written by this build; anything newer is opened read-only.
pub const CURRENT_VERSION: u32 = 1;

/// Serialization retries before a save is reported as failed (architecture.md §9.2
/// leaves the backoff to the platform writer; core just retries three times).
const SAVE_ATTEMPTS: usize = 3;

/// Number of timestamped corrupt archives to keep.
const MAX_ARCHIVES: usize = 3;

/// Repository writing `library.json` / `state.json` beneath one data directory.
pub struct JsonRepo<W: AtomicWriter> {
    dir: PathBuf,
    w: W,
}

/// Result of decoding a file that may belong to a future version.
enum LoadError {
    Parse,
    Version(u32),
}

#[derive(Deserialize)]
struct VersionProbe {
    version: u32,
}

impl<W: AtomicWriter> JsonRepo<W> {
    pub fn new(dir: impl Into<PathBuf>, writer: W) -> Self {
        Self {
            dir: dir.into(),
            w: writer,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn library_path(&self) -> PathBuf {
        self.path("library")
    }

    pub fn state_path(&self) -> PathBuf {
        self.path("state")
    }

    fn path(&self, stem: &str) -> PathBuf {
        self.dir.join(format!("{stem}.json"))
    }

    fn bak_path(&self, stem: &str) -> PathBuf {
        self.dir.join(format!("{stem}.json.bak"))
    }

    /// Serialize with the documented formatting: pretty JSON plus one trailing
    /// LF (never CRLF; `.gitattributes` pins the golden files to LF).
    fn encode<T: Serialize>(data: &T) -> Result<Vec<u8>, RepoError> {
        let mut bytes = serde_json::to_vec_pretty(data)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    fn save_json<T: Serialize>(&self, path: &Path, data: &T) -> Result<(), RepoError> {
        let bytes = Self::encode(data)?;
        for _ in 0..SAVE_ATTEMPTS {
            if self.w.save(path, &bytes).is_ok() {
                return Ok(());
            }
        }
        Err(RepoError::Write)
    }

    /// Load `stem`.json with `.bak` fallback. `Ok(None)` means "no usable file:
    /// start from the defaults". A future version is an error, never a reset.
    fn load_json<T: DeserializeOwned>(&self, stem: &str) -> Result<Option<T>, RepoError> {
        let path = self.path(stem);
        let bak = self.bak_path(stem);
        match read_optional(&path)? {
            Some(bytes) => match decode::<T>(&bytes) {
                Ok(value) => Ok(Some(value)),
                Err(LoadError::Version(version)) => Err(RepoError::VersionUnsupported(version)),
                Err(LoadError::Parse) => self.load_bak(stem, &bak),
            },
            None => match read_optional(&bak)? {
                Some(bytes) => match decode::<T>(&bytes) {
                    Ok(value) => Ok(Some(value)),
                    Err(LoadError::Version(version)) => Err(RepoError::VersionUnsupported(version)),
                    Err(LoadError::Parse) => Ok(None),
                },
                None => Ok(None),
            },
        }
    }

    fn load_bak<T: DeserializeOwned>(
        &self,
        stem: &str,
        bak: &Path,
    ) -> Result<Option<T>, RepoError> {
        match read_optional(bak)? {
            Some(bytes) => match decode::<T>(&bytes) {
                Ok(value) => Ok(Some(value)),
                Err(LoadError::Version(version)) => Err(RepoError::VersionUnsupported(version)),
                Err(LoadError::Parse) => {
                    self.archive(stem);
                    Ok(None)
                }
            },
            None => {
                self.archive(stem);
                Ok(None)
            }
        }
    }

    /// Move a corrupt `stem`.json aside. Only `rename` is used; when that fails
    /// the file simply stays where it is and the caller still starts empty.
    fn archive(&self, stem: &str) {
        let source = self.path(stem);
        if !source.exists() {
            return;
        }
        let target = self.archive_path(stem);
        let _ = std::fs::rename(&source, &target);
        self.prune_archives(stem);
    }

    fn archive_path(&self, stem: &str) -> PathBuf {
        self.archive_path_for(stem, &timestamp(SystemTime::now()))
    }

    fn archive_path_for(&self, stem: &str, stamp: &str) -> PathBuf {
        let mut candidate = self.dir.join(format!("{stem}.corrupt-{stamp}.json"));
        let mut suffix = 2u32;
        while candidate.exists() {
            candidate = self
                .dir
                .join(format!("{stem}.corrupt-{stamp}-{suffix:02}.json"));
            suffix += 1;
        }
        candidate
    }

    fn archive_names(&self, stem: &str) -> Vec<String> {
        let prefix = format!("{stem}.corrupt-");
        let mut names = Vec::new();
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(_) => return names,
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(&prefix) && name.ends_with(".json") {
                names.push(name);
            }
        }
        names
    }

    /// Keep the newest [`MAX_ARCHIVES`] timestamped archives. Older ones are
    /// renamed onto one fixed `*.corrupt.old.json` slot: core may rename but
    /// never delete (P12.1), so the directory stays bounded at four files.
    fn prune_archives(&self, stem: &str) {
        let mut names = self.archive_names(stem);
        names.sort();
        if names.len() <= MAX_ARCHIVES {
            return;
        }
        let excess = names.len() - MAX_ARCHIVES;
        let slot = self.dir.join(format!("{stem}.corrupt.old.json"));
        for name in names.into_iter().take(excess) {
            let _ = std::fs::rename(self.dir.join(name), &slot);
        }
    }

    /// Track ids from a readable library, used to enforce P20 while restoring.
    /// `None` means "cannot tell": keep the persisted queue untouched.
    fn library_ids(&self) -> Option<HashSet<TrackId>> {
        let bytes = std::fs::read(self.library_path()).ok()?;
        let library: LibraryFile = decode(&bytes).ok()?;
        Some(library.tracks.into_iter().map(|track| track.id).collect())
    }
}

impl<W: AtomicWriter> LibraryRepo for JsonRepo<W> {
    fn load(&self) -> Result<LibraryFile, RepoError> {
        match self.load_json::<LibraryFile>("library")? {
            Some(library) => Ok(sanitize_library(library)),
            None => Ok(empty_library()),
        }
    }

    fn save(&self, data: &LibraryFile) -> Result<(), RepoError> {
        self.save_json(&self.path("library"), data)
    }
}

impl<W: AtomicWriter> StateRepo for JsonRepo<W> {
    fn load(&self) -> Result<StateFile, RepoError> {
        match self.load_json::<StateFile>("state")? {
            Some(state) => Ok(match self.library_ids() {
                Some(ids) => sanitize_state(state, &ids),
                None => state,
            }),
            None => Ok(empty_state()),
        }
    }

    fn save(&self, data: &StateFile) -> Result<(), RepoError> {
        self.save_json(&self.path("state"), data)
    }
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, RepoError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(RepoError::Io(error)),
    }
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, LoadError> {
    let probe: VersionProbe = serde_json::from_slice(bytes).map_err(|_| LoadError::Parse)?;
    if probe.version > CURRENT_VERSION {
        return Err(LoadError::Version(probe.version));
    }
    serde_json::from_slice(bytes).map_err(|_| LoadError::Parse)
}

/// `favorites ⊆ tracks`, most recent first, without duplicates (architecture.md §4.2).
fn sanitize_library(mut library: LibraryFile) -> LibraryFile {
    let tracks: HashSet<&TrackId> = library.tracks.iter().map(|track| &track.id).collect();
    let mut seen: HashSet<TrackId> = HashSet::new();
    library
        .favorites
        .retain(|id| tracks.contains(id) && seen.insert(id.clone()));
    library
}

/// P20: drop queue entries that are not in the library, keeping the current
/// track (not its old index) when it survives. Duplicates are dropped too, so the
/// restored queue satisfies the §4.3 invariant. P22 applies the same rule to the
/// recency list, so a deleted file never comes back as a history row.
fn sanitize_state(mut state: StateFile, library_ids: &HashSet<TrackId>) -> StateFile {
    let current_id = state
        .current
        .and_then(|index| state.queue.get(index).cloned());
    let mut seen: HashSet<TrackId> = HashSet::new();
    state
        .queue
        .retain(|id| library_ids.contains(id) && seen.insert(id.clone()));
    state.current = current_id.and_then(|id| state.queue.iter().position(|queued| *queued == id));
    let mut history = History::from_ids(std::mem::take(&mut state.history));
    history.retain(|id| library_ids.contains(id));
    state.history = history.ids().to_vec();
    state
}

fn empty_library() -> LibraryFile {
    LibraryFile {
        version: CURRENT_VERSION,
        folders: Vec::new(),
        tracks: Vec::new(),
        favorites: Vec::new(),
    }
}

fn empty_state() -> StateFile {
    StateFile {
        version: CURRENT_VERSION,
        queue: Vec::new(),
        current: None,
        repeat: RepeatMode::Off,
        shuffle: false,
        history: Vec::new(),
        volume: 72,
        muted: false,
        position_ms: 0,
        sort_key: "title".to_string(),
        sort_dir: "asc".to_string(),
        window: WindowState {
            x: 200,
            y: 160,
            w: 900,
            h: 600,
            dpi: 96,
        },
        maximized: false,
    }
}

/// `YYYYMMDD-HHMMSS` in UTC; no date crate needed for one fixed-format name.
fn timestamp(now: SystemTime) -> String {
    let seconds = now
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let days = (seconds / 86_400) as i64;
    let time = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        time / 3_600,
        (time % 3_600) / 60,
        time % 60
    )
}

/// Howard Hinnant's days-from-1970 to civil-date algorithm (UTC).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month as u32, day as u32)
}

#[cfg(test)]
mod tests;
