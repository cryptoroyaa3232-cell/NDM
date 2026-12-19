/// Why an extraction failed, in terms the UI can explain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureClass {
    LoginRequired,
    PrivateOrRestricted,
    Unavailable,
    RateLimited,
    UnsupportedUrl,
    Drm,
    Network,
    /// The extractor is probably out of date after a site change.
    ExtractorBroken,
    Other,
}

/// Maps yt-dlp's stderr text to a failure class. Matching is deliberately
/// conservative: unknown text becomes [`FailureClass::Other`].
pub fn classify_failure(stderr: &str) -> FailureClass {
    let s = stderr.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| s.contains(n));
    if has(&["drm protected", "drm-protected", "this video is drm"]) {
        FailureClass::Drm
    } else if has(&["rate-limit", "rate limit", "http error 429", "too many requests"]) {
        FailureClass::RateLimited
    } else if has(&["login required", "log in", "sign in", "cookies", "authentication"]) {
        FailureClass::LoginRequired
    } else if has(&[
        "private",
        "restricted",
        "not available in your country",
        "age-restricted",
        "members-only",
        "forbidden",
    ]) {
        FailureClass::PrivateOrRestricted
    } else if has(&["unsupported url", "no suitable extractor"]) {
        FailureClass::UnsupportedUrl
    } else if has(&[
        "video unavailable",
        "has been removed",
        "does not exist",
        "http error 404",
        "not found",
        "no video",
    ]) {
        FailureClass::Unavailable
    } else if has(&["unable to extract", "unable to download webpage", "please report this issue", "json"]) {
        FailureClass::ExtractorBroken
    } else if has(&["timed out", "connection", "name or service not known", "network is unreachable", "getaddrinfo"]) {
        FailureClass::Network
    } else {
        FailureClass::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_common_failures() {
        assert_eq!(classify_failure("ERROR: [Instagram] x: Login required"), FailureClass::LoginRequired);
        assert_eq!(classify_failure("ERROR: This video is private"), FailureClass::PrivateOrRestricted);
        assert_eq!(classify_failure("ERROR: Unsupported URL: https://x"), FailureClass::UnsupportedUrl);
        assert_eq!(classify_failure("HTTP Error 429: Too Many Requests"), FailureClass::RateLimited);
        assert_eq!(
            classify_failure("ERROR: unable to extract video data; please report this issue"),
            FailureClass::ExtractorBroken
        );
        assert_eq!(classify_failure("ERROR: This video is DRM protected"), FailureClass::Drm);
        assert_eq!(classify_failure("something odd"), FailureClass::Other);
    }
}
