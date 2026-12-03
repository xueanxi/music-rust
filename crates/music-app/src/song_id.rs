//! AHA Music quick identification.
//!
//! Probe evidence (2026-12-03): `POST https://aha-music.com/identify` accepts a
//! multipart `sample` plus a `marker` containing exactly eight ASCII spaces.
//! The anonymous quick path needs no cookie, CSRF token or polling.

use std::fmt;
use std::path::Path;

use music_platform::{HttpClient, HttpError};
use serde_json::Value;

pub const IDENTIFY_URL: &str = "https://aha-music.com/identify";
/// AHA's browser client sends this exact value; the server rejects other values.
pub const MARKER: &str = "        ";
/// The web client's quick-upload limit (99 MiB).
pub const MAX_UPLOAD_BYTES: u64 = 99 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentifiedSong {
    pub title: String,
    pub artist: String,
}

#[derive(Debug)]
pub struct SongIdError(String);

impl SongIdError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for SongIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SongIdError {}

impl From<HttpError> for SongIdError {
    fn from(error: HttpError) -> Self {
        Self(error.to_string())
    }
}

#[derive(Default)]
pub struct AhaClient;

impl AhaClient {
    pub fn new() -> Self {
        Self
    }

    pub fn identify(&self, path: &Path) -> Result<IdentifiedSong, SongIdError> {
        let metadata = std::fs::metadata(path)
            .map_err(|error| SongIdError::new(format!("无法读取歌曲文件：{error}")))?;
        if metadata.len() == 0 {
            return Err(SongIdError::new("歌曲文件为空".to_owned()));
        }
        if metadata.len() > MAX_UPLOAD_BYTES {
            return Err(SongIdError::new(
                "歌曲超过 99 MiB，暂不支持在线识别".to_owned(),
            ));
        }
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("clip.webm");
        let response = HttpClient::new().post_multipart_file(
            IDENTIFY_URL,
            &[
                ("marker", MARKER),
                ("origin", "upload"),
                ("filename", file_name),
            ],
            "sample",
            "clip.webm",
            mime_type(path),
            path,
        )?;
        if response.status != 200 {
            return Err(http_error(response.status, &response.body));
        }
        parse_response(&response.body)
    }
}

fn mime_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "wma" => "audio/x-ms-wma",
        _ => "application/octet-stream",
    }
}

fn parse_response(body: &[u8]) -> Result<IdentifiedSong, SongIdError> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|_| SongIdError::new("识别服务响应格式错误".to_owned()))?;
    let data = value
        .get("data")
        .ok_or_else(|| SongIdError::new("没有识别出匹配歌曲".to_owned()))?;
    let title = data
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .ok_or_else(|| SongIdError::new("没有识别出匹配歌曲".to_owned()))?;
    let artist = data
        .get("artists")
        .and_then(Value::as_array)
        .map(|artists| {
            artists
                .iter()
                .filter_map(|artist| artist.get("name").and_then(Value::as_str))
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    Ok(IdentifiedSong {
        title: title.to_owned(),
        artist,
    })
}

fn http_error(status: u16, body: &[u8]) -> SongIdError {
    match status {
        429 => SongIdError::new("识别请求过于频繁，请稍后再试".to_owned()),
        403 => SongIdError::new("识别服务拒绝了请求".to_owned()),
        400 | 422 => {
            let message = serde_json::from_slice::<Value>(body)
                .ok()
                .and_then(|value| {
                    value
                        .get("statusMessage")
                        .or_else(|| value.get("message"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| "无法从这段音频中识别歌曲".to_owned());
            SongIdError::new(message)
        }
        500..=599 => SongIdError::new("识别服务暂时不可用，请稍后再试".to_owned()),
        _ => SongIdError::new(format!("识别服务返回 HTTP {status}")),
    }
}

#[cfg(test)]
mod tests;
