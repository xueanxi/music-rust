//! Production [`DirWalker`] over `walkdir` (architecture.md §3.4).
//!
//! `follow_links(false)` keeps junctions and symlinks out of the walk, so a
//! link loop can never expand. Unreadable entries are yielded as
//! [`WalkError`] and the walk continues with the next sibling.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use crate::error::WalkError;
use crate::ports::DirWalker;

use super::is_supported;

/// Windows `MAX_PATH` margin below which no verbatim prefix is needed.
const LONG_PATH_THRESHOLD: usize = 240;

/// `ERROR_FILENAME_EXCED_RANGE` on Windows; `ENAMETOOLONG` on Unix.
const TOO_LONG_WINDOWS: i32 = 206;
const TOO_LONG_UNIX: i32 = 36;

/// Filesystem walker used by the app (tests inject a fake instead).
#[derive(Clone, Debug, Default)]
pub struct FsWalker {
    extensions: Vec<String>,
}

impl FsWalker {
    /// MP3-only walker; the app replaces this list with the codec's factories.
    pub fn new() -> Self {
        Self {
            extensions: vec!["mp3".to_owned()],
        }
    }

    /// Index the given container extensions (without the dot).
    pub fn with_extensions(extensions: &[&str]) -> Self {
        let mut walker = Self {
            extensions: Vec::new(),
        };
        walker.extensions = extensions
            .iter()
            .map(|extension| {
                extension
                    .trim()
                    .trim_start_matches('.')
                    .to_ascii_lowercase()
            })
            .filter(|extension| !extension.is_empty())
            .collect();
        if walker.extensions.is_empty() {
            walker.extensions.push("mp3".to_owned());
        }
        walker
    }

    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }
}

impl DirWalker for FsWalker {
    fn walk(
        &self,
        root: &Path,
    ) -> Box<dyn Iterator<Item = Result<PathBuf, WalkError>> + Send + '_> {
        let base = long_root(root);
        let root = root.to_path_buf();
        let extensions = self.extensions.clone();
        Box::new(
            WalkDir::new(base)
                .follow_links(false)
                .into_iter()
                .filter_map(move |entry| match entry {
                    Ok(entry) => (entry.file_type().is_file()
                        && is_supported(entry.path(), &extensions))
                    .then(|| Ok(entry.into_path())),
                    Err(error) => Some(Err(map_error(&root, error))),
                }),
        )
    }
}

/// Add the verbatim prefix when the root is long enough that Win32 would
/// otherwise reject it. The returned entry paths carry the prefix too, which
/// `timeline::normalize_id` strips for the index key.
pub(super) fn long_root(root: &Path) -> PathBuf {
    let text = root.to_string_lossy();
    if text.chars().count() <= LONG_PATH_THRESHOLD || text.starts_with("\\\\?\\") {
        return root.to_path_buf();
    }
    match text.strip_prefix("\\\\") {
        Some(unc) => PathBuf::from(format!("\\\\?\\UNC\\{unc}")),
        None => PathBuf::from(format!("\\\\?\\{text}")),
    }
}

fn map_error(root: &Path, error: walkdir::Error) -> WalkError {
    let path = error.path().map(Path::to_path_buf);
    classify(
        root,
        path,
        error.loop_ancestor().is_some(),
        error.into_io_error(),
    )
}

/// Turn the pieces of a `walkdir` failure into the user-facing error. Split out
/// so every arm is directly testable.
pub(super) fn classify(
    root: &Path,
    path: Option<PathBuf>,
    link_loop: bool,
    io: Option<std::io::Error>,
) -> WalkError {
    let path = path.unwrap_or_else(|| root.to_path_buf());
    if link_loop {
        return WalkError::LinkLoop(path);
    }
    let Some(io) = io else {
        return WalkError::Io(path, std::io::Error::other("walk error"));
    };
    if io.kind() == ErrorKind::PermissionDenied {
        return WalkError::PermissionDenied(path);
    }
    if is_too_long(&io) {
        return WalkError::TooLong(path);
    }
    WalkError::Io(path, io)
}

pub(super) fn is_too_long(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(TOO_LONG_WINDOWS) | Some(TOO_LONG_UNIX)
    )
}
