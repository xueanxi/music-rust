use super::*;

#[test]
fn splits_https_urls_with_and_without_paths() {
    assert_eq!(
        split_https_url("https://aha-music.com/identify").unwrap(),
        ("aha-music.com".to_owned(), "/identify".to_owned())
    );
    assert_eq!(
        split_https_url("https://aha-music.com").unwrap(),
        ("aha-music.com".to_owned(), "/".to_owned())
    );
    assert!(split_https_url("http://aha-music.com").is_err());
    assert!(split_https_url("https:///identify").is_err());
}

#[test]
fn header_values_cannot_inject_new_lines_or_quotes() {
    assert_eq!(escape_header_value("a\r\nb\"c"), "abc");
}

#[test]
fn multipart_file_part_precedes_marker_field() {
    let (prefix, suffix) = multipart_parts(
        "boundary",
        &[("marker", "        ")],
        "sample",
        "clip.webm",
        "audio/mpeg",
    );
    assert!(prefix.contains("name=\"sample\"; filename=\"clip.webm\""));
    assert!(suffix.contains("name=\"marker\"\r\n\r\n        \r\n"));
    assert!(suffix.ends_with("--boundary--\r\n"));
}
