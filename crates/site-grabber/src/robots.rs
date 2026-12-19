//! `robots.txt`: the site owner's wishes about crawlers. Nova's spider honours them unless the user switches that off.

/// The rules that apply to Nova: its own group if the file has one, else the `*` group.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Robots {
    rules: Vec<(bool, String)>,
    pub crawl_delay_secs: Option<f32>,
}

/// `*` matches any run of characters and a trailing `$` anchors the end, as in the robots exclusion standard.
fn glob_match(pattern: &str, path: &str) -> bool {
    let (pattern, anchored) = match pattern.strip_suffix('$') {
        Some(p) => (p, true),
        None => (pattern, false),
    };
    let parts: Vec<&str> = pattern.split('*').collect();
    if !path.starts_with(parts[0]) {
        return false;
    }
    let mut at = parts[0].len();
    if parts.len() == 1 {
        return !anchored || path.len() == at;
    }
    for part in &parts[1..parts.len() - 1] {
        match path[at..].find(part) {
            Some(p) => at += p + part.len(),
            None => return false,
        }
    }
    let last = parts[parts.len() - 1];
    if anchored { path.len() >= at + last.len() && path.ends_with(last) } else { path[at..].contains(last) }
}

impl Robots {
    pub fn allow_all() -> Self {
        Self::default()
    }

    /// Parses the file for the crawler called `agent` (matched as a case-insensitive substring of the group name).
    pub fn parse(text: &str, agent: &str) -> Self {
        let agent = agent.to_ascii_lowercase();
        #[derive(Default)]
        struct Group {
            agents: Vec<String>,
            rules: Vec<(bool, String)>,
            delay: Option<f32>,
        }
        let mut groups: Vec<Group> = Vec::new();
        let mut collecting_agents = false;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some((key, value)) = line.split_once(':') else { continue };
            let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
            match key.as_str() {
                "user-agent" => {
                    if !collecting_agents {
                        groups.push(Group::default());
                    }
                    collecting_agents = true;
                    if let Some(g) = groups.last_mut() {
                        g.agents.push(value.to_ascii_lowercase());
                    }
                }
                "allow" | "disallow" => {
                    collecting_agents = false;
                    if let Some(g) = groups.last_mut() {
                        // An empty Disallow means "everything is allowed": no rule at all.
                        if !value.is_empty() {
                            g.rules.push((key == "allow", value.to_string()));
                        }
                    }
                }
                "crawl-delay" => {
                    collecting_agents = false;
                    if let Some(g) = groups.last_mut() {
                        g.delay = value.parse::<f32>().ok().filter(|d| d.is_finite() && *d >= 0.0);
                    }
                }
                _ => collecting_agents = false,
            }
        }
        let ours = groups
            .iter()
            .find(|g| g.agents.iter().any(|a| a != "*" && !a.is_empty() && agent.contains(a.as_str())))
            .or_else(|| groups.iter().find(|g| g.agents.iter().any(|a| a == "*")));
        match ours {
            Some(g) => Self { rules: g.rules.clone(), crawl_delay_secs: g.delay },
            None => Self::default(),
        }
    }

    /// `path` is the path plus the query, as in the request line. The longest matching rule wins; on a tie, Allow.
    pub fn allowed(&self, path: &str) -> bool {
        let mut best: Option<(usize, bool)> = None;
        for (allow, pattern) in &self.rules {
            if glob_match(pattern, path) {
                let len = pattern.len();
                best = match best {
                    Some((l, a)) if l > len || (l == len && a) => Some((l, a)),
                    _ => Some((len, *allow)),
                };
            }
        }
        best.is_none_or(|(_, allow)| allow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "
# comment
User-agent: googlebot
Disallow: /

User-agent: *
Disallow: /private/
Disallow: /*.pdf$
Allow: /private/open/
Crawl-delay: 2
";

    #[test]
    fn star_group_applies_with_longest_match_and_allow_override() {
        let r = Robots::parse(FILE, "Nova");
        assert!(r.allowed("/"));
        assert!(r.allowed("/blog/post"));
        assert!(!r.allowed("/private/a.html"));
        assert!(r.allowed("/private/open/a.html"));
        assert!(!r.allowed("/docs/manual.pdf"));
        assert!(r.allowed("/docs/manual.pdf.html"));
        assert_eq!(r.crawl_delay_secs, Some(2.0));
    }

    #[test]
    fn a_group_for_nova_beats_the_star_group() {
        let r = Robots::parse("User-agent: *\nDisallow: /\n\nUser-agent: nova\nDisallow: /tmp/\n", "Nova/0.4");
        assert!(r.allowed("/index.html"));
        assert!(!r.allowed("/tmp/x"));
    }

    #[test]
    fn empty_disallow_and_missing_file_allow_everything() {
        assert!(Robots::parse("User-agent: *\nDisallow:\n", "nova").allowed("/anything"));
        assert!(Robots::allow_all().allowed("/anything"));
        assert!(Robots::parse("garbage \u{0}\u{1} without colons", "nova").allowed("/x"));
    }

    #[test]
    fn disallow_everything_blocks_everything() {
        let r = Robots::parse("User-agent: *\nDisallow: /\n", "nova");
        assert!(!r.allowed("/"));
        assert!(!r.allowed("/a/b?c=d"));
    }

    #[test]
    fn glob_matching() {
        assert!(glob_match("/a", "/abc"));
        assert!(glob_match("/a*c", "/abxc"));
        assert!(!glob_match("/a*c", "/abxd"));
        assert!(glob_match("/*.gif$", "/x/y.gif"));
        assert!(!glob_match("/*.gif$", "/x/y.gif?x"));
        assert!(glob_match("/exact$", "/exact"));
        assert!(!glob_match("/exact$", "/exact/more"));
    }
}
