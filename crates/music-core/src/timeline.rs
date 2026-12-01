//! `TrackId` normalization and the total order shared by every view
//! (decisions.md §4.1 and §4.2).

use std::borrow::Cow;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use unicode_normalization::UnicodeNormalization;

use crate::model::{Track, TrackId, TrackProblem};

/// Windows `MAX_PATH` margin: beyond this the verbatim prefix is put back when
/// opening a file (decisions.md §4.1 step 3).
const LONG_PATH_THRESHOLD: usize = 240;

/// Build the normalized index key for `path`.
///
/// Steps, in order: make absolute → strip `\\?\` / `\\?\UNC\` → unify
/// separators to `\` and remove the trailing separator → NFC → full lowercase.
pub fn normalize_id(path: &Path) -> TrackId {
    let absolute = match std::path::absolute(path) {
        Ok(absolute) => absolute,
        Err(_) => path.to_path_buf(),
    };
    let raw = match absolute.to_str() {
        Some(text) => Cow::Borrowed(text),
        None => {
            tracing::warn!("path is not valid UTF-8; using lossy form for its TrackId");
            Cow::Owned(absolute.to_string_lossy().into_owned())
        }
    };

    let stripped = strip_verbatim_prefix(&raw);
    let unified = stripped.replace('/', "\\");
    let collapsed = collapse_segments(&unified);
    let without_trailing = collapsed.trim_end_matches('\\');
    let nfc: String = without_trailing.nfc().collect();
    let lower: String = nfc.chars().flat_map(char::to_lowercase).collect();
    TrackId(lower)
}

/// The path used to open `track`: re-add the verbatim prefix for long paths.
pub fn path_for_open(track: &Track) -> PathBuf {
    let path = track.path.as_str();
    if path.chars().count() <= LONG_PATH_THRESHOLD || path.starts_with("\\\\?\\") {
        return PathBuf::from(path);
    }
    if let Some(rest) = path.strip_prefix("\\\\") {
        PathBuf::from(format!("\\\\?\\UNC\\{rest}"))
    } else {
        PathBuf::from(format!("\\\\?\\{path}"))
    }
}

/// Collation key: NFC → half-width forms → lowercase; compare as code points.
pub fn sort_key(text: &str) -> String {
    text.nfc()
        .map(to_halfwidth)
        .flat_map(char::to_lowercase)
        .collect()
}

/// Total order for the song table (decisions.md §4.2).
///
/// Missing rows always come last, empty artist/album values come after
/// non-empty ones, unknown durations/sizes come last, and `TrackId` ascending
/// breaks every remaining tie. `dir == "desc"` only reverses the primary key.
pub fn compare_tracks(a: &Track, b: &Track, key: &str, dir: &str) -> Ordering {
    let descending = dir.eq_ignore_ascii_case("desc");
    match (is_missing(a), is_missing(b)) {
        (true, true) => {}
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }

    let primary = match key {
        "artist" => compare_text(&a.artist, &b.artist, descending),
        "duration" => compare_optional_u64(a.duration_ms, b.duration_ms, descending),
        "size" => compare_optional_u64(a.size_bytes, b.size_bytes, descending),
        // Unknown keys fall back to the default column.
        _ => compare_text(&a.title, &b.title, descending),
    };
    primary.then_with(|| a.id.cmp(&b.id))
}

fn is_missing(track: &Track) -> bool {
    track.problem == Some(TrackProblem::Missing)
}

fn compare_text(a: &str, b: &str, descending: bool) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            let order = sort_key(a).cmp(&sort_key(b));
            if descending {
                order.reverse()
            } else {
                order
            }
        }
    }
}

fn compare_optional_u64(a: Option<u64>, b: Option<u64>, descending: bool) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => {
            if descending {
                b.cmp(&a)
            } else {
                a.cmp(&b)
            }
        }
    }
}

fn strip_verbatim_prefix(path: &str) -> Cow<'_, str> {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        Cow::Owned(format!(r"\\{rest}"))
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        Cow::Borrowed(rest)
    } else {
        Cow::Borrowed(path)
    }
}

/// Resolve `.` and `..` lexically and drop duplicate separators. The input has
/// already had `/` replaced with `\`.
fn collapse_segments(path: &str) -> String {
    let (root, rest) = split_root(path);
    let mut segments: Vec<&str> = Vec::new();
    for segment in rest.split('\\') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let joined = segments.join("\\");
    if joined.is_empty() {
        root
    } else if root.is_empty() {
        joined
    } else {
        format!("{root}\\{joined}")
    }
}

/// Split `C:` / `\\server\share` from the remaining segments.
fn split_root(path: &str) -> (String, &str) {
    if let Some(unc) = path.strip_prefix("\\\\") {
        let mut parts = unc.splitn(3, '\\');
        let server = parts.next().unwrap_or_default();
        let share = parts.next().unwrap_or_default();
        let rest = parts.next().unwrap_or_default();
        (format!("\\\\{server}\\{share}"), rest)
    } else if path.len() >= 2 && path.as_bytes()[1] == b':' {
        let (root, rest) = path.split_at(2);
        (root.to_string(), rest.trim_start_matches('\\'))
    } else {
        (String::new(), path)
    }
}

fn to_halfwidth(c: char) -> char {
    match c {
        '\u{3000}' => ' ',
        '\u{FF01}'..='\u{FF5E}' => ((c as u32 - 0xFEE0) as u8) as char,
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Track, TrackProblem};
    use std::collections::BTreeMap;

    fn id(path: &str) -> String {
        normalize_id(Path::new(path)).0
    }

    fn track(id: &str, title: &str, artist: &str, duration: Option<u64>) -> Track {
        Track {
            id: TrackId(id.to_string()),
            path: format!(r"C:\Music\{id}.mp3"),
            title: title.to_string(),
            artist: artist.to_string(),
            album: String::new(),
            duration_ms: duration,
            size_bytes: None,
            problem: None,
            added_seq: 0,
        }
    }

    fn missing(id: &str, title: &str) -> Track {
        Track {
            problem: Some(TrackProblem::Missing),
            ..track(id, title, "", None)
        }
    }

    #[test]
    fn track_id_case_is_folded() {
        let cases = [
            (r"C:\Music\A.mp3", r"c:\music\a.mp3"),
            (r"c:\MUSIC\a.MP3", r"c:\music\a.mp3"),
            (r"C:\Music\ÄÖÜ.mp3", r"c:\music\äöü.mp3"),
        ];
        for (input, expected) in cases {
            assert_eq!(id(input), expected, "case folding failed for {input}");
        }
    }

    #[test]
    fn track_id_long_path_reaches_beyond_240_chars() {
        let long_path = format!(r"C:\Music\{}.mp3", "a".repeat(300));
        let normalized = normalize_id(Path::new(&long_path));
        assert!(normalized.0.chars().count() > LONG_PATH_THRESHOLD);
        assert_eq!(normalized.0, long_path.to_lowercase());

        let short = track("short", "Short", "", Some(1_000));
        assert_eq!(path_for_open(&short), PathBuf::from(short.path.clone()));

        let long_track = Track {
            path: long_path.clone(),
            ..short.clone()
        };
        assert_eq!(
            path_for_open(&long_track),
            PathBuf::from(format!("\\\\?\\{long_path}"))
        );

        let long_unc = format!(r"\\server\share\{}.mp3", "b".repeat(300));
        let long_unc_track = Track {
            path: long_unc.clone(),
            ..short.clone()
        };
        assert_eq!(
            path_for_open(&long_unc_track),
            PathBuf::from(format!(
                "\\\\?\\UNC\\{}",
                long_unc.strip_prefix("\\\\").unwrap()
            ))
        );

        let verbs = format!("\\\\?\\{long_path}");
        let already_verbatim = Track {
            path: verbs.clone(),
            ..short
        };
        assert_eq!(path_for_open(&already_verbatim), PathBuf::from(verbs));
    }

    #[test]
    fn track_id_nfc_and_nfd_are_equal() {
        let cases = [
            ("C:\\Music\\Caf\u{00E9}.mp3", "C:\\Music\\Cafe\u{0301}.mp3"),
            ("C:\\Music\\Å.mp3", "C:\\Music\\A\u{030A}.mp3"),
        ];
        for (nfc, nfd) in cases {
            assert_eq!(id(nfc), id(nfd), "NFC/NFD differ for {nfc}");
        }
        assert_eq!(id("C:\\Music\\Caf\u{00E9}.mp3"), "c:\\music\\café.mp3");
    }

    #[test]
    fn track_id_does_not_resolve_junction_looking_paths() {
        let cases = [
            (r"C:\Music\link\a.mp3", r"C:\Music\real\a.mp3"),
            (r"C:\Music\junction\a.mp3", r"C:\Music\actual\a.mp3"),
        ];
        for (link, real) in cases {
            assert_ne!(id(link), id(real), "junction path was resolved: {link}");
        }
        assert_eq!(
            id(r"C:\Music\JUNCTION\a.mp3"),
            id(r"C:\Music\junction\a.mp3")
        );
    }

    #[test]
    fn track_id_nested_folders_stay_distinct() {
        let parent = id(r"C:\Music\a.mp3");
        let nested = id(r"C:\Music\Sub\a.mp3");
        let deep = id(r"C:\Music\Sub\Deeper\a.mp3");
        assert_ne!(parent, nested);
        assert_ne!(nested, deep);
        assert!(nested.starts_with(&id(r"C:\Music\Sub")));
        assert!(deep.starts_with(&id(r"C:\Music\Sub")));
        assert!(!parent.starts_with(&nested));
    }

    #[test]
    fn track_id_strips_unc_and_verbatim_prefixes() {
        let cases = [
            (r"\\Server\Share\Music\A.mp3", r"\\server\share\music\a.mp3"),
            (
                r"\\?\UNC\Server\Share\Music\A.mp3",
                r"\\server\share\music\a.mp3",
            ),
            (r"\\?\C:\Music\A.mp3", r"c:\music\a.mp3"),
        ];
        for (input, expected) in cases {
            assert_eq!(id(input), expected);
        }
    }

    #[test]
    fn track_id_removes_trailing_separator() {
        let cases = [
            (r"C:\Music\", r"c:\music"),
            (r"C:\Music", r"c:\music"),
            (r"C:\", r"c:"),
            (r"\\Server\Share\", r"\\server\share"),
        ];
        for (input, expected) in cases {
            assert_eq!(id(input), expected);
        }
    }

    #[test]
    fn track_id_collapses_dot_segments() {
        let cases = [
            (r"C:\Music\.\Sub\..\a.mp3", r"c:\music\a.mp3"),
            (r"C:\Music\Sub\..\a.mp3", r"c:\music\a.mp3"),
            (r"C:\Music\.\a.mp3", r"c:\music\a.mp3"),
            (r"C:\Music\a.mp3\.", r"c:\music\a.mp3"),
        ];
        for (input, expected) in cases {
            assert_eq!(id(input), expected);
        }
        // Rootless input is reachable through the helper directly.
        assert_eq!(collapse_segments(r"a\.\b\..\c"), r"a\c");
        assert_eq!(collapse_segments(r"..\..\a"), "a");
    }

    #[test]
    fn track_id_hardlink_style_duplicates_stay_distinct() {
        // v1 deliberately does not merge by inode (decisions.md §4.1 step 5).
        let cases = [
            (r"C:\Music\a.mp3", r"C:\Music\a - copy.mp3"),
            (r"C:\Music\a.mp3", r"D:\Mirror\a.mp3"),
        ];
        for (first, second) in cases {
            assert_ne!(id(first), id(second));
        }
    }

    #[test]
    fn track_id_relative_paths_become_absolute() {
        let cases = [r"music\rust\a.mp3", r".\music\rust\a.mp3"];
        for input in cases {
            let normalized = id(input);
            assert!(
                Path::new(&normalized).is_absolute(),
                "not absolute: {normalized}"
            );
            assert!(normalized.ends_with(r"\music\rust\a.mp3"));
            assert!(!normalized.contains(r"\..\"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn track_id_non_utf8_file_name_is_lossy() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;

        let name = OsString::from_wide(&[b'A' as u16, 0xD800, b'.' as u16, b'm' as u16]);
        let path = PathBuf::from(r"C:\Music").join(name);
        let normalized = normalize_id(&path);
        assert!(normalized.0.contains('\u{FFFD}'));
        assert!(normalized.0.starts_with(r"c:\music\a"));
    }

    #[test]
    fn track_id_duplicate_add_is_deduped() {
        let spellings = [
            r"C:\Music\A.mp3",
            r"c:\music\a.mp3",
            r"C:\Music\.\a.mp3",
            r"C:\Music\Sub\..\a.mp3",
            r"\\?\C:\Music\A.mp3",
        ];
        let mut seen = BTreeMap::new();
        for spelling in spellings {
            *seen.entry(normalize_id(Path::new(spelling))).or_insert(0) += 1;
        }
        assert_eq!(seen.len(), 1);
        assert_eq!(seen.keys().next().unwrap().0, r"c:\music\a.mp3");
        assert_eq!(seen.values().next().unwrap(), &5);
    }

    #[test]
    fn normalize_id_falls_back_when_making_absolute_fails() {
        // An empty path makes `std::path::absolute` fail; the raw path is kept.
        assert_eq!(normalize_id(Path::new("")).0, "");
    }

    #[test]
    fn sort_key_folds_width_and_case() {
        let cases = [
            ("ＡＢＣ", "abc"),
            ("Caf\u{00E9}", "café"),
            ("Cafe\u{0301}", "café"),
            ("Ａ　Ｂ", "a b"),
            ("abc", "abc"),
        ];
        for (input, expected) in cases {
            assert_eq!(sort_key(input), expected, "sort_key({input})");
        }
    }

    #[test]
    fn compare_tracks_puts_missing_rows_last() {
        let normal = track("a", "Zulu", "", Some(1));
        let gone = missing("z", "Alpha");
        assert_eq!(
            compare_tracks(&gone, &normal, "title", "asc"),
            Ordering::Greater
        );
        assert_eq!(
            compare_tracks(&normal, &gone, "title", "asc"),
            Ordering::Less
        );
        assert_eq!(
            compare_tracks(&gone, &gone, "title", "asc"),
            Ordering::Equal
        );
        assert_eq!(
            compare_tracks(&gone, &missing("a", "Alpha"), "title", "asc"),
            Ordering::Greater
        );
    }

    #[test]
    fn compare_tracks_orders_title_artist_duration_and_size() {
        let alpha = Track {
            size_bytes: Some(3_000),
            ..track("a", "Alpha", "Zed", Some(2_000))
        };
        let beta = Track {
            size_bytes: Some(1_000),
            ..track("b", "beta", "amy", Some(1_000))
        };
        let empty_artist = track("c", "Gamma", "", Some(3_000));
        let no_duration = track("d", "Delta", "Bob", None);

        assert_eq!(
            compare_tracks(&alpha, &beta, "title", "asc"),
            Ordering::Less
        );
        assert_eq!(compare_tracks(&alpha, &beta, "title", "asc"), {
            sort_key("Alpha").cmp(&sort_key("beta"))
        });
        assert_eq!(
            compare_tracks(&beta, &alpha, "title", "desc"),
            Ordering::Less
        );

        assert_eq!(
            compare_tracks(&alpha, &beta, "artist", "asc"),
            Ordering::Greater
        );
        assert_eq!(
            compare_tracks(&empty_artist, &alpha, "artist", "asc"),
            Ordering::Greater
        );
        assert_eq!(
            compare_tracks(
                &empty_artist,
                &track("e", "Epsilon", "", Some(4_000)),
                "artist",
                "asc"
            ),
            Ordering::Less
        );
        assert_eq!(
            compare_tracks(&alpha, &empty_artist, "artist", "desc"),
            Ordering::Less
        );

        assert_eq!(
            compare_tracks(&beta, &alpha, "duration", "asc"),
            Ordering::Less
        );
        assert_eq!(
            compare_tracks(&alpha, &beta, "duration", "desc"),
            Ordering::Less
        );
        assert_eq!(
            compare_tracks(&no_duration, &alpha, "duration", "asc"),
            Ordering::Greater
        );
        assert_eq!(
            compare_tracks(&alpha, &no_duration, "duration", "desc"),
            Ordering::Less
        );
        assert_eq!(
            compare_tracks(
                &no_duration,
                &track("e", "Echo", "", None),
                "duration",
                "asc"
            ),
            Ordering::Less
        );

        // File size follows the same "unknown last, descending reverses only
        // known values" rule as duration.
        assert_eq!(compare_tracks(&beta, &alpha, "size", "asc"), Ordering::Less);
        assert_eq!(
            compare_tracks(&alpha, &beta, "size", "desc"),
            Ordering::Less
        );
        assert_eq!(
            compare_tracks(&no_duration, &alpha, "size", "asc"),
            Ordering::Greater
        );
        assert_eq!(
            compare_tracks(&alpha, &no_duration, "size", "desc"),
            Ordering::Less
        );
    }

    #[test]
    fn compare_tracks_breaks_ties_by_track_id() {
        let first = track("a", "Same", "Same", Some(1_000));
        let second = track("b", "same", "same", Some(1_000));
        assert_eq!(
            compare_tracks(&first, &second, "title", "asc"),
            Ordering::Less
        );
        assert_eq!(
            compare_tracks(&second, &first, "title", "desc"),
            Ordering::Greater,
            "TrackId tie-break stays ascending even in desc order"
        );
        assert_eq!(
            compare_tracks(&first, &second, "artist", "desc"),
            Ordering::Less
        );
        assert_eq!(
            compare_tracks(&first, &second, "duration", "desc"),
            Ordering::Less
        );
        assert_eq!(
            compare_tracks(&first, &second, "size", "desc"),
            Ordering::Less
        );
        assert_eq!(
            compare_tracks(&first, &second, "unknown-column", "asc"),
            Ordering::Less,
            "unknown sort keys fall back to title"
        );
        assert_eq!(
            compare_tracks(&first, &first.clone(), "title", "asc"),
            Ordering::Equal
        );
    }
}
