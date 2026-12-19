"use strict";

const tauri = window.__TAURI__;
const invoke = (cmd, args) => tauri.core.invoke(cmd, args);

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];

const state = {
  tasks: new Map(),
  filter: "all",
  settings: null,
  lang: "fa",
  analysis: null,
  analyzeSeq: 0,
  tools: null,
};

/* ---------------- i18n & formatting ---------------- */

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
  return `${num(v, i === 0 ? 0 : 1)} ${units[i]}`;
}

function fmtSpeed(n) {
  return n > 0 ? `${fmtBytes(n)}${state.lang === "fa" ? "/ث" : "/s"}` : "";
}

function fmtEta(secs) {
  if (!isFinite(secs) || secs <= 0) return "";
  const m = Math.floor(secs / 60), s = Math.round(secs % 60);
  const txt = m >= 60 ? `${num(Math.floor(m / 60), 0)}:${String(m % 60).padStart(2, "0")}:${String(s).padStart(2, "0")}` : `${num(m, 0)}:${String(s).padStart(2, "0")}`;
  return `${txt} ${t("left")}`;
}

function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

function errText(e) {
  if (!e) return t("err_generic");
  if (typeof e === "string") return e;
  return (state.lang === "fa" ? e.message_fa : e.message) || e.message || t("err_generic");
}

function applyStaticText() {
  document.documentElement.lang = state.lang;
  document.documentElement.dir = state.lang === "fa" ? "rtl" : "ltr";
  $$("[data-i18n]").forEach((el) => (el.textContent = t(el.dataset.i18n)));
  $$("[data-i18n-placeholder]").forEach((el) => el.setAttribute("placeholder", t(el.dataset.i18nPlaceholder)));
  $$("[data-i18n-label]").forEach((el) => el.setAttribute("aria-label", t(el.dataset.i18nLabel)));
  document.title = "Nova";
}

function applyTheme() {
  const th = state.settings?.theme || "system";
  if (th === "system") document.documentElement.removeAttribute("data-theme");
  else document.documentElement.setAttribute("data-theme", th);
}

/* ---------------- toasts ---------------- */

function toast(text, isErr = false) {
  const el = document.createElement("div");
  el.className = "toast" + (isErr ? " err" : "");
  el.textContent = text;
  $("#toasts").append(el);
  setTimeout(() => el.remove(), isErr ? 6000 : 2800);
}

/* ---------------- tasks ---------------- */

const ICONS = {
  file: '<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5"/>',
  video: '<rect x="3" y="5" width="18" height="14" rx="3"/><path d="m10 9.5 5 2.5-5 2.5z"/>',
  audio: '<path d="M9 18V6l10-2v12"/><circle cx="7" cy="18" r="2.5"/><circle cx="17" cy="16" r="2.5"/>',
  image: '<rect x="3" y="4" width="18" height="16" rx="3"/><circle cx="9" cy="10" r="1.8"/><path d="m4 17 5-4.5 4 3.5 3-2.5 4 3.5"/>',
  pause: '<path d="M8 5v14M16 5v14"/>',
  play: '<path d="m7 4.5 12 7.5-12 7.5z"/>',
  x: '<path d="m6 6 12 12M18 6 6 18"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  open: '<path d="M14 4h6v6M20 4l-9 9"/><path d="M18 14v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4"/>',
  trash: '<path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/>',
  retry: '<path d="M4 12a8 8 0 1 1 2.3 5.7M4 19v-5h5"/>',
};

const svg = (name, size = 18) =>
  `<svg viewBox="0 0 24 24" width="${size}" height="${size}" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[name]}</svg>`;

function taskIcon(task) {
  if (task.job.type === "file") return "file";
  const plan = task.job.plan;
  const hasVideo = plan.streams.some((s) => s.expect_video);
  const hasAudio = plan.streams.some((s) => s.expect_audio);
  if (hasVideo) return "video";
  if (hasAudio) return "audio";
  return "image";
}

const STATUS_CHIP = { queued: "", downloading: "run", muxing: "check", validating: "check", paused: "", done: "ok", failed: "bad", cancelled: "bad" };

function stageRail(task) {
  if (task.job.type !== "media") return "";
  const plan = task.job.plan;
  const checks = plan.streams.some((s) => s.expect_video || s.expect_audio);
  if (!checks) return "";
  const steps = [["download", t("st_download")]];
  if (plan.streams.length > 1) steps.push(["mux", t("st_mux")]);
  steps.push(["check", t("st_check")], ["done", t("st_done")]);
  const idx = { queued: 0, downloading: 0, paused: 0, failed: 0, cancelled: 0, muxing: steps.findIndex((s) => s[0] === "mux"), validating: steps.findIndex((s) => s[0] === "check"), done: steps.length - 1 }[task.status];
  const html = steps
    .map(([key, label], i) => {
      const mode = ["downloading", "queued"].includes(task.status) ? " go" : ["muxing", "validating"].includes(task.status) ? "" : " idle";
      const cls = i < idx || task.status === "done" ? "done" : i === idx ? "now" + mode : "";
      return `<span class="step ${cls}"><span class="dot"></span>${esc(label)}</span>${i < steps.length - 1 ? '<span class="bar"></span>' : ""}`;
    })
    .join("");
  return `<div class="rail">${html}</div>`;
}

function actionsFor(task) {
  const b = (act, icon, label) => `<button class="act" type="button" data-act="${act}" title="${esc(label)}" aria-label="${esc(label)}">${svg(icon)}</button>`;
  const out = [];
  switch (task.status) {
    case "queued": case "downloading": case "muxing": case "validating":
      if (task.status !== "muxing" && task.status !== "validating") out.push(b("pause", "pause", t("a_pause")));
      out.push(b("cancel", "x", t("a_cancel")));
      break;
    case "paused":
      out.push(b("resume", "play", t("a_resume")), b("cancel", "x", t("a_cancel")));
      break;
    case "failed": case "cancelled":
      out.push(b("resume", "retry", t("a_retry")));
      break;
    case "done":
      out.push(b("open", "open", t("a_open")), b("reveal", "folder", t("a_reveal")));
      break;
  }
  out.push(b("remove", "trash", t("a_remove")));
  return out.join("");
}

function taskHtml(task) {
  const pct = Math.round(Math.max(0, Math.min(1, task.progress)) * 100);
  const meta = [];
  if (task.status === "done") {
    if (task.total) meta.push(fmtBytes(task.total));
  } else {
    if (task.total) meta.push(`${fmtBytes(task.downloaded)} / ${fmtBytes(task.total)}`);
    else if (task.downloaded) meta.push(fmtBytes(task.downloaded));
    if (task.status === "downloading") {
      const sp = fmtSpeed(task.speed);
      if (sp) meta.push(sp);
      if (task.speed > 0 && task.total) meta.push(fmtEta((task.total - task.downloaded) / task.speed));
    }
  }
  if (!["done", "failed", "cancelled"].includes(task.status) || task.status === "failed") meta.push(`${num(pct, 0)}٪`.replace("٪", state.lang === "fa" ? "٪" : "%"));
  const showBar = !["done"].includes(task.status);
  return `
    <div class="task-ico">${svg(taskIcon(task), 22)}</div>
    <div class="task-body">
      <div class="task-head">
        <span class="task-title" title="${esc(task.title)}">${esc(task.title)}</span>
        <span class="chip ${STATUS_CHIP[task.status]}">${esc(t("s_" + task.status))}</span>
      </div>
      <div class="task-meta">${meta.map((m) => `<span>${esc(m)}</span>`).join("")}</div>
      ${showBar ? `<div class="track" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${pct}"><div class="fill" style="inline-size:${pct}%"></div></div>` : ""}
      ${stageRail(task)}
      ${task.status === "failed" && task.error ? `<div class="task-err">${esc(errText(task.error))}</div>` : ""}
    </div>
    <div class="task-actions">${actionsFor(task)}</div>`;
}

function visible(task) {
  const active = ["queued", "downloading", "muxing", "validating", "paused"].includes(task.status);
  return state.filter === "all" || (state.filter === "active" ? active : task.status === "done");
}

function renderTasks() {
  const list = $("#tasks");
  const tasks = [...state.tasks.values()].sort((a, b) => b.created_ms - a.created_ms).filter(visible);
  const wanted = new Set(tasks.map((x) => x.id));
  $$("li.task", list).forEach((li) => { if (!wanted.has(li.dataset.id)) li.remove(); });
  let prev = null;
  for (const task of tasks) {
    let li = list.querySelector(`li[data-id="${CSS.escape(task.id)}"]`);
    if (!li) { li = document.createElement("li"); li.className = "task"; li.dataset.id = task.id; }
    li.dataset.status = task.status;
    li.innerHTML = taskHtml(task);
    const expected = prev ? prev.nextSibling : list.firstChild;
    if (li !== expected) list.insertBefore(li, expected);
    prev = li;
  }
  $("#empty").hidden = state.tasks.size > 0;
  $("#count").textContent = state.tasks.size ? t("items_count", { n: num(state.tasks.size, 0) }) : "";
}

function upsertTask(task) { state.tasks.set(task.id, task); renderTasks(); }

async function taskAction(id, act) {
  try {
    if (act === "pause") await invoke("pause_task", { id });
    else if (act === "resume") await invoke("resume_task", { id });
    else if (act === "cancel") await invoke("cancel_task", { id });
    else if (act === "reveal") await invoke("reveal_task", { id });
    else if (act === "open") await invoke("open_task", { id });
    else if (act === "remove") {
      const task = state.tasks.get(id);
      const del = task && task.status === "done" && confirm(t("confirm_remove_file"));
      await invoke("remove_task", { id, deleteFile: !!del });
    }
  } catch (e) { toast(errText(e), true); }
}

/* ---------------- add / analyze ---------------- */

function dlg(id) { return document.getElementById(id); }

function openDialog(d) { if (!d.open) d.showModal(); }

async function analyze(url) {
  const body = $("#add-body");
  const seq = ++state.analyzeSeq;
  body.innerHTML = `<h2 class="dlg-title" id="add-dlg-title"><span class="spinner"></span> ${esc(t("analyzing"))}</h2>
    <p class="dlg-sub" dir="ltr" style="text-align:start;overflow-wrap:anywhere">${esc(url)}</p>
    <div class="dlg-actions"><button class="ghost" type="button" id="btn-abort">${esc(t("cancel"))}</button></div>`;
  openDialog(dlg("dlg-add"));
  $("#btn-abort").onclick = () => { state.analyzeSeq++; invoke("cancel_analyze"); dlg("dlg-add").close(); };
  try {
    const result = await invoke("analyze_link", { url });
    if (seq !== state.analyzeSeq) return;
    state.analysis = { url, result };
    renderAnalysis();
  } catch (e) {
    if (seq !== state.analyzeSeq) return;
    body.innerHTML = `<h2 class="dlg-title" id="add-dlg-title">${esc(t("analyze"))}</h2>
      <div class="err-box">${esc(errText(e))}</div>
      <div class="dlg-actions"><button class="ghost" type="button" id="btn-close-add">${esc(t("close"))}</button></div>`;
    $("#btn-close-add").onclick = () => dlg("dlg-add").close();
  }
}

function optionRow(o, name, checked) {
  const codec = `<span class="codecs">${[o.container, o.video_codec, o.audio_codec].filter(Boolean).map((x) => `<span>${esc(x)}</span>`).join("")}</span>`;
  return `<label class="opt">
    <input type="radio" name="${name}" value="${esc(o.id)}" ${checked ? "checked" : ""}>
    <span class="opt-main"><span class="opt-label">${esc(o.label)}</span><span class="opt-sub">${codec}${o.needs_mux ? `<span class="badge">${esc(t("needs_mux"))}</span>` : ""}</span></span>
    <span class="opt-size">${o.est_size ? "≈ " + esc(fmtBytes(o.est_size)) : ""}</span>
  </label>`;
}

function pickByPolicy(options, policy) {
  const video = options.filter((o) => o.kind === "Video");
  const audio = options.filter((o) => o.kind === "Audio");
  const images = options.filter((o) => o.kind === "Image");
  const h = (o) => o.height || 0;
  switch (policy) {
    case "audio": return audio[0] || null;
    case "small": return [...video].sort((a, b) => (a.est_size ?? Infinity) - (b.est_size ?? Infinity) || h(a) - h(b))[0] || audio[0] || images[0] || null;
    case "720": case "480": {
      const cap = Number(policy);
      return [...video].filter((o) => h(o) <= cap).sort((a, b) => h(b) - h(a))[0] || null;
    }
    default: return [...video].sort((a, b) => h(b) - h(a))[0] || audio[0] || images[0] || null;
  }
}

function renderAnalysis() {
  const { url, result } = state.analysis;
  const body = $("#add-body");
  if (result.kind === "file") {
    body.innerHTML = `<h2 class="dlg-title" id="add-dlg-title">${esc(result.name)}</h2>
      <p class="dlg-sub">${result.size ? esc(fmtBytes(result.size)) + " — " : ""}${esc(result.resumable ? t("file_resumable") : t("file_not_resumable"))}</p>
      <div class="dlg-actions"><button class="ghost" type="button" id="btn-close-add">${esc(t("cancel"))}</button><button class="primary" type="button" id="btn-start">${esc(t("start"))}</button></div>`;
    $("#btn-close-add").onclick = () => dlg("dlg-add").close();
    $("#btn-start").onclick = async () => {
      try { await invoke("add_file", { url: result.url, name: result.name }); finishAdd(); } catch (e) { toast(errText(e), true); }
    };
    return;
  }
  const info = result.info;
  const multi = info.items.length > 1;
  let inner = `<h2 class="dlg-title" id="add-dlg-title">${esc(info.title)}</h2>`;
  inner += `<p class="dlg-sub">${info.uploader ? esc(info.uploader) + " — " : ""}<span dir="ltr">${esc(info.adapter_id)}</span>${multi ? " — " + esc(t("items_count", { n: num(info.items.length, 0) })) : ""}</p>`;
  if (!multi) {
    const opts = info.items[0].options;
    const video = opts.filter((o) => o.kind === "Video");
    const audio = opts.filter((o) => o.kind === "Audio");
    const images = opts.filter((o) => o.kind === "Image");
    const first = video[0] || audio[0] || images[0];
    inner += `<div class="opts">`;
    if (video.length) inner += `<div class="opt-group-title">${esc(t("quality"))}</div>` + video.map((o) => optionRow(o, "opt", o === first)).join("");
    if (audio.length) inner += `<div class="opt-group-title">${esc(t("audio_only"))}</div>` + audio.map((o) => optionRow(o, "opt", o === first)).join("");
    if (images.length) inner += `<div class="opt-group-title">${esc(t("images"))}</div>` + images.map((o) => optionRow(o, "opt", o === first)).join("");
    inner += `</div>`;
  } else {
    inner += `<div class="opt-group-title">${esc(t("pick_items"))}</div><div class="items">` +
      info.items.map((it, i) => `<label class="item"><input type="checkbox" data-i="${i}" checked><span>${esc(it.title)}</span></label>`).join("") + `</div>
      <label class="row"><span class="row-title">${esc(t("policy"))}</span>
      <select id="policy"><option value="best">${esc(t("policy_best"))}</option><option value="small">${esc(t("policy_small"))}</option><option value="720">${esc(t("policy_720"))}</option><option value="480">${esc(t("policy_480"))}</option><option value="audio">${esc(t("policy_audio"))}</option></select></label>`;
  }
  inner += `<div class="dlg-actions"><button class="ghost" type="button" id="btn-close-add">${esc(t("cancel"))}</button><button class="primary" type="button" id="btn-start">${esc(t("queue_it"))}</button></div>`;
  body.innerHTML = inner;
  $("#btn-close-add").onclick = () => dlg("dlg-add").close();
  $("#btn-start").onclick = async () => {
    let chosen = [];
    if (!multi) {
      const id = ($('input[name="opt"]:checked', body) || {}).value;
      const o = info.items[0].options.find((x) => x.id === id);
      if (o) chosen.push({ item: info.items[0], option: o });
    } else {
      const policy = $("#policy").value;
      $$('input[type="checkbox"]:checked', body).forEach((c) => {
        const item = info.items[Number(c.dataset.i)];
        const option = pickByPolicy(item.options, policy);
        if (option) chosen.push({ item, option });
      });
    }
    if (!chosen.length) { toast(t("nothing_selected"), true); return; }
    try {
      await invoke("add_media", { items: chosen.map(({ item, option }) => ({ source_url: info.source_url, title: multi ? item.title : (info.items[0].title || info.title), plan: option.plan })) });
      finishAdd();
    } catch (e) { toast(errText(e), true); }
  };
}

function finishAdd() {
  dlg("dlg-add").close();
  $("#url").value = "";
  toast(t("added"));
}

/* ---------------- settings ---------------- */

async function saveSettings(patch) {
  try {
    state.settings = await invoke("save_settings", { settings: { ...state.settings, ...patch } });
    const langChanged = patch.language !== undefined;
    applyTheme();
    if (langChanged) { state.lang = state.settings.language; applyStaticText(); renderTasks(); }
    return true;
  } catch (e) { toast(errText(e), true); return false; }
}

function selectHtml(id, options, value) {
  return `<select id="${id}">${options.map(([v, l]) => `<option value="${esc(v)}" ${String(v) === String(value) ? "selected" : ""}>${esc(l)}</option>`).join("")}</select>`;
}

async function openSettings() {
  const s = state.settings;
  const body = $("#settings-body");
  const nums = (max) => Array.from({ length: max }, (_, i) => [i + 1, num(i + 1, 0)]);
  body.innerHTML = `<h2 class="dlg-title" id="settings-title">${esc(t("set_title"))}</h2>
    <div class="row"><span class="row-title">${esc(t("set_language"))}</span>${selectHtml("s-lang", [["fa", "فارسی"], ["en", "English"]], s.language)}</div>
    <div class="row"><span class="row-title">${esc(t("set_theme"))}</span>${selectHtml("s-theme", [["system", t("theme_system")], ["light", t("theme_light")], ["dark", t("theme_dark")]], s.theme)}</div>
    <div class="row"><div><div class="row-title">${esc(t("set_folder"))}</div><p class="row-desc path" id="s-folder-path">${esc(s.effective_download_dir)}</p></div><button class="ghost" type="button" id="s-folder">${esc(t("choose"))}</button></div>
    <div class="row"><span class="row-title">${esc(t("set_connections"))}</span>${selectHtml("s-conn", nums(16), s.connections)}</div>
    <div class="row"><span class="row-title">${esc(t("set_concurrent"))}</span>${selectHtml("s-conc", nums(8), s.max_concurrent)}</div>
    <div class="row"><div><div class="row-title">${esc(t("set_deep"))}</div><p class="row-desc">${esc(t("set_deep_d"))}</p></div><input class="toggle" type="checkbox" id="s-deep" ${s.deep_check ? "checked" : ""}></div>
    <div class="row"><div><div class="row-title">${esc(t("set_reencode"))}</div><p class="row-desc">${esc(t("set_reencode_d"))}</p></div><input class="toggle" type="checkbox" id="s-reenc" ${s.allow_reencode ? "checked" : ""}></div>
    <div class="row"><div><div class="row-title">${esc(t("set_cookies"))}</div><p class="row-desc">${esc(t("set_cookies_d"))}</p>
      <p class="row-desc path" id="s-cookie-path">${esc(s.cookies_file || t("cookies_none"))}</p>
      <label class="row-desc" style="display:flex;gap:8px;align-items:flex-start;margin-top:6px"><input type="checkbox" id="s-cookie-ok" ${s.cookies_file ? "checked" : ""}><span>${esc(t("set_cookies_consent"))}</span></label></div>
      <div style="display:grid;gap:6px"><button class="ghost" type="button" id="s-cookie-pick">${esc(t("choose"))}</button><button class="ghost" type="button" id="s-cookie-clear">${esc(t("remove"))}</button></div></div>
    <div class="opt-group-title">${esc(t("tools"))}</div><div id="tools-box"><span class="spinner"></span></div>
    <p class="note">${esc(t("about"))}</p>
    <div class="dlg-actions"><button class="primary" type="button" id="s-close">${esc(t("close"))}</button></div>`;
  openDialog(dlg("dlg-settings"));
  $("#s-close").onclick = () => dlg("dlg-settings").close();
  $("#s-lang").onchange = async (e) => { if (await saveSettings({ language: e.target.value })) openSettings(); };
  $("#s-theme").onchange = (e) => saveSettings({ theme: e.target.value });
  $("#s-conn").onchange = (e) => saveSettings({ connections: Number(e.target.value) });
  $("#s-conc").onchange = (e) => saveSettings({ max_concurrent: Number(e.target.value) });
  $("#s-deep").onchange = (e) => saveSettings({ deep_check: e.target.checked });
  $("#s-reenc").onchange = (e) => saveSettings({ allow_reencode: e.target.checked });
  $("#s-folder").onclick = async () => {
    const dir = await tauri.dialog.open({ directory: true, multiple: false });
    if (dir && (await saveSettings({ download_dir: dir }))) $("#s-folder-path").textContent = state.settings.effective_download_dir;
  };
  $("#s-cookie-pick").onclick = async () => {
    if (!$("#s-cookie-ok").checked) { toast(t("set_cookies_consent"), true); return; }
    const f = await tauri.dialog.open({ multiple: false, filters: [{ name: "cookies", extensions: ["txt"] }] });
    if (f && (await saveSettings({ cookies_file: f }))) $("#s-cookie-path").textContent = f;
  };
  $("#s-cookie-clear").onclick = async () => {
    if (await saveSettings({ cookies_file: null })) { $("#s-cookie-path").textContent = t("cookies_none"); $("#s-cookie-ok").checked = false; }
  };
  loadTools();
}

async function loadTools() {
  const box = $("#tools-box");
  try {
    const st = await invoke("tools_status");
    state.tools = st;
    const line = (name, ok, val) => `<div class="tool-line"><span>${esc(name)}</span><span class="${ok ? "ok" : "no"}" dir="ltr">${esc(ok ? val : t("missing"))}</span></div>`;
    box.innerHTML = line(t("tool_ffmpeg"), !!st.ffmpeg, (st.ffmpeg || "").replace(/^ffmpeg version\s*/i, "").split(" ")[0]) +
      line(t("tool_ytdlp"), !!st.ytdlp, st.ytdlp || "") +
      `<div class="tool-line"><span>${esc(t("adapters"))}</span><span dir="ltr">${esc(st.adapters.map((a) => `${a.id} ${a.status}`).join(", "))}</span></div>
       <div style="margin-top:8px"><button class="ghost" type="button" id="btn-upd">${esc(t("update_ytdlp"))}</button></div>`;
    $("#btn-upd").onclick = async (e) => {
      const btn = e.currentTarget;
      btn.disabled = true; btn.textContent = t("updating");
      try { await invoke("update_ytdlp"); toast(t("updated")); await loadTools(); } catch (err) { toast(errText(err), true); btn.disabled = false; btn.textContent = t("update_ytdlp"); }
    };
  } catch (e) { box.textContent = errText(e); }
}

/* ---------------- wiring ---------------- */

async function submitUrl() {
  const url = $("#url").value.trim();
  if (!url) { toast(t("err_empty_url"), true); $("#url").focus(); return; }
  analyze(url);
}

async function init() {
  $("#add-form").addEventListener("submit", (e) => { e.preventDefault(); submitUrl(); });
  $("#btn-paste").addEventListener("click", async () => {
    try { const text = await navigator.clipboard.readText(); if (text) { $("#url").value = text.trim(); submitUrl(); } }
    catch { toast(t("err_clipboard"), true); $("#url").focus(); }
  });
  $("#btn-settings").addEventListener("click", openSettings);
  $("#tabs").addEventListener("click", (e) => {
    const b = e.target.closest("button[data-filter]");
    if (!b) return;
    state.filter = b.dataset.filter;
    $$("#tabs button").forEach((x) => x.setAttribute("aria-selected", String(x === b)));
    renderTasks();
  });
  $("#tasks").addEventListener("click", (e) => {
    const btn = e.target.closest("button[data-act]");
    const li = e.target.closest("li.task");
    if (btn && li) taskAction(li.dataset.id, btn.dataset.act);
  });
  document.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "v" && document.activeElement === document.body) { $("#url").focus(); }
  });

  tauri.event.listen("task-updated", (e) => upsertTask(e.payload));
  tauri.event.listen("task-removed", (e) => { state.tasks.delete(e.payload); renderTasks(); });

  state.settings = await invoke("get_settings");
  state.lang = state.settings.language;
  applyTheme();
  applyStaticText();
  (await invoke("list_tasks")).forEach((x) => state.tasks.set(x.id, x));
  renderTasks();
}

init().catch((e) => toast(errText(e), true));
