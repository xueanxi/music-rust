//! Minimal synchronous HTTPS upload built on Windows WinHTTP.
//!
//! The app only needs multipart uploads to the public AHA Music identify
//! endpoint. Using the OS TLS stack keeps the Rust dependency tree and resident
//! set small; callers run this client on a worker thread so UI frames never
//! block.

use std::ffi::c_void;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::ptr;

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts, WinHttpWriteData, INTERNET_DEFAULT_HTTPS_PORT,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const COPY_BUFFER_BYTES: usize = 64 * 1024;
const RESOLVE_TIMEOUT_MS: i32 = 30_000;
const CONNECT_TIMEOUT_MS: i32 = 30_000;
const SEND_TIMEOUT_MS: i32 = 120_000;
const RECEIVE_TIMEOUT_MS: i32 = 120_000;

#[derive(Debug)]
pub struct HttpError(String);

impl HttpError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HttpError {}

#[derive(Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Stateless WinHTTP client. A new session is used per request.
#[derive(Default)]
pub struct HttpClient;

impl HttpClient {
    pub fn new() -> Self {
        Self
    }

    pub fn post_multipart_file(
        &self,
        url: &str,
        fields: &[(&str, &str)],
        file_field: &str,
        file_name: &str,
        content_type: &str,
        path: &Path,
    ) -> Result<HttpResponse, HttpError> {
        let boundary = format!("----music-rust-{}-{}", std::process::id(), unique_nonce());
        let (prefix, suffix) =
            multipart_parts(&boundary, fields, file_field, file_name, content_type);
        let file = File::open(path)
            .map_err(|error| HttpError::new(format!("无法读取歌曲文件：{error}")))?;
        let metadata = file
            .metadata()
            .map_err(|error| HttpError::new(format!("无法读取歌曲文件：{error}")))?;
        let total = (prefix.len() as u64)
            .checked_add(metadata.len())
            .and_then(|length| length.checked_add(suffix.len() as u64))
            .ok_or_else(|| HttpError::new("歌曲文件过大".to_owned()))?;
        if total > u32::MAX as u64 {
            return Err(HttpError::new("歌曲文件过大".to_owned()));
        }

        let body = MultipartBody {
            prefix: prefix.as_bytes(),
            file,
            suffix: suffix.as_bytes(),
        };
        let all_headers = [
            (
                "Content-Type".to_owned(),
                format!("multipart/form-data; boundary={boundary}"),
            ),
            (
                "Accept".to_owned(),
                "application/json, text/html;q=0.9, */*;q=0.8".to_owned(),
            ),
        ];
        let header_refs = all_headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect::<Vec<_>>();
        self.send(url, &header_refs, body)
    }

    fn send(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        mut body: MultipartBody<'_>,
    ) -> Result<HttpResponse, HttpError> {
        let (host, object_name) = split_https_url(url)?;
        let session = Session::open()?;
        let connection = Connection::connect(&session, &host)?;
        let request = Request::open(&connection, "POST", &object_name)?;

        let mut request_headers = vec![
            ("User-Agent".to_owned(), "music-rust/0.1".to_owned()),
            ("Accept".to_owned(), "*/*".to_owned()),
        ];
        request_headers.extend(
            headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        let header_block = request_headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}\r\n"))
            .collect::<String>();
        let header_block = header_block.encode_utf16().collect::<Vec<_>>();
        unsafe { WinHttpAddRequestHeaders(request.0, &header_block, WINHTTP_ADDREQ_FLAG_ADD) }
            .map_err(|error| HttpError::new(format!("设置请求头失败：{error}")))?;

        let total = body.prefix.len() as u64 + body.file_len()? + body.suffix.len() as u64;
        if total > u32::MAX as u64 {
            return Err(HttpError::new("歌曲文件过大".to_owned()));
        }
        unsafe {
            WinHttpSendRequest(
                request.0,
                None,
                Some(body.prefix.as_ptr().cast()),
                body.prefix.len() as u32,
                total as u32,
                0,
            )
        }
        .map_err(|error| HttpError::new(format!("发送请求失败：{error}")))?;
        let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
        loop {
            let read = body
                .file
                .read(&mut buffer)
                .map_err(|error| HttpError::new(format!("读取歌曲文件失败：{error}")))?;
            if read == 0 {
                break;
            }
            write_all(&request, &buffer[..read])?;
        }
        write_all(&request, body.suffix)?;

        unsafe { WinHttpReceiveResponse(request.0, ptr::null_mut()) }
            .map_err(|error| HttpError::new(format!("接收响应失败：{error}")))?;
        let status = status_code(&request)?;
        let mut response = Vec::new();
        let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
        loop {
            let mut read = 0u32;
            unsafe {
                WinHttpReadData(
                    request.0,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    &mut read,
                )
            }
            .map_err(|error| HttpError::new(format!("读取响应失败：{error}")))?;
            if read == 0 {
                break;
            }
            if response.len() + read as usize > MAX_RESPONSE_BYTES {
                return Err(HttpError::new("识别服务响应过大".to_owned()));
            }
            response.extend_from_slice(&buffer[..read as usize]);
        }
        Ok(HttpResponse {
            status,
            body: response,
        })
    }
}

struct MultipartBody<'a> {
    prefix: &'a [u8],
    file: File,
    suffix: &'a [u8],
}

impl MultipartBody<'_> {
    fn file_len(&self) -> Result<u64, HttpError> {
        self.file
            .metadata()
            .map(|metadata| metadata.len())
            .map_err(|error| HttpError::new(format!("无法读取歌曲文件：{error}")))
    }
}

fn multipart_parts(
    boundary: &str,
    fields: &[(&str, &str)],
    file_field: &str,
    file_name: &str,
    content_type: &str,
) -> (String, String) {
    let prefix = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {content_type}\r\n\r\n",
        escape_header_value(file_field),
        escape_header_value(file_name)
    );
    let mut suffix = String::from("\r\n");
    for (name, value) in fields {
        suffix.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{value}\r\n",
            escape_header_value(name)
        ));
    }
    suffix.push_str(&format!("--{boundary}--\r\n"));
    (prefix, suffix)
}

struct Session(*mut c_void);

impl Session {
    fn open() -> Result<Self, HttpError> {
        let agent = to_wide("music-rust/0.1");
        let handle = unsafe {
            WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        };
        if handle.is_null() {
            return Err(HttpError::new(format!(
                "初始化网络失败：{}",
                io::Error::last_os_error()
            )));
        }
        unsafe {
            WinHttpSetTimeouts(
                handle,
                RESOLVE_TIMEOUT_MS,
                CONNECT_TIMEOUT_MS,
                SEND_TIMEOUT_MS,
                RECEIVE_TIMEOUT_MS,
            )
        }
        .map_err(|error| HttpError::new(format!("设置网络超时失败：{error}")))?;
        Ok(Self(handle))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

struct Connection(*mut c_void);

impl Connection {
    fn connect(session: &Session, host: &str) -> Result<Self, HttpError> {
        let host = to_wide(host);
        let handle = unsafe {
            WinHttpConnect(
                session.0,
                PCWSTR(host.as_ptr()),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            )
        };
        if handle.is_null() {
            return Err(HttpError::new(format!(
                "连接识别服务失败：{}",
                io::Error::last_os_error()
            )));
        }
        Ok(Self(handle))
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

struct Request(*mut c_void);

impl Request {
    fn open(connection: &Connection, method: &str, object_name: &str) -> Result<Self, HttpError> {
        let method = to_wide(method);
        let object_name = to_wide(object_name);
        let version = to_wide("HTTP/1.1");
        let handle = unsafe {
            WinHttpOpenRequest(
                connection.0,
                PCWSTR(method.as_ptr()),
                PCWSTR(object_name.as_ptr()),
                PCWSTR(version.as_ptr()),
                PCWSTR::null(),
                ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        };
        if handle.is_null() {
            return Err(HttpError::new(format!(
                "创建识别请求失败：{}",
                io::Error::last_os_error()
            )));
        }
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS.to_ne_bytes();
        unsafe {
            WinHttpSetOption(
                Some(handle.cast_const()),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&policy),
            )
        }
        .map_err(|error| HttpError::new(format!("设置重定向失败：{error}")))?;
        Ok(Self(handle))
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn write_all(request: &Request, mut bytes: &[u8]) -> Result<(), HttpError> {
    while !bytes.is_empty() {
        let mut written = 0u32;
        let length = bytes.len().min(u32::MAX as usize) as u32;
        unsafe { WinHttpWriteData(request.0, Some(bytes.as_ptr().cast()), length, &mut written) }
            .map_err(|error| HttpError::new(format!("上传歌曲失败：{error}")))?;
        if written == 0 {
            return Err(HttpError::new("上传歌曲失败：连接已关闭".to_owned()));
        }
        bytes = &bytes[written as usize..];
    }
    Ok(())
}

fn status_code(request: &Request) -> Result<u16, HttpError> {
    let mut status = 0u32;
    let mut length = std::mem::size_of::<u32>() as u32;
    let mut index = 0u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut length,
            &mut index,
        )
    }
    .map_err(|error| HttpError::new(format!("读取响应状态失败：{error}")))?;
    u16::try_from(status).map_err(|_| HttpError::new("识别服务响应状态无效".to_owned()))
}

fn split_https_url(url: &str) -> Result<(String, String), HttpError> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| HttpError::new("识别服务地址必须使用 HTTPS".to_owned()))?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = authority
        .split(':')
        .next()
        .filter(|host| !host.is_empty())
        .ok_or_else(|| HttpError::new("识别服务地址无效".to_owned()))?;
    let object_name = if path.is_empty() {
        "/".to_owned()
    } else {
        format!("/{path}")
    };
    Ok((host.to_owned(), object_name))
}

fn to_wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn escape_header_value(value: &str) -> String {
    value.replace(['\r', '\n', '"'], "")
}

fn unique_nonce() -> u128 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "http/tests.rs"]
mod tests;
