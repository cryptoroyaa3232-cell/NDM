//! Finds downloads that are probably the same file, locally (no AI, nothing sent anywhere).

use crate::redact::redact_url;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Group {
    pub reason: &'static str,
    pub ids: Vec<String>,
}

fn normal_name(s: &str) -> String {
    // "movie (1).mkv", "movie - Copy.mkv" and "movie.mkv" are the same file
    let lower = s.to_lowercase();
    let (stem, ext) = lower.rsplit_once('.').unwrap_or((&lower, ""));
    let mut stem = stem.trim().to_string();
    for tail in [" - copy", " copy", " (1)", " (2)", " (3)", "(1)", "(2)", "(3)", "_1", "_2"] {
        while stem.ends_with(tail) {
            stem.truncate(stem.len() - tail.len());
            stem = stem.trim_end().to_string();
        }
    }
    format!("{stem}.{ext}")
}

pub fn find(items: &[Item]) -> Vec<Group> {
    let mut by_url: HashMap<String, Vec<&Item>> = HashMap::new();
    let mut by_name: HashMap<(String, u64), Vec<&Item>> = HashMap::new();
    for it in items {
        by_url.entry(redact_url(&it.url)).or_default().push(it);
        if let Some(sz) = it.size.filter(|s| *s > 0) {
            by_name.entry((normal_name(&it.title), sz)).or_default().push(it);
        }
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut seen: Vec<Vec<String>> = Vec::new();
    for (reason, lists) in [
        ("same_link", by_url.into_values().collect::<Vec<_>>()),
        ("same_name_and_size", by_name.into_values().collect::<Vec<_>>()),
    ] {
        for l in lists.into_iter().filter(|l| l.len() > 1) {
            let mut ids: Vec<String> = l.iter().map(|i| i.id.clone()).collect();
            ids.sort();
            if !seen.contains(&ids) {
                seen.push(ids.clone());
                groups.push(Group { reason, ids });
            }
        }
    }
    groups.sort_by(|a, b| a.ids.cmp(&b.ids));
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    fn it(id: &str, title: &str, url: &str, size: Option<u64>) -> Item {
        Item { id: id.into(), title: title.into(), url: url.into(), size }
    }

    #[test]
    fn same_link_or_same_name_and_size_are_grouped() {
        let g = find(&[
            it("1", "a.zip", "https://h/a.zip?token=1", Some(10)),
            it("2", "a (1).zip", "https://h/a.zip?token=2", Some(10)),
            it("3", "b.zip", "https://h/b.zip", Some(5)),
            it("4", "Movie.mkv", "https://x/1", Some(99)),
            it("5", "movie - Copy.mkv", "https://y/2", Some(99)),
        ]);
        assert_eq!(g.len(), 2, "{g:?}");
        assert!(g.iter().any(|x| x.ids == vec!["1", "2"] && x.reason == "same_link"));
        assert!(g.iter().any(|x| x.ids == vec!["4", "5"]));
    }

    #[test]
    fn different_files_are_left_alone() {
        assert!(find(&[it("1", "a.zip", "https://h/a", Some(1)), it("2", "b.zip", "https://h/b", Some(2))]).is_empty());
    }
}
