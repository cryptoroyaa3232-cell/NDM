//! Privacy helpers: what leaves the device is only what the chosen feature needs.

use url::Url;

/// A link without anything private in it: no user name or password, no query string (tokens live there), no
/// fragment. The host and the path stay, because they are what tells a file's kind and source.
pub fn redact_url(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(mut u) => {
            let _ = u.set_username("");
            let _ = u.set_password(None);
            u.set_query(None);
            u.set_fragment(None);
            let s = u.to_string();
            s.chars().take(300).collect()
        }
        Err(_) => raw.chars().take(60).collect::<String>() + "…",
    }
}

/// Removes every occurrence of the API key from a text (error details, logs).
pub fn scrub(text: &str, key: &str) -> String {
    if key.len() < 8 {
        return text.to_string();
    }
    text.replace(key, "[key]")
}

/// Limits text from outside (file names, errors) before it goes into a prompt.
pub fn clip(text: &str, max: usize) -> String {
    let t: String = text.chars().filter(|c| !c.is_control() || *c == ' ').collect();
    t.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_lose_credentials_query_and_fragment() {
        assert_eq!(
            redact_url("https://user:pw@files.example.com/a/b.zip?token=SECRET&x=1#frag"),
            "https://files.example.com/a/b.zip"
        );
        assert_eq!(redact_url("ftp://u:p@h/x?y"), "ftp://h/x");
    }

    #[test]
    fn the_key_is_scrubbed_from_text() {
        assert_eq!(scrub("bad key AIzaSyABCDEFG123 here", "AIzaSyABCDEFG123"), "bad key [key] here");
        assert_eq!(scrub("short", "k"), "short");
    }
}
