use std::collections::HashMap;
use std::path::{Path, PathBuf};

use music_platform::AudioSinkKind;
use tempfile::TempDir;

use super::{normalize, AppConfig, ConfigHost, DEFAULT_LOG_FILTER};

#[derive(Clone)]
struct Paths {
    exe: PathBuf,
    local: PathBuf,
    temp: PathBuf,
    abs: PathBuf,
}

impl Paths {
    fn exe_data(&self) -> PathBuf {
        self.exe.join("data")
    }

    fn exe_rel(&self) -> PathBuf {
        self.exe.join("relative-data")
    }

    fn local_data(&self) -> PathBuf {
        self.local.join("music-rust").join("data")
    }

    fn temp_data(&self) -> PathBuf {
        self.temp.join("music-rust")
    }
}

fn test_paths() -> (TempDir, Paths) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let paths = Paths {
        exe: root.join("exe"),
        local: root.join("local-app-data"),
        temp: root.join("os-temp"),
        abs: root.join("absolute-data"),
    };
    (dir, paths)
}

struct FakeHost {
    paths: Paths,
    writable: Vec<PathBuf>,
}

impl ConfigHost for FakeHost {
    fn exe_dir(&self) -> PathBuf {
        self.paths.exe.clone()
    }

    fn local_app_data(&self) -> Option<PathBuf> {
        Some(self.paths.local.clone())
    }

    fn temp_dir(&self) -> PathBuf {
        self.paths.temp.clone()
    }

    fn ensure_writable(&self, dir: &Path) -> bool {
        let key = normalize(dir);
        self.writable.iter().any(|path| normalize(path) == key)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WantDir {
    ExeData,
    ExeRel,
    EnvAbs,
    LocalData,
    TempData,
    None,
}

struct Case {
    name: &'static str,
    env: Vec<(&'static str, String)>,
    writable: Vec<usize>,
    want_dir: WantDir,
    audio: AudioSinkKind,
    window_pos: Option<(i32, i32)>,
    want_dump: bool,
    autoplay: Option<usize>,
    log_filter: &'static str,
    no_single_instance: bool,
}

const EXE_DATA: usize = 0;
const EXE_REL: usize = 1;
const ABS: usize = 2;
const LOCAL: usize = 3;
const TEMP: usize = 4;

fn cases(paths: &Paths) -> Vec<Case> {
    vec![
        Case {
            name: "default exe data dir",
            env: Vec::new(),
            writable: vec![EXE_DATA],
            want_dir: WantDir::ExeData,
            audio: AudioSinkKind::Wasapi,
            window_pos: None,
            want_dump: false,
            autoplay: None,
            log_filter: DEFAULT_LOG_FILTER,
            no_single_instance: false,
        },
        Case {
            name: "relative MUSIC_DATA_DIR resolves against the executable",
            env: vec![("MUSIC_DATA_DIR", "relative-data".to_owned())],
            writable: vec![EXE_DATA, EXE_REL],
            want_dir: WantDir::ExeRel,
            audio: AudioSinkKind::Wasapi,
            window_pos: None,
            want_dump: false,
            autoplay: None,
            log_filter: DEFAULT_LOG_FILTER,
            no_single_instance: false,
        },
        Case {
            name: "absolute MUSIC_DATA_DIR is used verbatim",
            env: vec![("MUSIC_DATA_DIR", paths.abs.display().to_string())],
            writable: vec![EXE_DATA, ABS],
            want_dir: WantDir::EnvAbs,
            audio: AudioSinkKind::Wasapi,
            window_pos: None,
            want_dump: false,
            autoplay: None,
            log_filter: DEFAULT_LOG_FILTER,
            no_single_instance: false,
        },
        Case {
            name: "unwritable MUSIC_DATA_DIR falls back to exe data",
            env: vec![("MUSIC_DATA_DIR", paths.abs.display().to_string())],
            writable: vec![EXE_DATA],
            want_dir: WantDir::ExeData,
            audio: AudioSinkKind::Wasapi,
            window_pos: None,
            want_dump: false,
            autoplay: None,
            log_filter: DEFAULT_LOG_FILTER,
            no_single_instance: false,
        },
        Case {
            name: "unwritable exe data falls back to LOCALAPPDATA",
            env: Vec::new(),
            writable: vec![LOCAL],
            want_dir: WantDir::LocalData,
            audio: AudioSinkKind::Wasapi,
            window_pos: None,
            want_dump: false,
            autoplay: None,
            log_filter: DEFAULT_LOG_FILTER,
            no_single_instance: false,
        },
        Case {
            name: "temp is the last writable fallback",
            env: Vec::new(),
            writable: vec![TEMP],
            want_dir: WantDir::TempData,
            audio: AudioSinkKind::Wasapi,
            window_pos: None,
            want_dump: false,
            autoplay: None,
            log_filter: DEFAULT_LOG_FILTER,
            no_single_instance: false,
        },
        Case {
            name: "no writable directory means read-only",
            env: Vec::new(),
            writable: Vec::new(),
            want_dir: WantDir::None,
            audio: AudioSinkKind::Wasapi,
            window_pos: None,
            want_dump: false,
            autoplay: None,
            log_filter: DEFAULT_LOG_FILTER,
            no_single_instance: false,
        },
        Case {
            name: "MUSIC_AUDIO=null selects the null sink",
            env: vec![("MUSIC_AUDIO", "null".to_owned())],
            writable: vec![EXE_DATA],
            want_dir: WantDir::ExeData,
            audio: AudioSinkKind::Null,
            window_pos: None,
            want_dump: false,
            autoplay: None,
            log_filter: DEFAULT_LOG_FILTER,
            no_single_instance: false,
        },
        Case {
            name: "valid MUSIC_WINDOW_POS with negative x",
            env: vec![("MUSIC_WINDOW_POS", "-3000,0".to_owned())],
            writable: vec![EXE_DATA],
            want_dir: WantDir::ExeData,
            audio: AudioSinkKind::Wasapi,
            window_pos: Some((-3000, 0)),
            want_dump: false,
            autoplay: None,
            log_filter: DEFAULT_LOG_FILTER,
            no_single_instance: false,
        },
        Case {
            name: "invalid MUSIC_WINDOW_POS is ignored",
            env: vec![("MUSIC_WINDOW_POS", "left,top".to_owned())],
            writable: vec![EXE_DATA],
            want_dir: WantDir::ExeData,
            audio: AudioSinkKind::Wasapi,
            window_pos: None,
            want_dump: false,
            autoplay: None,
            log_filter: DEFAULT_LOG_FILTER,
            no_single_instance: false,
        },
        Case {
            name: "e2e dump/autoplay/log and temp-only single instance switch",
            env: vec![
                ("MUSIC_DATA_DIR", paths.temp_data().display().to_string()),
                (
                    "MUSIC_E2E_DUMP",
                    paths.abs.join("snapshot.json").display().to_string(),
                ),
                ("MUSIC_E2E_AUTOPLAY", "3".to_owned()),
                ("MUSIC_LOG", "debug".to_owned()),
                ("MUSIC_NO_SINGLE_INSTANCE", "1".to_owned()),
            ],
            writable: vec![EXE_DATA, TEMP],
            want_dir: WantDir::TempData,
            audio: AudioSinkKind::Wasapi,
            window_pos: None,
            want_dump: true,
            autoplay: Some(3),
            log_filter: "debug",
            no_single_instance: true,
        },
        Case {
            name: "autoplay needs a dump and single-instance switch needs temp",
            env: vec![
                ("MUSIC_E2E_AUTOPLAY", "3".to_owned()),
                ("MUSIC_NO_SINGLE_INSTANCE", "1".to_owned()),
                ("MUSIC_LOG", "   ".to_owned()),
            ],
            writable: vec![EXE_DATA],
            want_dir: WantDir::ExeData,
            audio: AudioSinkKind::Wasapi,
            window_pos: None,
            want_dump: false,
            autoplay: None,
            log_filter: DEFAULT_LOG_FILTER,
            no_single_instance: false,
        },
    ]
}

fn expected_dir(want: WantDir, paths: &Paths) -> Option<PathBuf> {
    match want {
        WantDir::ExeData => Some(paths.exe_data()),
        WantDir::ExeRel => Some(paths.exe_rel()),
        WantDir::EnvAbs => Some(paths.abs.clone()),
        WantDir::LocalData => Some(paths.local_data()),
        WantDir::TempData => Some(paths.temp_data()),
        WantDir::None => None,
    }
}

fn writable_paths(paths: &Paths, indexes: &[usize]) -> Vec<PathBuf> {
    indexes
        .iter()
        .map(|index| match *index {
            EXE_DATA => paths.exe_data(),
            EXE_REL => paths.exe_rel(),
            ABS => paths.abs.clone(),
            LOCAL => paths.local_data(),
            TEMP => paths.temp_data(),
            _ => unreachable!("unknown candidate index"),
        })
        .collect()
}

#[test]
fn config_table_covers_twelve_environment_combinations() {
    let (_dir, paths) = test_paths();
    let table = cases(&paths);
    assert_eq!(table.len(), 12, "the table must stay at twelve cases");
    for case in table {
        let env: HashMap<&str, String> = case.env.iter().map(|(k, v)| (*k, v.clone())).collect();
        let reader = |key: &str| env.get(key).cloned();
        let host = FakeHost {
            paths: paths.clone(),
            writable: writable_paths(&paths, &case.writable),
        };
        let config = AppConfig::from_env_with(&reader, &host);
        assert_eq!(
            config.data_dir,
            expected_dir(case.want_dir, &paths),
            "{}: data dir",
            case.name
        );
        assert_eq!(config.audio, case.audio, "{}: audio", case.name);
        assert_eq!(
            config.window_pos, case.window_pos,
            "{}: window pos",
            case.name
        );
        assert_eq!(
            config.e2e_dump.is_some(),
            case.want_dump,
            "{}: dump",
            case.name
        );
        assert_eq!(
            config.e2e_autoplay, case.autoplay,
            "{}: autoplay",
            case.name
        );
        assert_eq!(
            config.log_filter, case.log_filter,
            "{}: log filter",
            case.name
        );
        assert_eq!(
            config.no_single_instance, case.no_single_instance,
            "{}: single instance switch",
            case.name
        );
        assert_eq!(config.is_read_only(), case.want_dir == WantDir::None);
    }
}

#[test]
fn parse_edge_cases_are_rejected() {
    let (_dir, paths) = test_paths();
    let host = FakeHost {
        paths: paths.clone(),
        writable: vec![paths.exe_data(), paths.temp_data(), paths.abs.clone()],
    };
    let env = |key: &str| match key {
        "MUSIC_E2E_DUMP" => Some(paths.abs.join("dump.json").display().to_string()),
        "MUSIC_E2E_AUTOPLAY" => Some("0".to_owned()),
        "MUSIC_WINDOW_POS" => Some("1,2,3".to_owned()),
        "MUSIC_AUDIO" => Some("NULL".to_owned()),
        "MUSIC_DATA_DIR" => Some("  ".to_owned()),
        _ => None,
    };
    let config = AppConfig::from_env_with(&env, &host);
    assert_eq!(config.e2e_autoplay, None, "row 0 is not a valid row");
    assert_eq!(config.window_pos, None, "extra component is invalid");
    assert_eq!(
        config.audio,
        AudioSinkKind::Null,
        "audio is case-insensitive"
    );
    assert_eq!(
        config.data_dir,
        Some(paths.exe_data()),
        "blank data dir is treated as absent"
    );

    for value in ["-1", "x", "", " 3 "] {
        let env = |key: &str| match key {
            "MUSIC_E2E_DUMP" => Some("dump.json".to_owned()),
            "MUSIC_E2E_AUTOPLAY" => Some(value.to_owned()),
            _ => None,
        };
        let config = AppConfig::from_env_with(&env, &host);
        let expected = value.trim().parse::<usize>().ok().filter(|row| *row > 0);
        assert_eq!(config.e2e_autoplay, expected, "autoplay value {value:?}");
    }

    let env = |key: &str| match key {
        "MUSIC_PERF" => Some("1".to_owned()),
        "MUSIC_E2E_AUTOPLAY" => Some("3".to_owned()),
        _ => None,
    };
    let config = AppConfig::from_env_with(&env, &host);
    assert_eq!(
        config.e2e_autoplay,
        Some(3),
        "perf runs may autoplay without a snapshot file"
    );

    for value in ["", "1", "1,", ",2", "2147483648,0"] {
        let env = |key: &str| match key {
            "MUSIC_WINDOW_POS" => Some(value.to_owned()),
            _ => None,
        };
        let config = AppConfig::from_env_with(&env, &host);
        assert_eq!(config.window_pos, None, "window value {value:?}");
    }
}
