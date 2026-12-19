use url::Url;

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Makes an untrusted name safe as a single path component on Windows,
/// Android and Unix. Never returns an empty string.
pub fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String =
        base.chars().map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c }).collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let mut name = if trimmed.is_empty() { "download".to_string() } else { trimmed.to_string() };
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if RESERVED.contains(&stem.as_str()) {
        name.insert(0, '_');
    }
    if name.len() > 180 {
        let mut cut = 180;
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        name.truncate(cut);
    }
    name
}

/// Picks a file name from `Content-Disposition`, falling back to the URL path.
pub fn suggest_filename(content_disposition: Option<&str>, url: &Url) -> String {
    if let Some(name) = content_disposition.and_then(parse_content_disposition) {
        return sanitize_filename(&name);
    }
    let last = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or("");
    let decoded = percent_decode(last);
    sanitize_filename(&decoded)
}

fn parse_content_disposition(value: &str) -> Option<String> {
    // RFC 6266: filename*=UTF-8''... wins over filename=...
    let mut plain = None;
    for part in value.split(';').map(str::trim) {
        if let Some(rest) = part.strip_prefix("filename*=") {
            if let Some((_, encoded)) = rest.split_once("''") {
                return Some(percent_decode(encoded));
            }
        } else if let Some(rest) = part.strip_prefix("filename=") {
            plain = Some(rest.trim_matches('"').to_string());
        }
    }
    plain
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(v) = u8::from_str_radix(hex, 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_paths_and_bad_characters() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("C:\\Windows\\a<b>.txt"), "a_b_.txt");
        assert_eq!(sanitize_filename("   "), "download");
        assert_eq!(sanitize_filename("..."), "download");
    }

    #[test]
    fn avoids_windows_reserved_names() {
        assert_eq!(sanitize_filename("con.txt"), "_con.txt");
        assert_eq!(sanitize_filename("NUL"), "_NUL");
    }

    #[test]
    fn prefers_extended_content_disposition() {
        let url = Url::parse("https://x.test/a/b.bin").unwrap();
        let name = suggest_filename(
            Some("attachment; filename=\"fallback.bin\"; filename*=UTF-8''%D9%81%D8%A7%DB%8C%D9%84.mp4"),
            &url,
        );
        assert_eq!(name, "فایل.mp4");
    }

    #[test]
    fn falls_back_to_url_segment() {
        let url = Url::parse("https://x.test/files/video%20one.mp4?token=1").unwrap();
        assert_eq!(suggest_filename(None, &url), "video one.mp4");
    }
}
