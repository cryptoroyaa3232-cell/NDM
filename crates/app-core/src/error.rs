use nova_download_core::DownloadError;
use nova_media_engine::MediaError;
use serde::{Deserialize, Serialize};

/// Error shape the UI understands: stable code plus both languages.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppError {
    pub code: String,
    pub message: String,
    pub message_fa: String,
}

impl AppError {
    pub fn other(code: &str, message: impl Into<String>) -> Self {
        let message = message.into();
        Self { code: code.into(), message_fa: message.clone(), message }
    }
}

impl AppError {
    /// The server wants a user name and password; the UI asks for them and tries again.
    pub fn auth_required() -> Self {
        Self {
            code: "auth_required".into(),
            message: "This server asks for a user name and password".into(),
            message_fa: "این سرور نام کاربری و رمز عبور می‌خواهد".into(),
        }
    }
}

impl From<MediaError> for AppError {
    fn from(e: MediaError) -> Self {
        Self { code: e.code().into(), message: e.to_string(), message_fa: e.message_fa().into() }
    }
}

impl From<DownloadError> for AppError {
    fn from(e: DownloadError) -> Self {
        if matches!(e, DownloadError::HttpStatus { status: 401 }) {
            return Self::auth_required();
        }
        MediaError::from(e).into()
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        MediaError::Io(e).into()
    }
}
