use super::*;
use std::path::PathBuf;

#[test]
fn marker_is_exactly_eight_spaces() {
    assert_eq!(MARKER.len(), 8);
    assert_eq!(MARKER, "        ");
}

#[test]
fn parses_title_and_all_artist_names() {
    let body = r#"{
        "data": {
            "title": "一如年少模样",
            "artists": [{"name":"陈鸿宇"},{"name":" cooperating artist "}],
            "score": 100
        }
    }"#
    .as_bytes();
    assert_eq!(
        parse_response(body).unwrap(),
        IdentifiedSong {
            title: "一如年少模样".to_owned(),
            artist: "陈鸿宇, cooperating artist".to_owned(),
        }
    );
}

#[test]
fn missing_title_is_a_clean_no_match() {
    assert!(parse_response(br#"{"data":{"artists":[{"name":"x"}]}}"#).is_err());
    assert!(parse_response(br#"{"data":null}"#).is_err());
}

#[test]
fn malformed_json_is_reported() {
    assert!(parse_response(b"<html>error</html>").is_err());
}

#[test]
fn maps_rate_limit_and_unreadable_audio_errors() {
    assert!(http_error(429, b"").to_string().contains("频繁"));
    let body = br#"{"statusMessage":"Couldn't hear enough music in this audio to identify it."}"#;
    assert!(http_error(422, body)
        .to_string()
        .contains("Couldn't hear enough music"));
    assert!(http_error(503, b"").to_string().contains("暂时不可用"));
    assert!(http_error(403, b"<html></html>")
        .to_string()
        .contains("拒绝"));
    assert!(http_error(404, b"").to_string().contains("HTTP 404"));
}

#[test]
fn maps_supported_extensions_to_audio_mime_types() {
    assert_eq!(mime_type(Path::new("song.mp3")), "audio/mpeg");
    assert_eq!(mime_type(Path::new("song.wav")), "audio/wav");
    assert_eq!(mime_type(Path::new("song.wma")), "audio/x-ms-wma");
    assert_eq!(mime_type(Path::new("song.bin")), "application/octet-stream");
    assert_eq!(mime_type(&PathBuf::from("SONG.MP3")), "audio/mpeg");
}

#[test]
fn identify_rejects_empty_files_before_network() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let error = AhaClient::new().identify(file.path()).unwrap_err();
    assert!(error.to_string().contains("为空"));
}

#[test]
fn identify_rejects_files_above_the_quick_upload_limit() {
    let file = tempfile::NamedTempFile::new().unwrap();
    file.as_file().set_len(MAX_UPLOAD_BYTES + 1).unwrap();
    let error = AhaClient::new().identify(file.path()).unwrap_err();
    assert!(error.to_string().contains("99 MiB"));
}

#[test]
fn identify_reports_missing_files() {
    let directory = tempfile::tempdir().unwrap();
    let error = AhaClient::new()
        .identify(&directory.path().join("missing.mp3"))
        .unwrap_err();
    assert!(error.to_string().contains("无法读取歌曲文件"));
}
