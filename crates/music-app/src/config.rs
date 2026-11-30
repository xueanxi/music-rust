//! Startup configuration parsed from the environment (architecture.md §10.5,
//! decisions.md T19).
//!
//! The parser is a pure function of an injected environment reader and a
//! [`ConfigHost`] that supplies the machine-specific directories and the
//! writability probe. Tests therefore exercise every branch without touching
//! the process environment or the real `%LOCALAPPDATA%`.
//!
//! Data directory order: `MUSIC_DATA_DIR` (relative paths resolve against the
//! executable's directory), `<exe>\data`, `%LOCALAPPDATA%\music-rust\data`,
//! `<temp>\music-rust`; the first writable directory wins. When none is
//! writable the application starts read-only (`data_dir: None`).

use std::path::{Path, PathBuf};

use music_platform::AudioSinkKind;

/// Log filter used when `MUSIC_LOG` is absent or empty (decisions.md T14).
pub const DEFAULT_LOG_FILTER: &str = "warn";

/// Resolved startup configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppConfig {
    /// Writable data directory; `None` means read-only mode.
    pub data_dir: Option<PathBuf>,
    /// `MUSIC_AUDIO=null` selects the device-free sink.
    pub audio: AudioSinkKind,
    /// `MUSIC_WINDOW_POS=x,y`, physical pixels.
    pub window_pos: Option<(i32, i32)>,
    /// `MUSIC_E2E_DUMP=<path>`; enables the snapshot and the autoplay hook.
    pub e2e_dump: Option<PathBuf>,
    /// `MUSIC_E2E_AUTOPLAY=<row>` (1-based), only with `MUSIC_E2E_DUMP`.
    pub e2e_autoplay: Option<usize>,
    /// `MUSIC_LOG` filter, defaulting to [`DEFAULT_LOG_FILTER`].
    pub log_filter: String,
    /// `MUSIC_PERF=1`: frame timings and playback latency in the log
    /// (docs/testing.md §8). Off by default.
    pub perf: bool,
    /// `MUSIC_NO_SINGLE_INSTANCE=1`, honoured only for a temp data directory.
    pub no_single_instance: bool,
}

impl AppConfig {
    /// Parse the real process environment and this machine's paths.
    pub fn from_env() -> Self {
        Self::from_env_with(&|key| std::env::var(key).ok(), &SystemHost)
    }

    /// Parse through an injected environment reader against this machine's
    /// real paths. This is the pure-over-the-environment entry point used by
    /// tests and by any caller that supplies a synthetic environment.
    pub fn from_env_reader(env: &dyn Fn(&str) -> Option<String>) -> Self {
        Self::from_env_with(env, &SystemHost)
    }

    /// Parse through an injected environment reader and host.
    pub fn from_env_with(env: &dyn Fn(&str) -> Option<String>, host: &dyn ConfigHost) -> Self {
        let data_dir = resolve_data_dir(env, host);
        let e2e_dump = value(env, "MUSIC_E2E_DUMP").map(PathBuf::from);
        let perf = value(env, "MUSIC_PERF").as_deref() == Some("1");
        // `tools/perf.ps1` drives playback without the 100 ms snapshot writer,
        // so autoplay must also be accepted in perf mode.
        let e2e_autoplay = if e2e_dump.is_some() || perf {
            parse_autoplay(value(env, "MUSIC_E2E_AUTOPLAY").as_deref())
        } else {
            None
        };
        let no_single_instance = value(env, "MUSIC_NO_SINGLE_INSTANCE").as_deref() == Some("1")
            && data_dir
                .as_deref()
                .is_some_and(|dir| is_under(dir, &host.temp_dir()));
        let log_filter = value(env, "MUSIC_LOG").unwrap_or_else(|| DEFAULT_LOG_FILTER.to_owned());
        Self {
            data_dir,
            audio: parse_audio(value(env, "MUSIC_AUDIO").as_deref()),
            window_pos: parse_window_pos(value(env, "MUSIC_WINDOW_POS").as_deref()),
            e2e_dump,
            e2e_autoplay,
            log_filter,
            perf,
            no_single_instance,
        }
    }

    /// True when no writable data directory exists; saving is disabled.
    pub fn is_read_only(&self) -> bool {
        self.data_dir.is_none()
    }
}

/// Machine-specific inputs for [`AppConfig::from_env_with`].
pub trait ConfigHost {
    /// Directory containing the executable; relative paths resolve here.
    fn exe_dir(&self) -> PathBuf;
    /// `%LOCALAPPDATA%`.
    fn local_app_data(&self) -> Option<PathBuf>;
    /// Process temp directory (`%TEMP%`).
    fn temp_dir(&self) -> PathBuf;
    /// Create `dir` when needed and prove it accepts a file write.
    fn ensure_writable(&self, dir: &Path) -> bool;
}

/// Real machine paths and a real write probe.
pub struct SystemHost;

impl ConfigHost for SystemHost {
    fn exe_dir(&self) -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn local_app_data(&self) -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }

    fn temp_dir(&self) -> PathBuf {
        std::env::temp_dir()
    }

    fn ensure_writable(&self, dir: &Path) -> bool {
        if std::fs::create_dir_all(dir).is_err() {
            return false;
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let probe = dir.join(format!(
            ".music-rust-write-{}-{stamp}.tmp",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe)
        {
            Ok(_) => {
                let _ = std::fs::remove_file(&probe);
                true
            }
            Err(_) => false,
        }
    }
}

/// Candidate order from decisions.md T19 plus the final temp fallback.
fn resolve_data_dir(
    env: &dyn Fn(&str) -> Option<String>,
    host: &dyn ConfigHost,
) -> Option<PathBuf> {
    let exe_dir = host.exe_dir();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(raw) = value(env, "MUSIC_DATA_DIR") {
        let requested = PathBuf::from(raw);
        candidates.push(if requested.is_absolute() {
            requested
        } else {
            exe_dir.join(requested)
        });
    }
    candidates.push(exe_dir.join("data"));
    if let Some(local) = host.local_app_data() {
        candidates.push(local.join("music-rust").join("data"));
    }
    candidates.push(host.temp_dir().join("music-rust"));

    let mut seen: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        let key = normalize(&candidate);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        if host.ensure_writable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn value(env: &dyn Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    let raw = env(key)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_owned())
}

fn parse_audio(value: Option<&str>) -> AudioSinkKind {
    match value {
        Some(value) if value.eq_ignore_ascii_case("null") => AudioSinkKind::Null,
        _ => AudioSinkKind::Wasapi,
    }
}

fn parse_window_pos(value: Option<&str>) -> Option<(i32, i32)> {
    let (x, y) = value?.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

fn parse_autoplay(value: Option<&str>) -> Option<usize> {
    let row = value?.parse::<usize>().ok()?;
    (row > 0).then_some(row)
}

fn is_under(path: &Path, root: &Path) -> bool {
    normalize(path).starts_with(normalize(root))
}

fn normalize(path: &Path) -> PathBuf {
    std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests;
