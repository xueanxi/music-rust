//! Error types for every port boundary (architecture.md §3), with the
//! user-facing Chinese wording from ui.md §7.

use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum DecodeError {
    #[error("无法播放：不支持的格式（{0}）")]
    UnsupportedFormat(String),
    #[error("无法播放：文件已损坏（{0}）")]
    Corrupt(String),
    #[error("无法播放：文件意外结束")]
    UnexpectedEof,
    #[error("无法播放：文件不完整")]
    Truncated,
    #[error("无法播放：无法读取文件（{0}）")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("音频设备不可用：{0}")]
    DeviceUnavailable(String),
    #[error("音频设备已断开")]
    DeviceInvalidated,
    #[error("音频输出尚未启动")]
    NotStarted,
    #[error("音频输出失败：{0}")]
    Other(String),
}

#[derive(Debug, Error)]
pub enum MetaError {
    #[error("没有标签信息")]
    NoTag,
    #[error("标签信息已损坏：{0}")]
    Corrupt(String),
    #[error("无法读取标签：{0}")]
    Io(#[from] std::io::Error),
}

/// Failure while writing edited title/artist back into the original file.
#[derive(Debug, Error)]
pub enum TagWriteError {
    #[error("该格式不支持修改标签（{0}）")]
    Unsupported(String),
    #[error("标签信息已损坏：{0}")]
    Corrupt(String),
    /// The container's length field cannot represent this text.
    #[error("标签文本过长")]
    TextTooLong,
    #[error("无法写入标签：{0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Error)]
pub enum WalkError {
    #[error("无法访问文件夹：{}", .0.display())]
    PermissionDenied(PathBuf),
    #[error("路径过长：{}", .0.display())]
    TooLong(PathBuf),
    #[error("目录链接成环：{}", .0.display())]
    LinkLoop(PathBuf),
    #[error("读取失败：{}（{error}）", .0.display(), error = .1)]
    Io(PathBuf, std::io::Error),
}

#[derive(Debug, Error)]
pub enum RepoError {
    #[error("数据文件读取失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("数据文件格式损坏：{0}")]
    Parse(#[from] serde_json::Error),
    #[error("曲库保存失败，改动可能在退出后丢失")]
    Write,
    #[error("数据文件版本过高（{0}），已进入只读模式")]
    VersionUnsupported(u32),
}

#[derive(Debug, Error)]
pub enum ScanError {
    #[error("扫描已取消")]
    Cancelled,
    #[error("目录扫描失败：{0}")]
    Walk(#[from] WalkError),
    #[error("扫描线程异常结束")]
    Join,
    #[error("扫描结果通道已关闭")]
    ChannelClosed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_errors_use_user_facing_wording() {
        assert_eq!(DecodeError::Truncated.to_string(), "无法播放：文件不完整");
        assert!(DecodeError::UnsupportedFormat("wav".into())
            .to_string()
            .starts_with("无法播放："));
        assert!(DecodeError::UnexpectedEof
            .to_string()
            .starts_with("无法播放："));
        assert!(DecodeError::Corrupt("bad frame".into())
            .to_string()
            .starts_with("无法播放："));
        assert!(DecodeError::Io(std::io::Error::other("denied"))
            .to_string()
            .starts_with("无法播放："));
    }

    #[test]
    fn audio_and_meta_errors_use_user_facing_wording() {
        assert_eq!(AudioError::DeviceInvalidated.to_string(), "音频设备已断开");
        assert!(AudioError::DeviceUnavailable("no endpoint".into())
            .to_string()
            .starts_with("音频设备不可用"));
        assert_eq!(AudioError::NotStarted.to_string(), "音频输出尚未启动");
        assert!(AudioError::Other("x".into())
            .to_string()
            .starts_with("音频输出失败"));

        assert_eq!(MetaError::NoTag.to_string(), "没有标签信息");
        assert!(MetaError::Corrupt("id3".into())
            .to_string()
            .starts_with("标签信息已损坏"));
        assert!(MetaError::Io(std::io::Error::other("x"))
            .to_string()
            .starts_with("无法读取标签"));
    }

    #[test]
    fn tag_write_errors_use_user_facing_wording() {
        assert_eq!(
            TagWriteError::Unsupported("ogg".into()).to_string(),
            "该格式不支持修改标签（ogg）"
        );
        assert!(TagWriteError::Corrupt("id3".into())
            .to_string()
            .starts_with("标签信息已损坏"));
        assert_eq!(TagWriteError::TextTooLong.to_string(), "标签文本过长");
        assert!(TagWriteError::Io(std::io::Error::other("denied"))
            .to_string()
            .starts_with("无法写入标签"));
    }

    #[test]
    fn walk_and_repo_errors_use_user_facing_wording() {
        let path = PathBuf::from(r"C:\Music");
        assert!(WalkError::PermissionDenied(path.clone())
            .to_string()
            .starts_with("无法访问文件夹"));
        assert!(WalkError::TooLong(path.clone())
            .to_string()
            .starts_with("路径过长"));
        assert!(WalkError::LinkLoop(path.clone())
            .to_string()
            .starts_with("目录链接成环"));
        assert!(WalkError::Io(path, std::io::Error::other("x"))
            .to_string()
            .starts_with("读取失败"));

        assert_eq!(
            RepoError::Write.to_string(),
            "曲库保存失败，改动可能在退出后丢失"
        );
        assert!(RepoError::VersionUnsupported(2)
            .to_string()
            .starts_with("数据文件版本过高"));
    }

    #[test]
    fn scan_errors_use_user_facing_wording() {
        assert_eq!(ScanError::Cancelled.to_string(), "扫描已取消");
        assert_eq!(ScanError::Join.to_string(), "扫描线程异常结束");
        assert_eq!(ScanError::ChannelClosed.to_string(), "扫描结果通道已关闭");
        let walk = WalkError::TooLong(PathBuf::from("x"));
        assert!(ScanError::Walk(walk)
            .to_string()
            .starts_with("目录扫描失败"));
    }
}
