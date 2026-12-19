//! System-wide keyboard shortcuts: the settings model and the rules that keep a mistyped shortcut from taking a
//! key away from the rest of the system. Registering them with the operating system is the desktop shell's job.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a global shortcut can do. The order is also the order duplicates are resolved in.
pub const ACTIONS: [&str; 4] = ["show", "add", "pause_all", "resume_all"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalHotkeys {
    pub enabled: bool,
    /// Action → shortcut such as `Ctrl+Alt+Shift+N`. An action without an entry has no shortcut.
    pub keys: BTreeMap<String, String>,
}

pub fn default_keys() -> BTreeMap<String, String> {
    [
        ("show", "Ctrl+Alt+Shift+N"),
        ("add", "Ctrl+Alt+Shift+A"),
        ("pause_all", "Ctrl+Alt+Shift+P"),
        ("resume_all", "Ctrl+Alt+Shift+R"),
    ]
    .into_iter()
    .map(|(a, k)| (a.to_string(), k.to_string()))
    .collect()
}

impl Default for GlobalHotkeys {
    fn default() -> Self {
        // Off until the user turns it on: a shortcut that works everywhere can collide with another program's.
        Self { enabled: false, keys: default_keys() }
    }
}

/// Combinations the system, or every program, relies on.
const FORBIDDEN: [&str; 4] = ["Alt+F4", "Ctrl+Alt+Delete", "Ctrl+Shift+Esc", "Ctrl+Esc"];

fn canonical_modifier(m: &str) -> Option<&'static str> {
    match m.to_ascii_lowercase().as_str() {
        "ctrl" | "control" | "cmdorctrl" | "commandorcontrol" => Some("Ctrl"),
        "alt" | "option" => Some("Alt"),
        "shift" => Some("Shift"),
        "super" | "win" | "windows" | "meta" | "cmd" | "command" => Some("Super"),
        _ => None,
    }
}

fn canonical_key(k: &str) -> Option<String> {
    let lower = k.to_ascii_lowercase();
    if lower.len() == 1 {
        let c = lower.chars().next()?;
        if c.is_ascii_alphanumeric() {
            return Some(c.to_ascii_uppercase().to_string());
        }
        if c == ' ' {
            return Some("Space".into());
        }
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
        && (1..=24).contains(&n)
    {
        return Some(format!("F{n}"));
    }
    let named = match lower.as_str() {
        "space" | "spacebar" => "Space",
        "enter" | "return" => "Enter",
        "tab" => "Tab",
        "esc" | "escape" => "Esc",
        "backspace" => "Backspace",
        "insert" | "ins" => "Insert",
        "delete" | "del" => "Delete",
        "home" => "Home",
        "end" => "End",
        "pageup" | "pgup" => "PageUp",
        "pagedown" | "pgdn" | "pgdown" => "PageDown",
        "up" | "arrowup" => "Up",
        "down" | "arrowdown" => "Down",
        "left" | "arrowleft" => "Left",
        "right" | "arrowright" => "Right",
        _ => return None,
    };
    Some(named.to_string())
}

/// `"control + alt + n"` → `"Ctrl+Alt+N"`. `None` when it is not a safe global shortcut: exactly one key, and
/// either two modifiers or one modifier with a function key (so plain `Ctrl+C` can never be taken over).
pub fn normalize_accelerator(raw: &str) -> Option<String> {
    let mut mods = [false; 4]; // Ctrl, Alt, Shift, Super
    let mut key: Option<String> = None;
    for part in raw.split('+').map(str::trim) {
        if let Some(m) = canonical_modifier(part) {
            let i = ["Ctrl", "Alt", "Shift", "Super"].iter().position(|x| *x == m)?;
            if mods[i] {
                return None;
            }
            mods[i] = true;
        } else if key.is_none() {
            key = Some(canonical_key(part)?);
        } else {
            return None;
        }
    }
    let key = key?;
    let count = mods.iter().filter(|m| **m).count();
    let is_function_key = key.len() >= 2 && key.starts_with('F') && key[1..].chars().all(|c| c.is_ascii_digit());
    if count == 0 || (count == 1 && !is_function_key) {
        return None;
    }
    let mut parts: Vec<&str> =
        ["Ctrl", "Alt", "Shift", "Super"].iter().zip(mods).filter(|(_, on)| *on).map(|(n, _)| *n).collect();
    parts.push(&key);
    let out = parts.join("+");
    (!FORBIDDEN.iter().any(|f| f.eq_ignore_ascii_case(&out))).then_some(out)
}

impl GlobalHotkeys {
    /// Drops unknown actions, unusable shortcuts and duplicates (the first action in [`ACTIONS`] order keeps it).
    pub fn sanitized(mut self) -> Self {
        let mut clean = BTreeMap::new();
        for action in ACTIONS {
            if let Some(acc) = self.keys.get(action).and_then(|k| normalize_accelerator(k))
                && !clean.values().any(|v| v == &acc)
            {
                clean.insert(action.to_string(), acc);
            }
        }
        self.keys = clean;
        self
    }

    /// The shortcuts to register right now: nothing while the feature is off.
    pub fn active(&self) -> Vec<(&'static str, String)> {
        if !self.enabled {
            return Vec::new();
        }
        ACTIONS.iter().filter_map(|a| self.keys.get(*a).map(|k| (*a, k.clone()))).collect()
    }
}

/// How registering one shortcut went (the settings page shows it).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HotkeyStatus {
    pub action: String,
    pub accelerator: String,
    pub ok: bool,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_shortcuts_are_normalised() {
        assert_eq!(normalize_accelerator("control + alt + n").as_deref(), Some("Ctrl+Alt+N"));
        assert_eq!(normalize_accelerator("Shift+Ctrl+Alt+x").as_deref(), Some("Ctrl+Alt+Shift+X"));
        assert_eq!(normalize_accelerator("Win+Shift+D").as_deref(), Some("Shift+Super+D"));
        assert_eq!(normalize_accelerator("Ctrl+Alt+space").as_deref(), Some("Ctrl+Alt+Space"));
        assert_eq!(normalize_accelerator("Ctrl+F9").as_deref(), Some("Ctrl+F9"));
        assert_eq!(normalize_accelerator("Ctrl+Shift+pgup").as_deref(), Some("Ctrl+Shift+PageUp"));
        assert_eq!(normalize_accelerator("ctrl+alt+7").as_deref(), Some("Ctrl+Alt+7"));
    }

    #[test]
    fn shortcuts_that_would_take_over_everyday_keys_are_refused() {
        for bad in [
            "",
            "N",
            "F5",
            "Ctrl+C",
            "Ctrl+V",
            "Ctrl+Z",
            "Alt+Tab",
            "Shift+A",
            "Ctrl+",
            "Ctrl+Alt",
            "Ctrl+Alt+N+M",
            "Ctrl+Ctrl+N",
            "Ctrl+Alt+Nonsense",
            "Ctrl+Alt++",
            "Alt+F4",
            "Ctrl+Alt+Delete",
            "Ctrl+Shift+Esc",
            "Ctrl+Esc",
            "Ctrl+F25",
            "Ctrl+Alt+€",
        ] {
            assert_eq!(normalize_accelerator(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn sanitizing_keeps_first_of_duplicates_and_drops_junk() {
        let mut keys = BTreeMap::new();
        keys.insert("show".to_string(), "ctrl+alt+shift+n".to_string());
        keys.insert("add".to_string(), "Ctrl+Alt+Shift+N".to_string()); // duplicate of show
        keys.insert("pause_all".to_string(), "Ctrl+C".to_string()); // unsafe
        keys.insert("resume_all".to_string(), "Ctrl+Alt+F8".to_string());
        keys.insert("format_disk".to_string(), "Ctrl+Alt+Shift+F".to_string()); // not an action
        let h = GlobalHotkeys { enabled: true, keys }.sanitized();
        assert_eq!(h.keys.len(), 2);
        assert_eq!(h.keys["show"], "Ctrl+Alt+Shift+N");
        assert_eq!(h.keys["resume_all"], "Ctrl+Alt+F8");
    }

    #[test]
    fn nothing_is_active_until_enabled_and_defaults_are_valid() {
        let d = GlobalHotkeys::default();
        assert!(d.active().is_empty());
        assert_eq!(d.clone().sanitized(), d, "the defaults survive sanitising unchanged");
        let on = GlobalHotkeys { enabled: true, ..d };
        assert_eq!(on.active().len(), ACTIONS.len());
        assert_eq!(on.active()[0], ("show", "Ctrl+Alt+Shift+N".to_string()));
    }
}
