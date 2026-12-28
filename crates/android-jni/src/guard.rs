//! The native allowlist of the Android bridge.
//!
//! Everything that reaches the engine passes through [`check`]: an exact command name, who may call it, the
//! arguments' shape, field types and lengths, and total size. Nothing here trusts the web page, the JavaScript
//! allowlist or the Kotlin layer in front of it (Kotlin has its own copy of these rules in `BridgeGuard.kt`; a test
//! keeps the two lists equal). An unknown command is refused before any engine code runs.
//!
//! Who is calling is read from the call id: the page's ids are plain numbers, Kotlin's own start with `k:`. The
//! Kotlin side never forwards a page id that is not a number, so a page cannot claim to be Kotlin.

use nova_app_core::error::AppError;
use serde_json::Value;

/// Most bytes of arguments accepted for one call.
pub const MAX_ARGS_BYTES: usize = 256 * 1024;
/// Deepest nesting accepted.
pub const MAX_DEPTH: usize = 12;
/// Most JSON values accepted in one call (objects, arrays and scalars together).
pub const MAX_NODES: usize = 20_000;
/// A media plan lists every segment of a stream, so `add_media` is allowed more room: a 10-hour DASH stream has about
/// 18,000 segments. Still bounded (the plan itself is limited again below).
pub const MAX_MEDIA_ARGS_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_MEDIA_NODES: usize = 250_000;
/// Most streams in one plan (video and audio) and most segments in one stream.
const MAX_PLAN_STREAMS: usize = 2;
const MAX_PLAN_SEGMENTS: usize = 50_000;

/// What a finished file may be called. A plan chosen by the page cannot make the app write an `.apk` or a script.
const OUTPUT_EXTENSIONS: &[&str] = &[
    "mp4", "m4a", "mp3", "webm", "mkv", "mov", "ts", "aac", "opus", "ogg", "flac", "wav", "jpg", "jpeg", "png", "webp",
    "gif",
];

/// Commands that exist in this build once their feature is on. The Android app ships with media downloads on.
pub const PRODUCT_FEATURES: &[&str] = &["media"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    /// The web UI.
    Page,
    /// Kotlin's own calls (notification panel, restoring the proxy password).
    Kotlin,
}

#[derive(Clone, Copy)]
enum Ty {
    /// A task or grab id: letters, digits, `_`, `-`; 1 to 64.
    Id,
    /// `http://` or `https://` address, at most 8192 characters, no control characters.
    Url,
    /// A file name: at most 255 characters, no control characters, no path separators, not `.` or `..`.
    Name,
    Bool,
    Str(usize),
    Int(i64, i64),
    StrList(usize, usize),
    IntList(usize, i64),
    /// `[[name, value], ...]` header pairs.
    Pairs,
    /// Absent, null or the empty string: a value the phone does not accept (paths, commands).
    Empty,
    /// `{}` or null.
    EmptyMap,
    /// An object, bounded only by the global limits.
    Object,
    /// A media download plan as the engine writes it (see `validate_plan`).
    Plan,
}

struct Field {
    key: &'static str,
    ty: Ty,
    required: bool,
}

const fn req(key: &'static str, ty: Ty) -> Field {
    Field { key, ty, required: true }
}
const fn opt(key: &'static str, ty: Ty) -> Field {
    Field { key, ty, required: false }
}

enum Args {
    /// No arguments: `null` or `{}`.
    None,
    /// An object with exactly these fields (unknown fields are refused).
    Fields(&'static [Field]),
    /// An object whose `settings` is the settings (see [`SETTINGS`]).
    Settings,
    /// Any object within the global limits, with optional typed fields.
    Bounded(&'static [Field]),
    /// `{ items: [ {source_url, title, plan}, ... ] }`
    Media,
}

struct Spec {
    name: &'static str,
    origin: Origin,
    /// A feature that must be switched on before the command exists at all.
    feature: Option<&'static str>,
    args: Args,
}

const fn page(name: &'static str, args: Args) -> Spec {
    Spec { name, origin: Origin::Page, feature: None, args }
}
const fn kotlin(name: &'static str, args: Args) -> Spec {
    Spec { name, origin: Origin::Kotlin, feature: None, args }
}

const ID: &[Field] = &[req("id", Ty::Id)];

/// Every field of the settings the page may send back. Paths and commands are refused on the phone.
const SETTINGS: &[Field] = &[
    opt("language", Ty::Str(16)),
    opt("theme", Ty::Str(16)),
    opt("download_dir", Ty::Empty),
    opt("connections", Ty::Int(1, 64)),
    opt("max_concurrent", Ty::Int(1, 32)),
    opt("deep_check", Ty::Bool),
    opt("allow_reencode", Ty::Bool),
    opt("cookies_file", Ty::Empty),
    opt("speed_limit_kbps", Ty::Int(0, 10_000_000)),
    opt("auto_install_tools", Ty::Bool),
    opt("ui", Ty::Object),
    opt("max_retries", Ty::Int(0, 100)),
    opt("user_agent", Ty::Str(512)),
    opt("proxy", Ty::Str(2048)),
    opt("category_dirs", Ty::EmptyMap),
    opt("close_to_tray", Ty::Bool),
    opt("mark_of_web", Ty::Bool),
    opt("connect_timeout_secs", Ty::Int(1, 600)),
    opt("read_timeout_secs", Ty::Int(1, 3600)),
    opt("chunk_kb", Ty::Int(0, 1_048_576)),
    opt("dynamic_split", Ty::Bool),
    opt("browser", Ty::Object),
    opt("after_download_command", Ty::Empty),
    opt("global_hotkeys", Ty::Object),
    // Added by `get_settings` for the page and sent back with the rest; both are ignored on save.
    opt("effective_download_dir", Ty::Str(4096)),
    opt("proxy_credentials", Ty::Str(16)),
];

const GRAB_OPTIONS: &[Field] = &[
    req("start_url", Ty::Url),
    opt("max_depth", Ty::Int(0, 10)),
    opt("max_pages", Ty::Int(1, 100_000)),
    opt("max_files", Ty::Int(1, 100_000)),
    opt("scope", Ty::Str(16)),
    opt("extensions", Ty::StrList(100, 16)),
    opt("files_any_host", Ty::Bool),
    opt("respect_robots", Ty::Bool),
    opt("delay_ms", Ty::Int(0, 60_000)),
    opt("concurrency", Ty::Int(1, 32)),
    opt("headers", Ty::Pairs),
];

const AI_FIELDS: &[Field] = &[opt("api_key", Ty::Str(512))];
const AI_CANCEL_FIELDS: &[Field] = &[req("request_id", Ty::Id)];

/// The complete list. Anything not here does not exist.
const COMMANDS: &[Spec] = &[
    page("list_tasks", Args::None),
    page(
        "add_file",
        Args::Fields(&[req("url", Ty::Url), req("name", Ty::Name), opt("dir", Ty::Empty), opt("multi", Ty::Bool)]),
    ),
    page("multi_status", Args::Fields(ID)),
    page("set_task_multi", Args::Fields(&[req("id", Ty::Id), req("on", Ty::Bool)])),
    // Kotlin only: the page must never be able to say where connections go.
    kotlin("set_routes", Args::Fields(&[req("plan", Ty::Object)])),
    kotlin("route_usage", Args::None),
    page(
        "find_duplicates",
        Args::Fields(&[req("url", Ty::Url), opt("name", Ty::Name), opt("size", Ty::Int(0, i64::MAX))]),
    ),
    page("pause_task", Args::Fields(ID)),
    page("resume_task", Args::Fields(ID)),
    page("cancel_task", Args::Fields(ID)),
    page("remove_task", Args::Fields(&[req("id", Ty::Id), opt("delete_file", Ty::Bool)])),
    page("resume_interrupted", Args::None),
    page("get_settings", Args::None),
    page("save_settings", Args::Settings),
    page("clear_proxy_credentials", Args::None),
    page("tools_status", Args::None),
    page("analyze_link", Args::Fields(&[req("url", Ty::Url)])),
    page("cancel_analyze", Args::None),
    page("grab_start", Args::Fields(&[req("options", Ty::Object)])),
    page("grab_status", Args::Fields(ID)),
    page("grab_files", Args::Fields(ID)),
    page("grab_cancel", Args::Fields(ID)),
    page("grab_forget", Args::Fields(ID)),
    page(
        "grab_queue",
        Args::Fields(&[req("id", Ty::Id), req("indexes", Ty::IntList(10_000, 1_000_000)), opt("subfolder", Ty::Bool)]),
    ),
    page("ai_verify", Args::Bounded(AI_FIELDS)),
    page("ai_chat", Args::Bounded(AI_FIELDS)),
    page("ai_link", Args::Bounded(AI_FIELDS)),
    page("ai_task", Args::Bounded(AI_FIELDS)),
    page("ai_categorize", Args::Bounded(AI_FIELDS)),
    page("ai_cancel", Args::Fields(AI_CANCEL_FIELDS)),
    page("ai_duplicates", Args::Bounded(&[])),
    page("ai_link_signals", Args::Bounded(&[])),
    // Kotlin only: hands the proxy password from the Keystore to the core's memory.
    kotlin(
        "proxy_credentials_restore",
        Args::Fields(&[req("username", Ty::Str(256)), req("password", Ty::Str(1024)), opt("endpoint", Ty::Str(2048))]),
    ),
    // Not available yet: it exists only once the Browser feature switches it on, and then with this schema.
    Spec { name: "add_media", origin: Origin::Page, feature: Some("media"), args: Args::Media },
];

/// Features switched on in this build. None yet.
#[derive(Default, Clone)]
pub struct Features(pub Vec<&'static str>);

impl Features {
    /// The features of the shipped app.
    pub fn product() -> Self {
        Self(PRODUCT_FEATURES.to_vec())
    }

    fn has(&self, f: &str) -> bool {
        self.0.contains(&f)
    }
}

fn err(code: &str, message: impl Into<String>) -> AppError {
    AppError::other(code, message.into())
}

/// The names of the commands the page may call, for the cross-checks with the JavaScript and Kotlin lists.
pub fn page_commands() -> Vec<&'static str> {
    COMMANDS
        .iter()
        .filter(|s| s.origin == Origin::Page && s.feature.is_none_or(|f| PRODUCT_FEATURES.contains(&f)))
        .map(|s| s.name)
        .collect()
}

/// The names of the commands only Kotlin may call.
pub fn kotlin_commands() -> Vec<&'static str> {
    COMMANDS.iter().filter(|s| s.origin == Origin::Kotlin).map(|s| s.name).collect()
}

/// Settings keys the guard knows.
pub fn settings_keys() -> Vec<&'static str> {
    SETTINGS.iter().map(|f| f.key).collect()
}

fn is_id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Who is calling, from the call id; `None` if the id is not acceptable.
pub fn origin_of(call_id: &str) -> Option<Origin> {
    if call_id.len() <= 16 && !call_id.is_empty() && call_id.bytes().all(|b| b.is_ascii_digit()) {
        return Some(Origin::Page);
    }
    // `k:<command>:<number>`
    let mut parts = call_id.split(':');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("k"), Some(cmd), Some(n), None)
            if call_id.len() <= 80
                && !cmd.is_empty()
                && cmd.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                && !n.is_empty()
                && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            Some(Origin::Kotlin)
        }
        _ => None,
    }
}

/// Checks one call. On success returns the parsed arguments.
pub fn check(call_id: &str, cmd: &str, args_json: &str, features: &Features) -> Result<Value, AppError> {
    let origin = origin_of(call_id).ok_or_else(|| err("bad_call", "the call id is not valid"))?;
    if cmd.is_empty() || cmd.len() > 48 || !cmd.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
        return Err(err("unsupported", "unknown command"));
    }
    let spec = COMMANDS
        .iter()
        .find(|s| s.name == cmd)
        .ok_or_else(|| err("unsupported", format!("'{cmd}' is not available on this device")))?;
    if spec.origin == Origin::Kotlin && origin != Origin::Kotlin {
        return Err(err("forbidden", format!("'{cmd}' cannot be called from the page")));
    }
    if let Some(f) = spec.feature
        && !features.has(f)
    {
        return Err(err("unsupported", format!("'{cmd}' is not available on this device")));
    }
    let (max_bytes, max_nodes) = if matches!(spec.args, Args::Media) {
        (MAX_MEDIA_ARGS_BYTES, MAX_MEDIA_NODES)
    } else {
        (MAX_ARGS_BYTES, MAX_NODES)
    };
    if args_json.len() > max_bytes {
        return Err(err("args_too_large", "the arguments are too large"));
    }
    let value: Value = if args_json.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(args_json).map_err(|_| err("bad_json", "the arguments are not valid JSON"))?
    };
    let (depth, nodes) = measure(&value);
    if depth > MAX_DEPTH {
        return Err(err("bad_arguments", "the arguments are nested too deeply"));
    }
    if nodes > max_nodes {
        return Err(err("args_too_large", "the arguments hold too many values"));
    }
    match &spec.args {
        Args::None => match &value {
            Value::Null => {}
            Value::Object(m) if m.is_empty() => {}
            _ => return Err(err("bad_arguments", format!("'{cmd}' takes no arguments"))),
        },
        Args::Fields(fields) => fields_of(&value, fields, true)?,
        Args::Bounded(fields) => fields_of(&value, fields, false)?,
        Args::Settings => {
            let obj = object(&value)?;
            if obj.len() != 1 {
                return Err(err("bad_arguments", "expected { settings }"));
            }
            let s = obj.get("settings").ok_or_else(|| err("bad_arguments", "settings is missing"))?;
            fields_of(s, SETTINGS, true)?;
        }
        Args::Media => {
            let obj = object(&value)?;
            let items =
                obj.get("items").and_then(Value::as_array).ok_or_else(|| err("bad_arguments", "items is missing"))?;
            if obj.len() != 1 || items.is_empty() || items.len() > 100 {
                return Err(err("bad_arguments", "items must hold 1 to 100 entries"));
            }
            for it in items {
                fields_of(it, &[req("source_url", Ty::Url), req("title", Ty::Str(500)), req("plan", Ty::Plan)], true)?;
            }
        }
    }
    if cmd == "grab_start" {
        let o = value.get("options").cloned().unwrap_or(Value::Null);
        fields_of(&o, GRAB_OPTIONS, true)?;
    }
    Ok(value)
}

fn object(v: &Value) -> Result<&serde_json::Map<String, Value>, AppError> {
    v.as_object().ok_or_else(|| err("bad_arguments", "the arguments must be an object"))
}

fn fields_of(v: &Value, fields: &[Field], strict: bool) -> Result<(), AppError> {
    let obj = object(v)?;
    // The name of an unexpected field is not echoed: it is whatever the caller sent.
    if strict && obj.keys().any(|k| !fields.iter().any(|f| f.key == k.as_str())) {
        return Err(err("bad_arguments", "an unexpected field was sent"));
    }
    for f in fields {
        match obj.get(f.key) {
            None => {
                if f.required {
                    return Err(err("bad_arguments", format!("'{}' is required", f.key)));
                }
            }
            Some(val) => typed(f.key, f.ty, val)?,
        }
    }
    Ok(())
}

fn bad(key: &str, why: &str) -> AppError {
    err("bad_arguments", format!("'{key}' {why}"))
}

fn typed(key: &str, ty: Ty, v: &Value) -> Result<(), AppError> {
    let no_control = |s: &str| !s.chars().any(char::is_control);
    match ty {
        Ty::Id => match v.as_str() {
            Some(s) if (1..=64).contains(&s.len()) && s.chars().all(is_id_char) => Ok(()),
            _ => Err(bad(key, "is not a valid id")),
        },
        Ty::Url => match v.as_str() {
            Some(s)
                if s.len() <= 8192
                    && no_control(s)
                    && (s.starts_with("http://")
                        || s.starts_with("https://")
                        || s.starts_with("HTTP://")
                        || s.starts_with("HTTPS://")) =>
            {
                Ok(())
            }
            _ => Err(bad(key, "must be an http or https address")),
        },
        Ty::Name => match v.as_str() {
            Some(s)
                if !s.is_empty()
                    && s.chars().count() <= 255
                    && no_control(s)
                    && !s.contains(['/', '\\'])
                    && s != "."
                    && s != ".." =>
            {
                Ok(())
            }
            _ => Err(bad(key, "is not a valid file name")),
        },
        Ty::Bool => v.is_boolean().then_some(()).ok_or_else(|| bad(key, "must be true or false")),
        Ty::Str(max) => match v.as_str() {
            Some(s) if s.chars().count() <= max && !s.contains('\0') => Ok(()),
            _ => Err(bad(key, "is not valid text or is too long")),
        },
        Ty::Int(lo, hi) => match v.as_i64() {
            Some(n) if (lo..=hi).contains(&n) => Ok(()),
            _ => Err(bad(key, "is out of range")),
        },
        Ty::StrList(max_len, max) => match v.as_array() {
            Some(a) if a.len() <= max_len && a.iter().all(|s| s.as_str().is_some_and(|s| s.chars().count() <= max)) => {
                Ok(())
            }
            _ => Err(bad(key, "is not a valid list")),
        },
        Ty::IntList(max_len, max) => match v.as_array() {
            Some(a) if a.len() <= max_len && a.iter().all(|n| n.as_i64().is_some_and(|n| (0..=max).contains(&n))) => {
                Ok(())
            }
            _ => Err(bad(key, "is not a valid list")),
        },
        Ty::Pairs => match v.as_array() {
            Some(a)
                if a.len() <= 20
                    && a.iter().all(|p| {
                        p.as_array().is_some_and(|p| {
                            p.len() == 2
                                && p.iter().all(|s| s.as_str().is_some_and(|s| s.len() <= 4096 && !s.contains('\0')))
                        })
                    }) =>
            {
                Ok(())
            }
            _ => Err(bad(key, "is not a valid list of header pairs")),
        },
        Ty::Empty => match v {
            Value::Null => Ok(()),
            Value::String(s) if s.trim().is_empty() => Ok(()),
            _ => Err(bad(key, "cannot be set on this device")),
        },
        Ty::EmptyMap => match v {
            Value::Null => Ok(()),
            Value::Object(m) if m.is_empty() => Ok(()),
            _ => Err(bad(key, "cannot be set on this device")),
        },
        Ty::Object => v.is_object().then_some(()).ok_or_else(|| bad(key, "must be an object")),
        Ty::Plan => validate_plan(key, v),
    }
}

fn is_http_url(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() <= 8192
            && !s.chars().any(char::is_control)
            && (s.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://"))
                || s.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://")))
    })
}

/// A plan as `DownloadPlan` serialises: only these fields, only http(s) addresses, a closed list of file types, at most
/// two streams and a bounded number of segments. The core also refuses any plan it did not issue; this is the layer in
/// front of it.
fn validate_plan(key: &str, v: &Value) -> Result<(), AppError> {
    let obj = v.as_object().ok_or_else(|| bad(key, "must be a download plan"))?;
    let known = ["title", "streams", "output_ext", "expected_duration", "mux"];
    if obj.keys().any(|k| !known.contains(&k.as_str())) {
        return Err(bad(key, "has a field a plan does not have"));
    }
    typed("title", Ty::Str(500), obj.get("title").unwrap_or(&Value::Null))?;
    match obj.get("output_ext").and_then(Value::as_str) {
        Some(e) if OUTPUT_EXTENSIONS.contains(&e) => {}
        _ => return Err(bad(key, "names a file type that is not allowed")),
    }
    match obj.get("expected_duration") {
        None | Some(Value::Null) => {}
        Some(d) if d.as_f64().is_some_and(|n| n.is_finite() && (0.0..=864_000.0).contains(&n)) => {}
        _ => return Err(bad(key, "has an invalid duration")),
    }
    match obj.get("mux").and_then(Value::as_object) {
        Some(m) if m.len() == 1 && m.get("allow_reencode").is_some_and(Value::is_boolean) => {}
        _ => return Err(bad(key, "has an invalid mux policy")),
    }
    let streams = obj.get("streams").and_then(Value::as_array).ok_or_else(|| bad(key, "has no streams"))?;
    if streams.is_empty() || streams.len() > MAX_PLAN_STREAMS {
        return Err(bad(key, "must have one or two streams"));
    }
    for st in streams {
        validate_stream(key, st)?;
    }
    Ok(())
}

fn validate_stream(key: &str, st: &Value) -> Result<(), AppError> {
    let o = st.as_object().ok_or_else(|| bad(key, "has an invalid stream"))?;
    let known = ["role", "source", "headers", "ext", "expect_video", "expect_audio", "est_size"];
    if o.keys().any(|k| !known.contains(&k.as_str())) {
        return Err(bad(key, "has a stream field that does not exist"));
    }
    if !o.get("role").and_then(Value::as_str).is_some_and(|r| ["Video", "Audio", "Muxed"].contains(&r)) {
        return Err(bad(key, "has an invalid stream role"));
    }
    if !o
        .get("ext")
        .and_then(Value::as_str)
        .is_some_and(|e| (1..=8).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Err(bad(key, "has an invalid stream extension"));
    }
    for f in ["expect_video", "expect_audio"] {
        if !o.get(f).is_some_and(Value::is_boolean) {
            return Err(bad(key, "has an invalid stream flag"));
        }
    }
    match o.get("est_size") {
        None | Some(Value::Null) => {}
        Some(n) if n.as_u64().is_some() => {}
        _ => return Err(bad(key, "has an invalid size")),
    }
    // Header names and values: no line breaks (header injection), bounded.
    let headers = o.get("headers").and_then(Value::as_array).ok_or_else(|| bad(key, "has invalid headers"))?;
    let header_ok = |h: &Value| {
        h.as_array().is_some_and(|p| {
            p.len() == 2
                && p.iter().all(|s| s.as_str().is_some_and(|s| s.len() <= 4096 && !s.chars().any(char::is_control)))
                && p[0]
                    .as_str()
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        })
    };
    if headers.len() > 20 || !headers.iter().all(header_ok) {
        return Err(bad(key, "has invalid headers"));
    }
    let src = o
        .get("source")
        .and_then(Value::as_object)
        .filter(|m| m.len() == 1)
        .ok_or_else(|| bad(key, "has an invalid source"))?;
    let (kind, body) = src.iter().next().ok_or_else(|| bad(key, "has an invalid source"))?;
    let body = body.as_object().ok_or_else(|| bad(key, "has an invalid source"))?;
    let only = |names: &[&str]| body.len() == names.len() && names.iter().all(|n| body.contains_key(*n));
    match kind.as_str() {
        "Progressive" if only(&["url"]) && is_http_url(&body["url"]) => Ok(()),
        "Hls" if only(&["playlist_url"]) && is_http_url(&body["playlist_url"]) => Ok(()),
        "Segments" if only(&["init", "segments"]) => {
            let init_ok = body["init"].is_null() || is_http_url(&body["init"]);
            let segs = body["segments"].as_array();
            if init_ok
                && segs.is_some_and(|s| !s.is_empty() && s.len() <= MAX_PLAN_SEGMENTS && s.iter().all(is_http_url))
            {
                Ok(())
            } else {
                Err(bad(key, "has an invalid segment list"))
            }
        }
        _ => Err(bad(key, "has an invalid source")),
    }
}

/// (deepest nesting, number of values)
fn measure(v: &Value) -> (usize, usize) {
    fn go(v: &Value, depth: usize, nodes: &mut usize, deepest: &mut usize) {
        *nodes += 1;
        *deepest = (*deepest).max(depth);
        if *nodes > MAX_MEDIA_NODES * 2 {
            return; // enough to know it is too big
        }
        match v {
            Value::Array(a) => a.iter().for_each(|x| go(x, depth + 1, nodes, deepest)),
            Value::Object(m) => m.values().for_each(|x| go(x, depth + 1, nodes, deepest)),
            _ => {}
        }
    }
    let (mut nodes, mut deepest) = (0, 0);
    go(v, 1, &mut nodes, &mut deepest);
    (deepest, nodes)
}

#[cfg(test)]
mod tests;
