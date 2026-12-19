"use strict";

/* Shared helpers: backend bridge, state, formatting, file kinds. */

const tauri = window.__TAURI__;
const invoke = (cmd, args) => tauri.core.invoke(cmd, args);
const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];

const state = {
  tasks: new Map(),
  settings: null,
  lang: "fa",
  filter: { type: "all", value: "" },
  sort: { key: "created", dir: "desc" },
  selected: new Set(),
  anchor: null,
  search: "",
  tools: null,
  analyzeSeq: 0,
  speedHist: [],
  taskHist: new Map(),
  lastClip: "",
  sessionDone: false,
  features: {},
};

/* ---------------- i18n ---------------- */

const t = (key, vars = {}) => {
  const s = (I18N[state.lang] && I18N[state.lang][key]) || I18N.en[key] || key;
  return s.replace(/\{(\w+)\}/g, (_, k) => vars[k] ?? "");
};
const locale = () => (state.lang === "fa" ? "fa-IR" : "en-US");
const num = (n, digits = 1) => new Intl.NumberFormat(locale(), { maximumFractionDigits: digits }).format(n);

function fmtBytes(n) {
  if (n == null) return "";
  const units = state.lang === "fa" ? ["بایت", "کیلوبایت", "مگابایت", "گیگابایت", "ترابایت"] : ["B", "KB", "MB", "GB", "TB"];
  let v = n, i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return `${num(v, i === 0 ? 0 : i >= 3 ? 2 : 1)} ${units[i]}`;
}
/* Never show a password that is part of a link (https://user:password@host/...). */
const maskUrl = (u) => String(u).replace(/^([a-z][a-z0-9+.-]*:\/\/)[^/@\s]*@/i, "$1");

/* Phone cards use the short form of the reference design: 3.69g / 3.89g (the Persian UI keeps its full units). */
function fmtBytesShort(n) {
  if (n == null) return "";
  if (state.lang === "fa") return fmtBytes(n);
  const u = ["b", "k", "m", "g", "t"];
  let v = n, i = 0;
  while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
  return `${v.toFixed(i === 0 ? 0 : 2)}${u[i]}`;
}
const fmtSpeed = (n) => (n > 0 ? `${fmtBytes(n)}${state.lang === "fa" ? "/ث" : "/s"}` : "");

function fmtClock(secs) {
  if (!isFinite(secs) || secs < 0) return "";
  const h = Math.floor(secs / 3600), m = Math.floor((secs % 3600) / 60), s = Math.round(secs % 60);
  const p = (x) => num(x, 0).padStart(state.lang === "fa" ? 1 : 2, state.lang === "fa" ? "۰" : "0");
  return h ? `${num(h, 0)}:${p(m)}:${p(s)}` : `${num(m, 0)}:${p(s)}`;
}
const fmtEta = (secs) => (isFinite(secs) && secs > 0 ? fmtClock(secs) : "");

function fmtDate(ms) {
  if (!ms) return "";
  try {
    return new Intl.DateTimeFormat(state.lang === "fa" ? "fa-IR-u-ca-persian" : "en-GB", { dateStyle: "short", timeStyle: "short" }).format(new Date(ms));
  } catch { return new Date(ms).toLocaleString(); }
}

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

function errText(e) {
  if (!e) return t("err_generic");
  if (typeof e === "string") return e;
  return (state.lang === "fa" ? e.message_fa : e.message) || e.message || t("err_generic");
}

const icon = (name, cls = "") => `<svg class="i ${cls}" aria-hidden="true"><use href="#i-${name}"/></svg>`;

/* ---------------- file kinds & IDM categories ---------------- */

const EXT = {
  video: "mp4 mkv avi mov webm flv wmv m4v ts 3gp mpg mpeg ogv".split(" "),
  audio: "mp3 m4a aac flac wav ogg opus wma aiff mka".split(" "),
  archive: "zip rar 7z tar gz bz2 xz iso cab tgz zst".split(" "),
  doc: "pdf doc docx xls xlsx ppt pptx txt epub csv rtf odt mobi".split(" "),
  app: "exe msi apk dmg deb rpm appimage bat msix pkg jar".split(" "),
  image: "jpg jpeg png gif webp svg bmp heic avif tif tiff ico".split(" "),
};
/* IDM groups: Compressed, Documents, Music, Programs, Video; everything else is "Other". */
const CAT_OF = { video: "video", audio: "music", archive: "compressed", doc: "documents", app: "programs", image: "other", other: "other", torrent: "other" };
const KIND_ICON = { video: "video", audio: "audio", archive: "archive", doc: "doc", app: "app", image: "image", other: "file", torrent: "net" };

function taskKind(task) {
  if (task.job && task.job.type === "torrent") return "torrent";
  const name = (task.dest || task.title || "").split(/[\\/]/).pop().toLowerCase();
  const ext = name.includes(".") ? name.split(".").pop() : "";
  for (const [k, list] of Object.entries(EXT)) if (list.includes(ext)) return k;
  if (task.job && task.job.type === "media") {
    const s = task.job.plan.streams;
    if (s.some((x) => x.expect_video)) return "video";
    if (s.some((x) => x.expect_audio)) return "audio";
    return "image";
  }
  return "other";
}
const taskCategory = (task) => CAT_OF[taskKind(task)];
const kindColor = (k) => `var(--c-${k})`;

const ACTIVE = ["queued", "downloading", "muxing", "validating"];
const isActive = (task) => ACTIVE.includes(task.status);
const isResumable = (task) => ["paused", "failed", "cancelled"].includes(task.status);

/* ---------------- UI-only preferences, persisted with the settings ---------------- */

const FX_FULL = { ui: 1, progress: 1, bg: 1, done: 1, theme: 1 };
const FX_REDUCED = { ui: 1, progress: 0, bg: 0, done: 0, theme: 0 };
const FX_LIGHT = { ui: 1, progress: 1, bg: 0, done: 1, theme: 1 }; // no endlessly animated blurred background
const FX_OFF = { ui: 0, progress: 0, bg: 0, done: 0, theme: 0 };
const UI_DEFAULTS = {
  fxMode: "auto", fxFlags: FX_FULL, density: "comfortable", zoom: 100,
  clip: true, sound: true, resume: true, afterDone: "none", dup: "ask", shortcuts: {},
  sched: { queue: "all", on: false, start: "23:00", stopOn: false, stop: "07:00", days: [0, 1, 2, 3, 4, 5, 6] },
};
const uiPref = (k) => (state.settings && state.settings.ui && state.settings.ui[k] !== undefined ? state.settings.ui[k] : UI_DEFAULTS[k]);

let uiSaveTimer = 0;
function setUiPref(k, v) {
  if (!state.settings) return;
  state.settings.ui = { ...(state.settings.ui || {}), [k]: v };
  clearTimeout(uiSaveTimer);
  uiSaveTimer = setTimeout(() => saveSettings({ ui: state.settings.ui }), 300);
}

async function saveSettings(patch) {
  try {
    const next = await invoke("save_settings", { settings: { ...state.settings, ...patch } });
    state.settings = next;
    return true;
  } catch (e) { toast(errText(e), true); return false; }
}

/* ---------------- toasts ---------------- */

function toast(text, isErr = false, action = null) {
  const el = document.createElement("div");
  el.className = "toast" + (isErr ? " err" : "");
  el.append(Object.assign(document.createElement("span"), { textContent: text }));
  if (action) {
    const b = document.createElement("button");
    b.type = "button"; b.textContent = action.label;
    b.onclick = () => { action.run(); dismiss(); };
    el.append(b);
  }
  $("#toasts").append(el);
  const dismiss = () => { el.classList.add("out"); setTimeout(() => el.remove(), 260); };
  setTimeout(dismiss, action ? 9000 : isErr ? 6500 : 3000);
}

const debounce = (fn, ms) => { let h = 0; return (...a) => { clearTimeout(h); h = setTimeout(() => fn(...a), ms); }; };


/* ---------------- schedules (IDM-style: several, each with its own times, days, queue, speed limit and finish action) ---- */

const ALL_DAYS = [0, 1, 2, 3, 4, 5, 6];
/** The list of schedules; the single schedule of older versions becomes the first one. */
function getSchedules() {
  const list = uiPref("schedules");
  if (Array.isArray(list)) return list;
  const old = uiPref("sched");
  if (old && (old.on || old.stopOn)) {
    return [{ id: "s1", name: "", on: !!old.on, start: old.start || "23:00", stopOn: !!old.stopOn, stop: old.stop || "07:00", days: old.days || ALL_DAYS, queue: old.queue || "all", limit: 0, after: "none" }];
  }
  return [];
}
