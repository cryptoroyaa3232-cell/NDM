//! What an address probably is, judged from its path alone (the spider never downloads files to find out).

use url::Url;

/// Extensions of pages that are followed. An address without an extension is a page too.
const PAGE_EXTS: [&str; 15] =
    ["html", "htm", "xhtml", "shtml", "php", "php3", "php4", "php5", "asp", "aspx", "jsp", "jspx", "cfm", "cgi", "do"];

/// Files every page drags along that nobody wants in a download list. They are listed only when asked for by name.
const NOISE_EXTS: [&str; 14] =
    ["css", "js", "mjs", "map", "json", "xml", "rss", "atom", "ico", "woff", "woff2", "ttf", "otf", "eot"];

const IMAGE_EXTS: [&str; 11] = ["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg", "avif", "tif", "tiff", "heic"];

/// Last path segment, percent-decoded the way a browser shows it.
pub fn file_name(url: &Url) -> String {
    nova_download_core::suggest_filename(None, url)
}

/// Lower-case extension of the last path segment; empty when there is none.
pub fn extension(url: &Url) -> String {
    let last = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or("");
    match last.rsplit_once('.') {
        Some((stem, ext))
            if !stem.is_empty() && (1..=10).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            ext.to_ascii_lowercase()
        }
        _ => String::new(),
    }
}

/// A link that leads to another page of the site (to be followed) rather than to a file.
pub fn is_page_like(url: &Url) -> bool {
    let ext = extension(url);
    url.path().ends_with('/') || ext.is_empty() || PAGE_EXTS.contains(&ext.as_str())
}

pub fn is_noise(ext: &str) -> bool {
    NOISE_EXTS.contains(&ext)
}

/// `image`, `video`, `audio`, `archive`, `document`, `program` or `other`: the groups the UI offers as filters.
pub fn kind_of(ext: &str) -> &'static str {
    if IMAGE_EXTS.contains(&ext) {
        return "image";
    }
    match ext {
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "flv" | "wmv" | "m4v" | "3gp" | "mpg" | "mpeg" | "ogv" | "ts" => {
            "video"
        }
        "mp3" | "m4a" | "aac" | "flac" | "wav" | "ogg" | "opus" | "wma" | "aiff" | "mka" => "audio",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "iso" | "cab" | "tgz" | "zst" => "archive",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "epub" | "csv" | "rtf" | "odt" | "mobi" => {
            "document"
        }
        "exe" | "msi" | "apk" | "dmg" | "deb" | "rpm" | "appimage" | "msix" | "pkg" | "jar" => "program",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn extensions_come_from_the_last_path_segment_only() {
        assert_eq!(extension(&u("https://a.com/x/y.JPG?v=1.2")), "jpg");
        assert_eq!(extension(&u("https://a.com/v1.2/file")), "");
        assert_eq!(extension(&u("https://a.com/.htaccess")), "");
        assert_eq!(extension(&u("https://a.com/a.tar.gz")), "gz");
        assert_eq!(extension(&u("https://a.com/")), "");
    }

    #[test]
    fn pages_are_html_like_or_extensionless() {
        assert!(is_page_like(&u("https://a.com/")));
        assert!(is_page_like(&u("https://a.com/blog/post")));
        assert!(is_page_like(&u("https://a.com/index.php?id=3")));
        assert!(is_page_like(&u("https://a.com/dir.v2/")));
        assert!(!is_page_like(&u("https://a.com/a.zip")));
        assert!(!is_page_like(&u("https://a.com/photo.jpg")));
    }

    #[test]
    fn kinds_and_noise() {
        assert_eq!(kind_of("png"), "image");
        assert_eq!(kind_of("mkv"), "video");
        assert_eq!(kind_of("pdf"), "document");
        assert_eq!(kind_of("exe"), "program");
        assert_eq!(kind_of("xyz"), "other");
        assert!(is_noise("css") && is_noise("js") && !is_noise("pdf"));
    }
}
