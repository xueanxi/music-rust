use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use music_core::model::{LibraryFile, RepeatMode, StateFile, WindowState};
use music_core::repo::JsonRepo;
use music_core::{AtomicWriter, RepoError, SaveRequest};

use super::{spawn, Persisted};

type Saves = Vec<(PathBuf, Vec<u8>)>;

#[derive(Clone, Default)]
struct RecordingWriter {
    saves: Arc<Mutex<Saves>>,
    fail: bool,
}

impl RecordingWriter {
    fn failing() -> Self {
        Self {
            fail: true,
            ..Self::default()
        }
    }

    fn names(&self) -> Vec<String> {
        self.saves
            .lock()
            .expect("writer poisoned")
            .iter()
            .map(|(path, _)| {
                path.file_name()
                    .expect("file name")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }
}

impl AtomicWriter for RecordingWriter {
    fn save(&self, path: &Path, bytes: &[u8]) -> Result<(), RepoError> {
        if self.fail {
            return Err(RepoError::Write);
        }
        self.saves
            .lock()
            .expect("writer poisoned")
            .push((path.to_path_buf(), bytes.to_vec()));
        Ok(())
    }
}

fn library() -> LibraryFile {
    LibraryFile {
        version: 1,
        folders: Vec::new(),
        tracks: Vec::new(),
        favorites: Vec::new(),
    }
}

fn state() -> StateFile {
    StateFile {
        version: 1,
        queue: Vec::new(),
        current: None,
        repeat: RepeatMode::Off,
        shuffle: false,
        history: Vec::new(),
        volume: 72,
        muted: false,
        position_ms: 0,
        sort_key: "title".to_owned(),
        sort_dir: "asc".to_owned(),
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

fn start(
    writer: RecordingWriter,
) -> (super::PersistHandle, crossbeam_channel::Receiver<RepoError>) {
    spawn(
        JsonRepo::new("data", writer),
        Persisted::new(library(), state()),
    )
}

fn wait_for_saves(writer: &RecordingWriter, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while writer.names().len() < count && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn library_save_debounces_for_500ms() {
    let writer = RecordingWriter::default();
    let (handle, _errors) = start(writer.clone());
    assert!(handle.request(SaveRequest::Library));

    std::thread::sleep(Duration::from_millis(300));
    assert!(
        writer.names().is_empty(),
        "library must not be written before the debounce elapses"
    );
    wait_for_saves(&writer, 1);
    assert_eq!(writer.names(), vec!["library.json".to_owned()]);
}

#[test]
fn both_coalesces_and_flush_writes_the_state_part_early() {
    let writer = RecordingWriter::default();
    let (handle, _errors) = start(writer.clone());
    assert!(handle.request(SaveRequest::Library));
    assert!(handle.request(SaveRequest::State));
    assert!(handle.request(SaveRequest::Both));

    wait_for_saves(&writer, 1);
    assert_eq!(
        writer.names(),
        vec!["library.json".to_owned()],
        "three requests coalesce into one library write; state is still debouncing"
    );

    assert!(handle.flush());
    let names = writer.names();
    assert_eq!(names.len(), 2, "flush must write the pending state file");
    assert!(names.contains(&"state.json".to_owned()));
    assert_eq!(
        names.iter().filter(|name| *name == "library.json").count(),
        1,
        "the library was not dirty after its debounced write"
    );
}

#[test]
fn shutdown_flushes_pending_state_and_joins_within_budget() {
    let writer = RecordingWriter::default();
    let (handle, _errors) = start(writer.clone());
    assert!(handle.request(SaveRequest::State));

    let started = Instant::now();
    assert!(handle.shutdown(Duration::from_secs(1)));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "shutdown took {:?}",
        started.elapsed()
    );
    assert_eq!(writer.names(), vec!["state.json".to_owned()]);
}

#[test]
fn write_errors_are_reported_on_the_error_channel() {
    let (handle, errors) = start(RecordingWriter::failing());
    assert!(handle.request(SaveRequest::Both));
    assert!(handle.flush());

    for _ in 0..2 {
        match errors.recv_timeout(Duration::from_millis(500)) {
            Ok(RepoError::Write) => {}
            Ok(other) => panic!("unexpected repo error: {other}"),
            Err(error) => panic!("no write error reported: {error}"),
        }
    }
}
