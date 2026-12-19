//! Link extraction from HTML.
//!
//! A full HTML parser is not needed to find addresses: a tolerant tag scanner reads every start tag, its
//! attributes (quoted or not, with character references decoded) and skips comments, `<script>` and `<style>`
//! bodies. Broken markup produces fewer links, never a panic.

use url::Url;

/// One address found on a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub url: Url,
    /// Embedded in the page (an image, a video, a `download` link) rather than a link to another page.
    pub resource: bool,
}

struct Tag {
    name: String,
    attrs: Vec<(String, String)>,
}

impl Tag {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// Decodes the character references that show up in addresses (`&amp;` above all).
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let decoded = rest.find(';').filter(|e| *e <= 10).and_then(|e| {
            let name = &rest[1..e];
            let ch = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => name
                    .strip_prefix('#')
                    .and_then(|n| match n.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok(),
                        None => n.parse::<u32>().ok(),
                    })
                    .and_then(char::from_u32),
            }?;
            Some((ch, e + 1))
        });
        match decoded {
            Some((ch, used)) => {
                out.push(ch);
                rest = &rest[used..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn parse_tag(src: &str, mut i: usize) -> (Option<Tag>, usize) {
    // `i` points just after '<'.
    let bytes = src.as_bytes();
    let start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/' {
        i += 1;
    }
    let name = src[start..i].to_ascii_lowercase();
    let mut attrs = Vec::new();
    loop {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            return (None, i);
        }
        if bytes[i] == b'>' {
            return (Some(Tag { name, attrs }), i + 1);
        }
        let ks = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        let key = src[ks..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let vs = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                value = decode_entities(&src[vs..i.min(bytes.len())]);
                i = (i + 1).min(bytes.len());
            } else {
                let vs = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                value = decode_entities(&src[vs..i]);
            }
        }
        if !key.is_empty() {
            attrs.push((key, value));
        }
    }
}

fn scan(html: &str) -> Vec<Tag> {
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut tags = Vec::new();
    let mut i = 0;
    while let Some(off) = html[i..].find('<') {
        i += off + 1;
        if html[i..].starts_with("!--") {
            i = html[i..].find("-->").map_or(html.len(), |e| i + e + 3);
            continue;
        }
        match bytes.get(i) {
            Some(c) if c.is_ascii_alphabetic() => {}
            _ => continue,
        }
        let (tag, next) = parse_tag(html, i);
        i = next;
        let Some(tag) = tag else { break };
        if matches!(tag.name.as_str(), "script" | "style") {
            let close = format!("</{}", tag.name);
            i = lower[i..].find(&close).map_or(html.len(), |e| i + e);
        }
        tags.push(tag);
    }
    tags
}

/// The `srcset` candidate with the highest resolution (`2x`, `1600w`); thumbnails of the same picture are skipped.
fn best_srcset(value: &str) -> Option<&str> {
    value
        .split(',')
        .filter_map(|c| {
            let mut it = c.split_whitespace();
            let url = it.next()?;
            let weight = it.next().and_then(|d| d.trim_end_matches(['w', 'x']).parse::<f32>().ok()).unwrap_or(1.0);
            Some((url, weight))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(u, _)| u)
}

fn refresh_target(content: &str) -> Option<&str> {
    let lower = content.to_ascii_lowercase();
    let at = lower.find("url=")?;
    Some(content[at + 4..].trim().trim_matches(['"', '\'']))
}

/// Every http(s) address the page links to or embeds, resolved against the page (or its `<base>`), without
/// fragments, in document order and without duplicates.
pub fn extract_links(html: &str, page_url: &Url) -> Vec<Link> {
    let tags = scan(html);
    let base = tags
        .iter()
        .find(|t| t.name == "base")
        .and_then(|t| t.attr("href"))
        .and_then(|h| page_url.join(h.trim()).ok())
        .unwrap_or_else(|| page_url.clone());
    let mut out: Vec<Link> = Vec::new();
    let mut push = |raw: &str, resource: bool| {
        let raw = raw.trim();
        if raw.is_empty() || raw.starts_with('#') {
            return;
        }
        let Ok(mut url) = base.join(raw) else { return };
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return;
        }
        url.set_fragment(None);
        if !out.iter().any(|l| l.url == url) {
            out.push(Link { url, resource });
        }
    };
    for tag in &tags {
        let a = |n: &str| tag.attr(n);
        match tag.name.as_str() {
            "a" | "area" => {
                if let Some(h) = a("href") {
                    push(h, tag.attr("download").is_some());
                }
            }
            "img" => {
                for n in ["src", "data-src", "data-original", "data-lazy-src"] {
                    if let Some(v) = a(n) {
                        push(v, true);
                    }
                }
                for n in ["srcset", "data-srcset"] {
                    if let Some(v) = a(n).and_then(best_srcset) {
                        push(v, true);
                    }
                }
            }
            "source" | "video" | "audio" | "embed" | "track" => {
                for n in ["src", "poster"] {
                    if let Some(v) = a(n) {
                        push(v, true);
                    }
                }
                if let Some(v) = a("srcset").and_then(best_srcset) {
                    push(v, true);
                }
            }
            "object" => {
                if let Some(v) = a("data") {
                    push(v, true);
                }
            }
            "iframe" | "frame" => {
                if let Some(v) = a("src") {
                    push(v, false);
                }
            }
            "meta" if a("http-equiv").is_some_and(|v| v.eq_ignore_ascii_case("refresh")) => {
                if let Some(v) = a("content").and_then(refresh_target) {
                    push(v, false);
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(html: &str) -> Vec<(String, bool)> {
        let page = Url::parse("https://example.com/dir/page.html").unwrap();
        extract_links(html, &page).into_iter().map(|l| (l.url.to_string(), l.resource)).collect()
    }

    #[test]
    fn finds_anchors_images_and_resolves_relative_addresses() {
        let got = links(
            r#"<a href="a.html">x</a> <a href='/root.zip'>z</a> <img src=pic.jpg alt=x>
               <a href="../up.pdf#page=2">p</a> <a href="https://other.org/f.mp3">m</a>"#,
        );
        assert_eq!(
            got,
            vec![
                ("https://example.com/dir/a.html".into(), false),
                ("https://example.com/root.zip".into(), false),
                ("https://example.com/dir/pic.jpg".into(), true),
                ("https://example.com/up.pdf".into(), false),
                ("https://other.org/f.mp3".into(), false),
            ]
        );
    }

    #[test]
    fn ignores_non_web_schemes_comments_scripts_and_fragments() {
        let got = links(
            r##"<a href="mailto:a@b.c">m</a><a href="javascript:void(0)">j</a><a href="#top">t</a><a href="tel:1">t</a>
               <!-- <a href="hidden.html">no</a> -->
               <script>var s = '<a href="in-script.html">';</script>
               <style>a { background: url(x.png) }</style>
               <a href="real.html">r</a><img src="data:image/gif;base64,AAAA">"##,
        );
        assert_eq!(got, vec![("https://example.com/dir/real.html".into(), false)]);
    }

    #[test]
    fn decodes_character_references_in_addresses() {
        let got = links(r#"<a href="get.php?a=1&amp;b=2&#38;c=3&#x26;d=4">x</a><a href="x?a=1&b=2">y</a>"#);
        assert_eq!(got[0].0, "https://example.com/dir/get.php?a=1&b=2&c=3&d=4");
        assert_eq!(got[1].0, "https://example.com/dir/x?a=1&b=2");
        assert_eq!(decode_entities("a &unknown; b & c &#zz;"), "a &unknown; b & c &#zz;");
    }

    #[test]
    fn base_tag_srcset_media_and_refresh_are_understood() {
        let got = links(
            r#"<base href="https://cdn.example.com/assets/">
               <img src="small.jpg" srcset="small.jpg 480w, big.jpg 1600w, mid.jpg 800w">
               <video src="clip.mp4" poster="p.jpg"><source src="clip.webm"></video>
               <a href="doc.pdf" download>d</a>
               <meta http-equiv="Refresh" content="0; url=/next.html">
               <iframe src="frame.html"></iframe>"#,
        );
        let urls: Vec<&str> = got.iter().map(|(u, _)| u.as_str()).collect();
        assert!(urls.contains(&"https://cdn.example.com/assets/big.jpg"));
        assert!(!urls.contains(&"https://cdn.example.com/assets/mid.jpg"));
        assert!(urls.contains(&"https://cdn.example.com/assets/clip.mp4"));
        assert!(urls.contains(&"https://cdn.example.com/assets/clip.webm"));
        assert!(urls.contains(&"https://cdn.example.com/assets/p.jpg"));
        assert!(got.iter().any(|(u, r)| u.ends_with("doc.pdf") && *r), "download links are files");
        assert!(got.iter().any(|(u, r)| u == "https://cdn.example.com/next.html" && !*r));
        assert!(got.iter().any(|(u, r)| u.ends_with("frame.html") && !*r));
    }

    #[test]
    fn broken_markup_never_panics() {
        for html in
            ["<", "<a", "<a href", "<a href=", "<a href=\"x", "<<<>>>", "<!--", "<script>", "<a href='é'>é</a><", ""]
        {
            let _ = links(html);
        }
        assert_eq!(links("<a href=\"é.html\">").len(), 1);
    }

    #[test]
    fn duplicates_are_reported_once() {
        assert_eq!(links(r#"<a href="a.html">1</a><a href="a.html#x">2</a><a href="./a.html">3</a>"#).len(), 1);
    }
}
