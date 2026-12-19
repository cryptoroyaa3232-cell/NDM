use nova_download_core::DownloadError;
use nova_ytdlp_bridge::{BridgeError, FailureClass};

/// Every failure the UI must be able to explain. `code()` is stable and is
/// the key the apps use for localized text.
#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("this source is not supported for media download")]
    UnsupportedSource,
    #[error("login with an authorised account is required for this content")]
    LoginRequired,
    #[error("this content is private or access is restricted")]
    PrivateOrRestricted,
    #[error("the content is unavailable (removed or link expired)")]
    Unavailable,
    #[error("the service is temporarily rate limiting requests")]
    RateLimited,
    #[error("this content is protected by DRM and cannot be downloaded")]
    Drm,
    #[error("the stream is encrypted; encrypted HLS is not supported yet")]
    EncryptedStream,
    #[error("live streams are not supported")]
    LiveStream,
    #[error("the selected quality is not available")]
    QualityUnavailable,
    #[error("the audio stream could not be downloaded")]
    AudioStreamMissing,
    #[error("the video stream is incomplete: {0}")]
    VideoStreamIncomplete(String),
    #[error("combining audio and video failed: {0}")]
    MuxFailed(String),
    #[error("the source changed and continuing is not safe: {0}")]
    SourceChanged(String),
    #[error("the site extractor is broken or outdated: {0}")]
    ExtractorBroken(String),
    #[error("the file failed validation: {0}")]
    ValidationFailed(String),
    #[error("required tool is missing or failed: {0}")]
    Tool(String),
    #[error("invalid manifest: {0}")]
    BadManifest(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("operation cancelled")]
    Cancelled,
    #[error("download error: {0}")]
    Download(DownloadError),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

impl MediaError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnsupportedSource => "unsupported_source",
            Self::LoginRequired => "login_required",
            Self::PrivateOrRestricted => "private_or_restricted",
            Self::Unavailable => "unavailable",
            Self::RateLimited => "rate_limited",
            Self::Drm => "drm",
            Self::EncryptedStream => "encrypted_stream",
            Self::LiveStream => "live_stream",
            Self::QualityUnavailable => "quality_unavailable",
            Self::AudioStreamMissing => "audio_stream_missing",
            Self::VideoStreamIncomplete(_) => "video_stream_incomplete",
            Self::MuxFailed(_) => "mux_failed",
            Self::SourceChanged(_) => "source_changed",
            Self::ExtractorBroken(_) => "extractor_broken",
            Self::ValidationFailed(_) => "validation_failed",
            Self::Tool(_) => "tool_error",
            Self::BadManifest(_) => "bad_manifest",
            Self::Network(_) => "network",
            Self::Cancelled => "cancelled",
            Self::Download(_) => "download_error",
            Self::Io(_) => "io",
        }
    }

    /// Persian text for the error table in spec section 13.11.6.
    pub fn message_fa(&self) -> &'static str {
        match self {
            Self::UnsupportedSource => "این منبع از دریافت رسانه پشتیبانی نمی‌کند",
            Self::LoginRequired => "برای این محتوا ورود با حساب مجاز لازم است",
            Self::PrivateOrRestricted => "این محتوا خصوصی است یا دسترسی آن محدود شده است",
            Self::Unavailable => "محتوا در دسترس نیست یا لینک منقضی شده است",
            Self::RateLimited => "سرویس درخواست‌ها را موقتاً محدود کرده است",
            Self::Drm => "این محتوا محافظت‌شده (DRM) است و قابل دریافت نیست",
            Self::EncryptedStream => "این جریان رمزگذاری‌شده است و هنوز پشتیبانی نمی‌شود",
            Self::LiveStream => "پخش زنده هنوز پشتیبانی نمی‌شود",
            Self::QualityUnavailable => "کیفیت انتخاب‌شده در دسترس نیست",
            Self::AudioStreamMissing => "جریان صوتی دریافت نشد",
            Self::VideoStreamIncomplete(_) => "جریان ویدیویی ناقص است",
            Self::MuxFailed(_) => "ترکیب رسانه ناموفق بود",
            Self::SourceChanged(_) => "منبع تغییر کرده و ادامه دانلود امن نیست",
            Self::ExtractorBroken(_) => "استخراج‌گر این سایت موقتاً کار نمی‌کند؛ منتظر به‌روزرسانی باشید",
            Self::ValidationFailed(_) => "فایل نهایی اعتبارسنجی نشد و منتشر نمی‌شود",
            Self::Tool(_) => "ابزار لازم (FFmpeg/yt-dlp) در دسترس نیست",
            Self::BadManifest(_) => "فایل مانیفست نامعتبر یا ناقص است",
            Self::Network(_) => "خطای شبکه",
            Self::Cancelled => "عملیات لغو شد",
            Self::Download(_) => "خطا در دریافت فایل",
            Self::Io(_) => "خطای فایل/دیسک",
        }
    }
}

impl From<DownloadError> for MediaError {
    fn from(e: DownloadError) -> Self {
        match e {
            DownloadError::Cancelled => Self::Cancelled,
            DownloadError::SourceChanged(m) => Self::SourceChanged(m),
            DownloadError::Truncated { expected, received } => {
                Self::VideoStreamIncomplete(format!("received {received} of {expected} bytes"))
            }
            DownloadError::HttpStatus { status: 401 | 403 } => Self::PrivateOrRestricted,
            DownloadError::HttpStatus { status: 404 | 410 } => Self::Unavailable,
            DownloadError::HttpStatus { status: 429 } => Self::RateLimited,
            DownloadError::Network(e) => Self::Network(e.to_string()),
            other => Self::Download(other),
        }
    }
}

impl From<BridgeError> for MediaError {
    fn from(e: BridgeError) -> Self {
        match e {
            BridgeError::Cancelled => Self::Cancelled,
            BridgeError::BinaryMissing(p) => Self::Tool(format!("yt-dlp not found at {}", p.display())),
            BridgeError::BinaryHashMismatch { .. } => Self::Tool("yt-dlp binary does not match the pinned hash".into()),
            BridgeError::InvalidUrl(_) => Self::UnsupportedSource,
            BridgeError::Timeout(d) => Self::Network(format!("extractor timed out after {d:?}")),
            BridgeError::Failed { class, message } => match class {
                FailureClass::LoginRequired => Self::LoginRequired,
                FailureClass::PrivateOrRestricted => Self::PrivateOrRestricted,
                FailureClass::Unavailable => Self::Unavailable,
                FailureClass::RateLimited => Self::RateLimited,
                FailureClass::UnsupportedUrl => Self::UnsupportedSource,
                FailureClass::Drm => Self::Drm,
                FailureClass::Network => Self::Network(message),
                FailureClass::ExtractorBroken | FailureClass::Other => Self::ExtractorBroken(message),
            },
            BridgeError::InvalidJson(m) => Self::ExtractorBroken(m),
            BridgeError::OutputTooLarge(n) => Self::ExtractorBroken(format!("output exceeded {n} bytes")),
            BridgeError::Spawn(e) => Self::Tool(e.to_string()),
            BridgeError::Io(e) => Self::Io(e),
        }
    }
}
