"use strict";

/* Dialogs: add link, file info / quality picker, batch, status, properties, scheduler, options, speed popover. */

function openDialog(d) {
  // A dialog that is still playing its closing animation may be reopened right away.
  clearTimeout(d._closeTimer);
  d.classList.remove("closing");
  if (!d.open) d.showModal();
}
function closeDialog(d) {
  if (!d.open) return;
  if (!fx.flag("ui")) return d.close();
  d.classList.add("closing");
  clearTimeout(d._closeTimer);
  d._closeTimer = setTimeout(() => { d.close(); d.classList.remove("closing"); }, 190);
}
document.addEventListener("cancel", (e) => { if (e.target.tagName === "DIALOG") { e.preventDefault(); closeDialog(e.target); } }, true);

const dlgBtns = (...b) => `<div class="dlg-actions">${b.join("")}</div>`;
const btn = (id, cls, label, ico = "") => `<button class="${cls}" type="button" id="${id}">${ico ? icon(ico) : ""}<span>${esc(label)}</span></button>`;

/* ---------------- questions ---------------- */

// Not window.confirm: in the app Tauri's dialog plugin replaces it with an async function, so `if (confirm(...))` was
// always true and nothing was really asked.

/** Resolves to the id of the chosen button, or null when the dialog is dismissed. The first button has the focus. */
function askUser(message, choices) {
  return new Promise((resolve) => {
    const d = document.createElement("dialog");
    d.className = "ask";
    d.innerHTML = `<div class="dlg-body"><p class="ask-text" dir="auto">${esc(message)}</p>${dlgBtns(...choices.map((c) => `<button type="button" class="${c.cls || "ghost"}" data-v="${c.id}"><span>${esc(c.label)}</span></button>`))}</div>`;
    let answer = null;
    d.addEventListener("click", (e) => { const b = e.target.closest("button[data-v]"); if (b) { answer = b.dataset.v; closeDialog(d); } });
    d.addEventListener("close", () => { d.remove(); resolve(answer); }, { once: true });
    document.body.append(d);
    openDialog(d);
  });
}
const confirmUser = async (message) =>
  (await askUser(message, [{ id: "no", label: t("cancel") }, { id: "yes", label: t("ok"), cls: "primary" }])) === "yes";

/* ---------------- downloads the person already has ---------------- */

const findDuplicates = async (query) => {
  try { return (await invoke("find_duplicates", query)) || []; } catch { return []; }   // a warning never blocks adding
};
const unfinishedOf = (found) => found.find((d) => d.task_id && (d.status === "paused" || d.status === "failed"));

/**
 * Asks before adding what the person already has. True: go on and add. `seen` keeps what was already accepted during
 * this add, so that one download is not asked about twice.
 */
async function passDuplicates(query, seen = new Set()) {
  const policy = uiPref("dup");
  if (policy === "rename") return true;
  const found = (await findDuplicates(query)).filter((d) => !seen.has(d.path));
  if (!found.length) return true;
  if (policy === "skip") { toast(t("dup_skipped")); return false; }
  const old = unfinishedOf(found);
  const done = found.find((d) => d.task_id && d.status === "done");
  const shown = old || done || found[0];
  const choices = [{ id: "cancel", label: t("cancel") }];
  if (old) choices.push({ id: "resume", label: t("dup_resume"), cls: "primary" });
  else if (done) choices.push({ id: "show", label: t("dup_show") });
  choices.push({ id: "add", label: t("dup_again"), cls: old ? "ghost" : "primary" });
  const answer = await askUser(`${t("dup_q_" + shown.reason, { n: shown.name, p: shown.path })}\n${t("dup_keeps")}`, choices);
  if (answer === "add") { found.forEach((d) => seen.add(d.path)); return true; }
  try {
    if (answer === "resume") await invoke("resume_task", { id: old.task_id });
    if (answer === "show") await invoke("reveal_task", { id: done.task_id });
  } catch (e) { toast(errText(e), true); }
  return false;
}

/* ---------------- add link ---------------- */

async function openAddUrl(prefill = "") {
  const body = $("#add-body");
  body.innerHTML = `<h2 class="dlg-title">${icon("link")} ${esc(t("add_title"))}</h2>
    <p class="dlg-sub">${esc(t("sources_hint"))}</p>
    <div style="display:flex;gap:8px"><input id="add-url" type="text" dir="ltr" inputmode="url" spellcheck="false" autocomplete="off" placeholder="https://" value="${esc(prefill)}">
    <button class="ghost" type="button" id="add-paste" title="${esc(t("paste"))}">${icon("paste")}</button></div>
    ${dlgBtns(state.features.torrent ? btn("add-torrent", "ghost", t("tor_pick"), "net") : "", btn("add-grab", "ghost", t("tb_grab"), "globe"), btn("add-batch", "ghost", t("tb_batch"), "list"), btn("add-cancel", "ghost", t("cancel")), btn("add-ok", "primary", t("ok"), "check"))}`;
  openDialog($("#dlg-add"));
  const input = $("#add-url");
  const go = () => { const u = input.value.trim(); if (!u) { toast(t("err_empty_url"), true); input.focus(); return; } analyze(u); };
  $("#add-ok").onclick = go;
  input.onkeydown = (e) => { if (e.key === "Enter") go(); };
  $("#add-cancel").onclick = () => closeDialog($("#dlg-add"));
  $("#add-batch").onclick = () => { closeDialog($("#dlg-add")); openBatch(); };
  $("#add-grab").onclick = () => { const u = input.value.trim(); closeDialog($("#dlg-add")); openGrabber(/^https?:\/\//i.test(u) ? u : ""); };
  if ($("#add-torrent")) $("#add-torrent").onclick = async () => {
    try {
      const pick = await tauri.dialog.open({ multiple: false, filters: [{ name: "Torrent", extensions: ["torrent"] }] });
      if (!pick) return;
      const id = await invoke("add_torrent_path", { path: typeof pick === "string" ? pick : pick.path });
      await finishAdd(id, false);
    } catch (e) { toast(errText(e), true); }
  };
  const paste = async () => { try { const x = (await navigator.clipboard.readText()).trim(); if (x) input.value = x; } catch { toast(t("err_clipboard"), true); } };
  $("#add-paste").onclick = paste;
  if (!prefill) {
    try { const x = (await navigator.clipboard.readText()).trim(); if (/^(https?:\/\/|magnet:\?)\S+$/i.test(x) && !input.value) input.value = x; } catch { /* needs permission */ }
  }
  input.focus(); input.select();
}

async function analyze(url) {
  const body = $("#add-body");
  const seen = new Set();
  if (!(await passDuplicates({ url }, seen))) return closeDialog($("#dlg-add"));
  const seq = ++state.analyzeSeq;
  body.innerHTML = `<h2 class="dlg-title"><span class="spinner"></span> ${esc(t("analyzing"))}</h2>
    <p class="dlg-sub" dir="ltr" style="text-align:start">${esc(url)}</p>${dlgBtns(btn("btn-abort", "ghost", t("cancel")))}`;
  openDialog($("#dlg-add"));
  $("#btn-abort").onclick = () => { state.analyzeSeq++; invoke("cancel_analyze"); closeDialog($("#dlg-add")); };
  try {
    const result = await invoke("analyze_link", { url });
    if (seq !== state.analyzeSeq) return;
    renderAnalysis(url, result, seen);
  } catch (e) {
    if (seq !== state.analyzeSeq) return;
    if (e && e.code === "auth_required") return askCredentials(url);
    body.innerHTML = `<h2 class="dlg-title">${icon("info")} ${esc(t("analyze"))}</h2><div class="err-box">${esc(errText(e))}</div>
      ${dlgBtns(btn("btn-retry-add", "ghost", t("back")), btn("btn-close-add", "primary", t("close")))}`;
    $("#btn-close-add").onclick = () => closeDialog($("#dlg-add"));
    $("#btn-retry-add").onclick = () => openAddUrl(url);
  }
}

/* The server answered 401: ask for a user name and password, then analyze the link again with them. */
function askCredentials(url) {
  const body = $("#add-body");
  let host = url;
  try { host = new URL(url).host; } catch { /* keep the raw text */ }
  body.innerHTML = `<h2 class="dlg-title">${icon("info")} ${esc(t("auth_title"))}</h2>
    <p class="dlg-sub" dir="ltr" style="text-align:start">${esc(host)}</p>
    <label class="field"><span>${esc(t("auth_user"))}</span><input id="auth-user" type="text" dir="ltr" autocomplete="username" autocapitalize="none" spellcheck="false"></label>
    <label class="field"><span>${esc(t("auth_pass"))}</span><input id="auth-pass" type="password" dir="ltr" autocomplete="current-password"></label>
    ${dlgBtns(btn("btn-auth-cancel", "ghost", t("cancel")), btn("btn-auth-ok", "primary", t("auth_signin"), "check"))}`;
  const go = () => {
    const user = $("#auth-user").value;
    if (!user) return $("#auth-user").focus();
    const u = new URL(url);
    u.username = user;
    u.password = $("#auth-pass").value;
    analyze(u.toString());
  };
  $("#btn-auth-cancel").onclick = () => closeDialog($("#dlg-add"));
  $("#btn-auth-ok").onclick = go;
  body.onkeydown = (ev) => { if (ev.key === "Enter") { ev.preventDefault(); go(); } };
  setTimeout(() => $("#auth-user").focus(), 50);
}

function optionRow(o, name, checked) {
  const codec = `<span class="codecs">${[o.container, o.video_codec, o.audio_codec].filter(Boolean).map((x) => `<span>${esc(x)}</span>`).join("")}</span>`;
  return `<label class="opt"><input type="radio" name="${name}" value="${esc(o.id)}" ${checked ? "checked" : ""}>
    <span class="opt-main"><span class="opt-label">${esc(o.label)}</span><span class="opt-sub">${codec}${o.needs_mux ? `<span class="badge">${esc(t("needs_mux"))}</span>` : ""}</span></span>
    <span class="opt-size">${o.est_size ? "≈ " + esc(fmtBytes(o.est_size)) : ""}</span></label>`;
}

function pickByPolicy(options, policy) {
  const video = options.filter((o) => o.kind === "Video"), audio = options.filter((o) => o.kind === "Audio"), images = options.filter((o) => o.kind === "Image");
  const h = (o) => o.height || 0;
  switch (policy) {
    case "audio": return audio[0] || null;
    case "small": return [...video].sort((a, b) => (a.est_size ?? Infinity) - (b.est_size ?? Infinity) || h(a) - h(b))[0] || audio[0] || images[0] || null;
    case "720": case "480": return [...video].filter((o) => h(o) <= Number(policy)).sort((a, b) => h(b) - h(a))[0] || null;
    default: return [...video].sort((a, b) => h(b) - h(a))[0] || audio[0] || images[0] || null;
  }
}

async function finishAdd(ids, later) {
  if (later) for (const id of [].concat(ids)) { try { await invoke("pause_task", { id }); } catch { /* already finished */ } }
  closeDialog($("#dlg-add"));
  toast(later ? t("added_later") : t("added"));
}

/* The folder a download would go to by default: its category folder, else the general one. */
function defaultDirFor(name) {
  const cat = fileCategory(name);
  const dirs = (state.settings && state.settings.category_dirs) || {};
  return dirs[cat] || state.settings.effective_download_dir;
}
function fileCategory(name) {
  const ext = (name.includes(".") ? name.split(".").pop() : "").toLowerCase();
  const sets = {
    video: "mp4 mkv avi mov webm flv wmv m4v ts 3gp mpg mpeg ogv", music: "mp3 m4a aac flac wav ogg opus wma aiff mka",
    compressed: "zip rar 7z tar gz bz2 xz iso cab tgz zst", documents: "pdf doc docx xls xlsx ppt pptx txt epub csv rtf odt mobi",
    programs: "exe msi apk dmg deb rpm appimage bat msix pkg jar",
  };
  for (const [k, v] of Object.entries(sets)) if (v.split(" ").includes(ext)) return k;
  return "other";
}
/** "Save to" row for one download: the default folder, recent folders, or any folder chosen right now. */
function saveToRow(name) {
  const recent = uiPref("recentDirs") || [];
  const def = defaultDirFor(name);
  return `<dt>${esc(t("save_to"))}</dt><dd class="saveto"><select id="fi-dir" dir="ltr">
      <option value="">${esc(t("dir_default"))} — ${esc(def)}</option>
      ${recent.filter((d) => d !== def).map((d) => `<option value="${esc(d)}">${esc(d)}</option>`).join("")}
    </select><button class="ghost" type="button" id="fi-browse">${esc(t("choose"))}</button></dd>`;
}
function wireSaveTo() {
  $("#fi-browse").onclick = async () => {
    const cur = $("#fi-dir").value || undefined;
    const dir = await tauri.dialog.open({ directory: true, multiple: false, defaultPath: cur });
    if (!dir) return;
    const sel = $("#fi-dir");
    if (![...sel.options].some((o) => o.value === dir)) sel.insertAdjacentHTML("beforeend", `<option value="${esc(dir)}">${esc(dir)}</option>`);
    sel.value = dir;
  };
}
async function rememberDir(dir) {
  if (!dir) return;
  const list = [dir, ...(uiPref("recentDirs") || []).filter((d) => d !== dir)].slice(0, 6);
  await setUiPref("recentDirs", list);
}

function renderAnalysis(url, result, seen = new Set()) {
  const body = $("#add-body");
  if (result.kind === "torrent") {
    body.innerHTML = `<h2 class="dlg-title"><span class="ico" style="--fc:${kindColor("torrent")};inline-size:34px;block-size:34px">${icon("net")}</span>${esc(t("tor_info"))}</h2>
      <dl class="kv"><dt>${esc(t("col_name"))}</dt><dd>${esc(result.name)}</dd>
      <dt>${esc(t("col_size"))}</dt><dd>${result.size ? esc(fmtBytes(result.size)) : esc(t("tor_size_later"))}</dd>
      ${result.files ? `<dt>${esc(t("tor_files"))}</dt><dd>${esc(num(result.files, 0))}</dd>` : ""}
      <dt>${esc(t("tor_hash"))}</dt><dd class="ltr" style="word-break:break-all">${esc(result.info_hash)}</dd>
      <dt>${esc(t("save_to"))}</dt><dd class="ltr">${esc(state.settings.effective_download_dir)}</dd></dl>
      <p class="note">${esc(t("tor_hint"))}</p>
      ${dlgBtns(btn("btn-close-add", "ghost", t("cancel")), btn("btn-start", "primary", t("tor_start"), "download"))}`;
    $("#btn-start").onclick = async () => {
      $("#btn-start").disabled = true;
      try { const id = await invoke("add_torrent", { source: result.source }); await finishAdd(id, false); }
      catch (e) { toast(errText(e), true); $("#btn-start").disabled = false; }
    };
    $("#btn-close-add").onclick = () => closeDialog($("#dlg-add"));
    return;
  }
  if (result.kind === "file") {
    const k = taskKind({ title: result.name, dest: result.name });
    body.innerHTML = `<h2 class="dlg-title"><span class="ico" style="--fc:${kindColor(k)};inline-size:34px;block-size:34px">${icon(KIND_ICON[k])}</span>${esc(t("file_info"))}</h2>
      <input id="fi-name" type="text" dir="ltr" value="${esc(result.name)}" spellcheck="false">
      <dl class="kv"><dt>${esc(t("col_size"))}</dt><dd>${result.size ? esc(fmtBytes(result.size)) : esc(t("unknown"))}</dd>
      <dt>${esc(t("resume_cap"))}</dt><dd>${esc(result.resumable ? t("yes") : t("no"))}</dd>
      ${saveToRow(result.name)}
      <dt>${esc(t("address"))}</dt><dd class="ltr">${esc(result.url)}</dd></dl>
      <div id="fi-ai"></div>
      <p class="note">${esc(result.resumable ? t("file_resumable") : t("file_not_resumable"))}</p>
      ${dlgBtns(btn("btn-close-add", "ghost", t("cancel")), btn("btn-later", "ghost", t("dl_later"), "clock"), btn("btn-start", "primary", t("start"), "download"))}`;
    const add = (later) => async () => {
      const name = $("#fi-name").value.trim() || result.name;
      const dir = $("#fi-dir").value || null;
      if (!(await passDuplicates({ url: result.url, name, size: result.size || null, dir }, seen))) return closeDialog($("#dlg-add"));
      try { const id = await invoke("add_file", { url: result.url, name, dir }); await rememberDir(dir); await finishAdd(id, later); } catch (e) { toast(errText(e), true); }
    };
    wireSaveTo();
    aiLinkBlock(result);
    $("#btn-start").onclick = add(false); $("#btn-later").onclick = add(true);
    $("#btn-close-add").onclick = () => closeDialog($("#dlg-add"));
    return;
  }
  const info = result.info, multi = info.items.length > 1;
  let inner = `<h2 class="dlg-title">${icon("video")} ${esc(info.title)}</h2>
    <p class="dlg-sub">${info.uploader ? esc(info.uploader) + " — " : ""}<span dir="ltr">${esc(info.adapter_id)}</span>${multi ? " — " + esc(t("items_count", { n: num(info.items.length, 0) })) : ""}</p>`;
  if (!multi) {
    const opts = info.items[0].options;
    const video = opts.filter((o) => o.kind === "Video"), audio = opts.filter((o) => o.kind === "Audio"), images = opts.filter((o) => o.kind === "Image");
    const first = video[0] || audio[0] || images[0];
    inner += `<div class="opts">`;
    if (video.length) inner += `<div class="opt-group-title">${esc(t("quality"))}</div>` + video.map((o) => optionRow(o, "opt", o === first)).join("");
    if (audio.length) inner += `<div class="opt-group-title">${esc(t("audio_only"))}</div>` + audio.map((o) => optionRow(o, "opt", o === first)).join("");
    if (images.length) inner += `<div class="opt-group-title">${esc(t("images"))}</div>` + images.map((o) => optionRow(o, "opt", o === first)).join("");
    inner += `</div>`;
  } else {
    inner += `<div class="opt-group-title">${esc(t("pick_items"))}</div><div class="items">` +
      info.items.map((it, i) => `<label class="item"><input type="checkbox" data-i="${i}" checked><span>${esc(it.title)}</span></label>`).join("") + `</div>
      <div class="row-s"><span class="row-title">${esc(t("policy"))}</span>${selectHtml("policy", POLICIES(), "best")}</div>`;
  }
  inner += dlgBtns(btn("btn-close-add", "ghost", t("cancel")), btn("btn-later", "ghost", t("dl_later"), "clock"), btn("btn-start", "primary", t("queue_it"), "download"));
  body.innerHTML = inner;
  $("#btn-close-add").onclick = () => closeDialog($("#dlg-add"));
  const add = (later) => async () => {
    const chosen = [];
    if (!multi) {
      const id = ($('input[name="opt"]:checked', body) || {}).value;
      const o = info.items[0].options.find((x) => x.id === id);
      if (o) chosen.push({ item: info.items[0], option: o });
    } else {
      const policy = $("#policy").value;
      $$('input[type="checkbox"]:checked', body).forEach((c) => {
        const item = info.items[Number(c.dataset.i)], option = pickByPolicy(item.options, policy);
        if (option) chosen.push({ item, option });
      });
    }
    if (!chosen.length) return toast(t("nothing_selected"), true);
    try {
      const ids = await invoke("add_media", { items: chosen.map(({ item, option }) => ({ source_url: info.source_url, title: multi ? item.title : (info.items[0].title || info.title), plan: option.plan })) });
      await finishAdd(ids, later);
    } catch (e) { toast(errText(e), true); }
  };
  $("#btn-start").onclick = add(false); $("#btn-later").onclick = add(true);
}

const POLICIES = () => [["best", t("policy_best")], ["small", t("policy_small")], ["720", t("policy_720")], ["480", t("policy_480")], ["audio", t("policy_audio")]];
function selectHtml(id, options, value) {
  return `<select id="${id}">${options.map(([v, l]) => `<option value="${esc(v)}" ${String(v) === String(value) ? "selected" : ""}>${esc(l)}</option>`).join("")}</select>`;
}

/* ---------------- batch ---------------- */

function openBatch(prefill = "") {
  const body = $("#batch-body");
  body.innerHTML = `<h2 class="dlg-title">${icon("list")} ${esc(t("tb_batch"))}</h2>
    <p class="dlg-sub">${esc(t("batch_hint"))}</p>
    <textarea id="batch-text" dir="ltr" spellcheck="false" placeholder="https://…">${esc(prefill)}</textarea>
    <div class="row-s"><span class="row-title">${esc(t("policy"))}</span>${selectHtml("batch-policy", POLICIES(), "best")}</div>
    <div class="bar" id="batch-bar" hidden><i></i></div><p class="note" id="batch-note"></p>
    ${dlgBtns(btn("batch-cancel", "ghost", t("cancel")), btn("batch-go", "primary", t("start"), "download"))}`;
  openDialog($("#dlg-batch"));
  $("#batch-cancel").onclick = () => closeDialog($("#dlg-batch"));
  $("#batch-go").onclick = async () => {
    const urls = [...new Set($("#batch-text").value.split(/\s+/).map((x) => x.trim()).filter((x) => /^https?:\/\//i.test(x)))];
    if (!urls.length) return toast(t("err_empty_url"), true);
    $("#batch-go").disabled = true; $("#batch-bar").hidden = false;
    const policy = $("#batch-policy").value;
    let ok = 0, fail = 0, skipped = 0, dupAnswer = null;
    // One question for the whole list, at the first download the person already has.
    const wanted = async (query) => {
      const policy = uiPref("dup");
      if (policy === "rename") return true;
      const found = await findDuplicates(query);
      if (!found.length) return true;
      if (policy === "skip") return false;
      dupAnswer ??= (await askUser(t("dup_q_batch", { n: found[0].name }), [{ id: "skip", label: t("dup_skip_all") }, { id: "add", label: t("dup_add_all"), cls: "primary" }])) || "skip";
      return dupAnswer === "add";
    };
    for (const [i, url] of urls.entries()) {
      $("#batch-note").textContent = t("batch_progress", { i: num(i + 1, 0), n: num(urls.length, 0) });
      $("#batch-bar > i").style.setProperty("--p", `${Math.round((i / urls.length) * 100)}%`);
      try {
        const r = await invoke("analyze_link", { url });
        const query = r.kind === "file" ? { url: r.url, name: r.name, size: r.size || null } : { url: (r.info && r.info.source_url) || url };
        if (!(await wanted(query))) { skipped++; continue; }
        if (r.kind === "file") await invoke("add_file", { url: r.url, name: r.name });
        else {
          const items = r.info.items.map((it) => ({ it, o: pickByPolicy(it.options, policy) })).filter((x) => x.o);
          if (!items.length) throw new Error("no option");
          await invoke("add_media", { items: items.map(({ it, o }) => ({ source_url: r.info.source_url, title: r.info.items.length > 1 ? it.title : (it.title || r.info.title), plan: o.plan })) });
        }
        ok++;
      } catch { fail++; }
    }
    $("#batch-bar > i").style.setProperty("--p", "100%");
    closeDialog($("#dlg-batch"));
    toast(t("batch_done", { ok: num(ok, 0), fail: num(fail, 0) }) + (skipped ? ` ${t("dup_batch_skipped", { n: num(skipped, 0) })}` : ""), fail > 0 && ok === 0);
  };
  $("#batch-text").focus();
}

/* ---------------- download status (IDM progress window) ---------------- */

/* ---------------- properties ---------------- */

function openProps(task) {
  const kind = task.job.type === "media" ? t("kind_media") : task.job.type === "torrent" ? t("kind_torrent") : t("kind_file");
  $("#props-body").innerHTML = `<h2 class="dlg-title">${icon("info")} ${esc(t("a_props"))}</h2>
    <dl class="kv"><dt>${esc(t("col_name"))}</dt><dd>${esc(task.title)}</dd><dt>${esc(t("address"))}</dt><dd class="ltr">${esc(maskUrl(task.source_url))}</dd>
    <dt>${esc(t("save_to"))}</dt><dd class="ltr">${esc(task.dest)}</dd><dt>${esc(t("col_status"))}</dt><dd>${esc(t("s_" + task.status))}</dd>
    <dt>${esc(t("col_size"))}</dt><dd>${task.total ? esc(fmtBytes(task.total)) : esc(t("unknown"))}</dd><dt>${esc(t("col_date"))}</dt><dd>${esc(fmtDate(task.created_ms))}</dd>
    <dt>${esc(t("type"))}</dt><dd>${esc(kind)}</dd>${task.error ? `<dt>${esc(t("err_label"))}</dt><dd>${esc(errText(task.error))}</dd>` : ""}</dl>
    ${dlgBtns(btn("pp-close", "primary", t("close")))}`;
  openDialog($("#dlg-props"));
  $("#pp-close").onclick = () => closeDialog($("#dlg-props"));
}

/* ---------------- scheduler ---------------- */

const schedDayNames = () => (state.lang === "fa" ? ["ش", "ی", "د", "س", "چ", "پ", "ج"] : ["Sat", "Sun", "Mon", "Tue", "Wed", "Thu", "Fri"]);
const SCHED_ORDER = [6, 0, 1, 2, 3, 4, 5]; // Saturday first, as in Iran

function schedSummary(sc) {
  const names = schedDayNames();
  const days = (sc.days || ALL_DAYS).length === 7 ? t("sched_every_day") : SCHED_ORDER.filter((d) => (sc.days || []).includes(d)).map((d) => names[SCHED_ORDER.indexOf(d)]).join(" ");
  const q = sc.queue && sc.queue !== "all" ? (userQueues().find((x) => x.id === sc.queue) || {}).name : "";
  return [sc.on ? `${t("sched_start")} ${sc.start}` : "", sc.stopOn ? `${t("sched_stop")} ${sc.stop}` : "", days, q, sc.limit ? `${fmtBytes(sc.limit * 1024)}/s` : ""].filter(Boolean).join(" · ");
}

/** IDM's scheduler: a list of schedules; each has its own times, days, queue, speed limit and what happens when it ends. */
function openScheduler() {
  const body = $("#sched-body");
  const save = (list) => setUiPref("schedules", list);
  const show = () => {
    const list = getSchedules();
    body.innerHTML = `<h2 class="dlg-title">${icon("clock")} ${esc(t("tb_sched"))}</h2><p class="dlg-sub">${esc(t("sched_hint"))}</p>
      <div class="sched-list">${list.length ? list.map((sc) => `<div class="sched-row" data-id="${esc(sc.id)}"><div class="sr-main"><b>${esc(sc.name || t("sched_default_name"))}</b><span>${esc(schedSummary(sc))}</span></div><button class="ghost" type="button" data-edit="${esc(sc.id)}">${esc(t("sched_edit"))}</button></div>`).join("") : `<p class="note">${esc(t("sched_none"))}</p>`}</div>
      <p class="note">${esc(t("sched_note"))}</p>
      ${dlgBtns(btn("sc-close", "ghost", t("close")), btn("sc-add", "primary", t("sched_new"), "plus"))}`;
    $("#sc-close").onclick = () => closeDialog($("#dlg-sched"));
    $("#sc-add").onclick = () => edit(null);
    $$("[data-edit]", body).forEach((b) => (b.onclick = () => edit(b.dataset.edit)));
  };
  const edit = (id) => {
    const list = getSchedules();
    const sc = list.find((x) => x.id === id) || { id: Date.now().toString(36), name: "", on: true, start: "23:00", stopOn: false, stop: "07:00", days: ALL_DAYS, queue: "all", limit: 0, after: "none" };
    const names = schedDayNames();
    const limits = [[0, t("sched_limit_keep")], [128, "128 KB/s"], [256, "256 KB/s"], [512, "512 KB/s"], [1024, "1 MB/s"], [2048, "2 MB/s"], [5120, "5 MB/s"]];
    body.innerHTML = `<h2 class="dlg-title">${icon("clock")} ${esc(t(id ? "sched_edit" : "sched_new"))}</h2>
      <div class="row-s"><div class="row-title">${esc(t("sched_name"))}</div><input id="sc-name" type="text" value="${esc(sc.name)}" maxlength="40" placeholder="${esc(t("sched_default_name"))}"></div>
      <div class="row-s"><div class="row-title">${esc(t("sched_start"))}</div><div style="display:flex;gap:10px;align-items:center"><input type="time" id="sc-start" value="${esc(sc.start)}" style="inline-size:120px" dir="ltr"><input class="toggle" type="checkbox" id="sc-on" ${sc.on ? "checked" : ""}></div></div>
      <div class="row-s"><div class="row-title">${esc(t("sched_stop"))}</div><div style="display:flex;gap:10px;align-items:center"><input type="time" id="sc-stop" value="${esc(sc.stop)}" style="inline-size:120px" dir="ltr"><input class="toggle" type="checkbox" id="sc-stopon" ${sc.stopOn ? "checked" : ""}></div></div>
      <div class="row-s"><div class="row-title">${esc(t("sc_queue"))}</div>${selectHtml("sc-queue", [["all", t("sc_queue_all")], ...userQueues().map((q) => [q.id, q.name])], sc.queue || "all")}</div>
      <div class="row-s"><div class="row-title">${esc(t("sched_limit"))}</div>${selectHtml("sc-limit", limits, sc.limit || 0)}</div>
      <div class="row-s"><div class="row-title">${esc(t("sched_after"))}</div>${selectHtml("sc-after", [["none", t("after_none")], ["exit", t("after_exit")], ["shutdown", t("after_shutdown")], ["hibernate", t("after_hibernate")]], sc.after || "none")}</div>
      <div class="opt-group-title">${esc(t("sched_days"))}</div>
      <div class="days">${SCHED_ORDER.map((d, i) => `<label><input type="checkbox" data-d="${d}" ${(sc.days || ALL_DAYS).includes(d) ? "checked" : ""}>${esc(names[i])}</label>`).join("")}</div>
      ${dlgBtns(id ? btn("sc-del", "ghost", t("sched_delete"), "trash") : "", btn("sc-cancel", "ghost", t("cancel")), btn("sc-save", "primary", t("save"), "check"))}`;
    $("#sc-cancel").onclick = show;
    const del = $("#sc-del");
    if (del) del.onclick = async () => { await save(list.filter((x) => x.id !== sc.id)); show(); };
    $("#sc-save").onclick = async () => {
      const next = {
        id: sc.id, name: $("#sc-name").value.trim(), on: $("#sc-on").checked, start: $("#sc-start").value || "23:00", stopOn: $("#sc-stopon").checked, stop: $("#sc-stop").value || "07:00",
        queue: $("#sc-queue").value || "all", limit: Number($("#sc-limit").value) || 0, after: $("#sc-after").value || "none", days: $$(".days input:checked").map((x) => Number(x.dataset.d)),
      };
      await save(list.some((x) => x.id === sc.id) ? list.map((x) => (x.id === sc.id ? next : x)) : [...list, next]);
      toast(t("saved")); show();
    };
  };
  show();
  openDialog($("#dlg-sched"));
}

/* ---------------- speed limiter popover ---------------- */

function openSpeedPopover(e) {
  const pop = $("#pop");
  if (!pop.hidden) { pop.hidden = true; return; }
  const cur = state.settings.speed_limit_kbps || 0;
  const presets = [[0, t("unlimited")], [128, "128 KB/s"], [256, "256 KB/s"], [512, "512 KB/s"], [1024, "1 MB/s"], [2048, "2 MB/s"], [5120, "5 MB/s"]];
  pop.innerHTML = `<div class="hd">${esc(t("tb_speed"))}</div>` +
    presets.map(([v, l]) => `<button class="mi" type="button" data-v="${v}">${cur === v ? icon("check", "sm") : `<span style="inline-size:14px"></span>`}<span>${esc(l)}</span></button>`).join("") +
    `<div style="display:flex;gap:6px"><input type="number" id="sp-custom" min="0" step="64" placeholder="KB/s" dir="ltr" style="min-inline-size:0"><button class="ghost" type="button" id="sp-set" style="padding:4px 12px">${esc(t("ok"))}</button></div>`;
  pop.hidden = false;
  const anchor = $("#btn-speed-quick");
  const r = anchor.getBoundingClientRect(), w = pop.offsetWidth;
  pop.style.top = `${r.bottom + 6}px`;
  pop.style.left = `${Math.max(8, Math.min(r.left + r.width / 2 - w / 2, innerWidth - w - 8))}px`;
  const apply = async (v) => { if (await saveSettings({ speed_limit_kbps: v })) { pop.hidden = true; updateStatusBar(); toast(v ? t("limit_set", { v: fmtBytes(v * 1024) + (state.lang === "fa" ? "/ث" : "/s") }) : t("limit_off")); } };
  pop.onclick = (ev) => { const b = ev.target.closest("[data-v]"); if (b) apply(Number(b.dataset.v)); };
  $("#sp-set").onclick = () => apply(Math.max(0, Math.round(Number($("#sp-custom").value) || 0)));
}

/* ---------------- options / settings ---------------- */

/** The settings pages; "Global hotkeys" only exists where the shell can register them. */
const optTabs = () => (state.features.global_hotkeys ? [...OPT_TABS, ["ghk", "keyboard", "opt_ghk"]] : OPT_TABS);
const OPT_TABS = [
  ["general", "gear", "opt_general"], ["anim", "sparkle", "opt_anim"], ["saveto", "folder", "opt_saveto"], ["conn", "bolt", "opt_conn"],
  ["net", "net", "opt_net"], ["dl", "download", "opt_dl"], ["sites", "globe", "opt_sites"], ["browser", "link", "opt_browser"], ["keys", "keyboard", "sc_title"],
  ["ai", "sparkle", "opt_ai"], ["security", "shield", "opt_security"], ["tools", "wrench", "tools"], ["about", "info", "m_about"],
];
const seg = (id, opts, cur) => `<div class="seg" data-seg="${id}">${opts.map(([v, l]) => `<button type="button" data-v="${esc(v)}" aria-pressed="${String(v) === String(cur)}">${esc(l)}</button>`).join("")}</div>`;
const toggleRow = (id, title, desc, on) => `<div class="row-s"><div><div class="row-title">${esc(title)}</div>${desc ? `<p class="row-desc">${esc(desc)}</p>` : ""}</div><input class="toggle" type="checkbox" id="${id}" ${on ? "checked" : ""}></div>`;
const UA_PRESETS = [
  ["", "preset_ua_default"],
  ["Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Safari/537.36", "Chrome"],
  ["Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0", "Firefox"],
];

function openOptions(tab = "general") {
  $("#opts-body").innerHTML = `<div class="opts-shell"><nav class="opts-nav" role="tablist">${optTabs().map(([id, ic, l]) => `<button type="button" role="tab" data-tab="${id}" aria-selected="${id === tab}">${icon(ic, "sm")}<span>${esc(t(l))}</span></button>`).join("")}</nav><div class="opts-pane" id="opts-pane"></div></div>`;
  openDialog($("#dlg-opts"));
  $(".opts-nav").onclick = (e) => { const b = e.target.closest("button[data-tab]"); if (b) openOptions(b.dataset.tab); };
  renderOptPane(tab, $("#opts-pane"));
}

function fxPresetOf(f) {
  const same = (p) => Object.keys(p).every((k) => !!p[k] === !!f[k]);
  return same(FX_FULL) ? "full" : same(FX_REDUCED) ? "reduced" : same(FX_OFF) ? "off" : "custom";
}

function renderOptPane(tab, pane) {
  const s = state.settings, q = (sel) => $(sel, pane);
  const nums = (max) => Array.from({ length: max }, (_, i) => [i + 1, num(i + 1, 0)]);
  const close = btn("op-close", "primary", t("close"));
  const title = (l) => `<h3 class="dlg-title">${esc(t(l))}</h3>`;
  const bind = (id, fn, ev = "onchange") => { const el = q(id); if (el) el[ev] = fn; };

  if (tab === "general") {
    pane.innerHTML = `${title("opt_general")}
      <div class="row-s"><span class="row-title">${esc(t("set_language"))}</span>${seg("lang", [["fa", "فارسی"], ["en", "English"]], s.language)}</div>
      <div class="row-s"><span class="row-title">${esc(t("set_theme"))}</span>${seg("theme", [["system", t("theme_system")], ["light", t("theme_light")], ["dark", t("theme_dark")]], s.theme)}</div>
      <div class="row-s"><span class="row-title">${esc(t("set_density"))}</span>${seg("density", [["comfortable", t("density_comfortable")], ["compact", t("density_compact")]], uiPref("density"))}</div>
      <div class="row-s"><span class="row-title">${esc(t("set_zoom"))}</span>${selectHtml("o-zoom", [90, 100, 110, 125, 140].map((z) => [z, `${num(z, 0)}٪`.replace("٪", state.lang === "fa" ? "٪" : "%")]), uiPref("zoom"))}</div>
      ${toggleRow("o-sound", t("set_sound"), "", uiPref("sound"))}${toggleRow("o-clip", t("set_clip"), t("set_clip_d"), uiPref("clip"))}
      ${toggleRow("o-resume", t("set_resume"), t("set_resume_d"), uiPref("resume"))}${toggleRow("o-tray", t("set_tray"), t("set_tray_d"), s.close_to_tray)}${toggleRow("o-auto", t("set_autostart"), t("set_autostart_d"), false)}${close}`;
    invoke("get_autostart").then((on) => { const el = q("#o-auto"); if (el) el.checked = on; }).catch(() => {});
    bind("#o-auto", async (e) => { try { await invoke("set_autostart", { enabled: e.target.checked }); } catch (err) { e.target.checked = !e.target.checked; toast(errText(err), true); } });
    bind("#o-tray", (e) => saveSettings({ close_to_tray: e.target.checked }));
    bind("#o-sound", (e) => setUiPref("sound", e.target.checked));
    bind("#o-clip", (e) => setUiPref("clip", e.target.checked));
    bind("#o-resume", (e) => setUiPref("resume", e.target.checked));
    bind("#o-zoom", (e) => { setUiPref("zoom", Number(e.target.value)); applyZoom(); });
  } else if (tab === "anim") {
    const f = { ...FX_FULL, ...(uiPref("fxFlags") || {}) };
    const cur = uiPref("fxMode") === "auto" ? "auto" : fxPresetOf(f);
    pane.innerHTML = `${title("opt_anim")}<p class="row-desc" style="max-inline-size:none">${esc(t("set_fx_d"))}</p>
      <div class="row-s"><span class="row-title">${esc(t("fx_preset"))}</span>${seg("fxp", [["auto", t("fx_auto")], ["full", t("fx_full")], ["reduced", t("fx_reduced")], ["off", t("fx_off")]], cur)}</div>
      ${toggleRow("fx-ui", t("fx_ui"), t("fx_ui_d"), f.ui)}${toggleRow("fx-progress", t("fx_progress"), t("fx_progress_d"), f.progress)}${toggleRow("fx-bg", t("fx_bg"), t("fx_bg_d"), f.bg)}${toggleRow("fx-done", t("fx_done"), t("fx_done_d"), f.done)}${toggleRow("fx-theme", t("fx_theme"), t("fx_theme_d"), f.theme)}${close}`;
    ["ui", "progress", "bg", "done", "theme"].forEach((k) => bind(`#fx-${k}`, (e) => {
      const next = { ...FX_FULL, ...(uiPref("fxFlags") || {}), [k]: e.target.checked ? 1 : 0 };
      if (uiPref("fxMode") === "auto") { Object.assign(next, currentFxFlags()); next[k] = e.target.checked ? 1 : 0; }
      setUiPref("fxMode", "custom"); setUiPref("fxFlags", next); applyFx();
      $$("[data-seg=fxp] button", pane).forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.v === fxPresetOf(next))));
    }));
  } else if (tab === "ai") {
    renderAiPane(pane);
    return;   // it draws its own pane and has its own close button
  } else if (tab === "saveto") {
    const dirs = s.category_dirs || {};
    const cats = ["video", "music", "compressed", "documents", "programs", "other"];
    pane.innerHTML = `${title("opt_saveto")}<div class="row-s"><div><div class="row-title">${esc(t("set_folder"))}</div><p class="row-desc path" id="o-folder">${esc(s.effective_download_dir)}</p></div><button class="ghost" type="button" id="o-pick">${esc(t("choose"))}</button></div>
      <div class="opt-group-title">${esc(t("set_cat_dirs"))}</div><p class="row-desc" style="max-inline-size:none">${esc(t("set_cat_dirs_d"))}</p>
      ${cats.map((c) => `<div class="row-s"><div><div class="row-title">${esc(t("cat_" + c))}</div><p class="row-desc path">${esc(dirs[c] || t("same_as_default"))}</p></div><div style="display:flex;gap:6px"><button class="ghost" type="button" data-pick="${c}">${esc(t("choose"))}</button>${dirs[c] ? `<button class="ghost" type="button" data-clear="${c}">${esc(t("remove"))}</button>` : ""}</div></div>`).join("")}${close}`;
    bind("#o-pick", async () => { const dir = await tauri.dialog.open({ directory: true, multiple: false }); if (dir && (await saveSettings({ download_dir: dir }))) renderOptPane(tab, pane); }, "onclick");
    pane.onclick = async (e) => {
      const p = e.target.closest("[data-pick]"), c = e.target.closest("[data-clear]");
      if (p) { const dir = await tauri.dialog.open({ directory: true, multiple: false }); if (dir && (await saveSettings({ category_dirs: { ...dirs, [p.dataset.pick]: dir } }))) renderOptPane(tab, pane); }
      if (c) { const next = { ...dirs }; delete next[c.dataset.clear]; if (await saveSettings({ category_dirs: next })) renderOptPane(tab, pane); }
    };
  } else if (tab === "conn") {
    pane.innerHTML = `${title("opt_conn")}
      <div class="row-s"><div><div class="row-title">${esc(t("set_connections"))}</div><p class="row-desc">${esc(t("set_connections_d"))}</p></div>${selectHtml("o-conn", nums(32), s.connections)}</div>
      <div class="row-s"><span class="row-title">${esc(t("set_concurrent"))}</span>${selectHtml("o-conc", nums(16), s.max_concurrent)}</div>
      <div class="row-s"><div><div class="row-title">${esc(t("set_retries"))}</div><p class="row-desc">${esc(t("set_retries_d"))}</p></div>${selectHtml("o-retry", Array.from({ length: 31 }, (_, i) => [i, num(i, 0)]), s.max_retries)}</div>
      <div class="row-s"><div><div class="row-title">${esc(t("set_limit"))}</div><p class="row-desc">${esc(t("set_limit_d"))}</p></div><input type="number" id="o-limit" min="0" step="64" dir="ltr" value="${s.speed_limit_kbps || 0}" style="inline-size:120px"></div>
      <div class="row-s"><div><div class="row-title">${esc(t("set_ctimeout"))}</div><p class="row-desc">${esc(t("set_ctimeout_d"))}</p></div><input type="number" id="o-ctimeout" min="5" max="120" step="5" dir="ltr" value="${s.connect_timeout_secs}" style="inline-size:90px"></div>
      <div class="row-s"><div><div class="row-title">${esc(t("set_rtimeout"))}</div><p class="row-desc">${esc(t("set_rtimeout_d"))}</p></div><input type="number" id="o-rtimeout" min="5" max="300" step="5" dir="ltr" value="${s.read_timeout_secs}" style="inline-size:90px"></div>
      <div class="row-s"><div><div class="row-title">${esc(t("set_chunk"))}</div><p class="row-desc">${esc(t("set_chunk_d"))}</p></div>${selectHtml("o-chunk", [[0, t("chunk_auto")], [256, "256"], [512, "512"], [1024, "1024"], [4096, "4096"], [16384, "16384"]], s.chunk_kb)}</div>
      ${toggleRow("o-split", t("set_split"), t("set_split_d"), s.dynamic_split)}${close}`;
    bind("#o-ctimeout", async (e) => { await saveSettings({ connect_timeout_secs: Number(e.target.value) || 15 }); e.target.value = state.settings.connect_timeout_secs; });
    bind("#o-rtimeout", async (e) => { await saveSettings({ read_timeout_secs: Number(e.target.value) || 30 }); e.target.value = state.settings.read_timeout_secs; });
    bind("#o-chunk", (e) => saveSettings({ chunk_kb: Number(e.target.value) }));
    bind("#o-split", (e) => saveSettings({ dynamic_split: e.target.checked }));
    bind("#o-conn", (e) => saveSettings({ connections: Number(e.target.value) }));
    bind("#o-conc", (e) => saveSettings({ max_concurrent: Number(e.target.value) }));
    bind("#o-retry", (e) => saveSettings({ max_retries: Number(e.target.value) }));
    bind("#o-limit", async (e) => { if (await saveSettings({ speed_limit_kbps: Math.max(0, Math.round(Number(e.target.value) || 0)) })) updateStatusBar(); });
  } else if (tab === "net") {
    const preset = UA_PRESETS.some(([v]) => v === s.user_agent) ? s.user_agent : "__custom";
    pane.innerHTML = `${title("opt_net")}
      <div class="row-s" style="align-items:flex-start"><div style="flex:1"><div class="row-title">${esc(t("set_proxy"))}</div><p class="row-desc">${esc(t("set_proxy_d"))}</p><input type="text" id="o-proxy" dir="ltr" spellcheck="false" placeholder="socks5://127.0.0.1:1080" value="${esc(s.proxy)}" style="margin-top:6px">${proxyCredHtml()}</div></div>
      <div class="row-s" style="align-items:flex-start"><div style="flex:1"><div class="row-title">${esc(t("set_ua"))}</div><p class="row-desc">${esc(t("set_ua_d"))}</p>
        <select id="o-ua-preset" style="margin:6px 0">${UA_PRESETS.map(([v, l]) => `<option value="${esc(v)}" ${preset === v ? "selected" : ""}>${esc(l.startsWith("preset_") ? t(l) : l)}</option>`).join("")}<option value="__custom" ${preset === "__custom" ? "selected" : ""}>${esc(t("preset_ua_custom"))}</option></select>
        <input type="text" id="o-ua" dir="ltr" spellcheck="false" value="${esc(s.user_agent)}" placeholder="Nova"></div></div>${close}`;
    $("#o-proxy-cred-clear")?.addEventListener("click", async () => {
      try { state.settings = await invoke("clear_proxy_credentials"); $("#o-proxy-cred")?.remove(); toast(t("proxy_cred_remove")); } catch (e) { toast(errText(e), true); }
    });
    bind("#o-proxy", async (e) => { if (!(await saveSettings({ proxy: e.target.value.trim() }))) e.target.value = state.settings.proxy; else { e.target.value = state.settings.proxy; toast(state.settings.proxy ? t("proxy_set") : t("proxy_off")); } });
    bind("#o-ua-preset", (e) => { if (e.target.value !== "__custom") { q("#o-ua").value = e.target.value; saveSettings({ user_agent: e.target.value }); } else q("#o-ua").focus(); });
    bind("#o-ua", async (e) => { await saveSettings({ user_agent: e.target.value.trim() }); e.target.value = state.settings.user_agent; });
  } else if (tab === "dl") {
    pane.innerHTML = `${title("opt_dl")}
      <div class="row-s"><div><div class="row-title">${esc(t("set_after_done"))}</div><p class="row-desc">${esc(t("set_after_done_d"))}</p></div>${selectHtml("o-after", [["none", t("after_none")], ["exit", t("after_exit")], ["shutdown", t("after_shutdown")], ["hibernate", t("after_hibernate")]], uiPref("afterDone"))}</div>
      <div class="row-s"><div><div class="row-title">${esc(t("set_dup"))}</div><p class="row-desc">${esc(t("set_dup_d"))}</p></div>${selectHtml("o-dup", [["ask", t("dup_ask")], ["rename", t("dup_rename")], ["skip", t("dup_skip")]], uiPref("dup"))}</div>
      <div class="row-s desktop-only" style="align-items:flex-start"><div style="flex:1"><div class="row-title">${esc(t("set_scan"))}</div><p class="row-desc">${esc(t("set_scan_d"))}</p><input type="text" id="o-scan" dir="ltr" spellcheck="false" placeholder="&quot;C:\\Program Files\\Windows Defender\\MpCmdRun.exe&quot; -Scan -ScanType 3 -File &quot;%FILE%&quot;" value="${esc(s.after_download_command || "")}" style="margin-top:6px"></div></div>
      ${toggleRow("o-deep", t("set_deep"), t("set_deep_d"), s.deep_check)}${toggleRow("o-reenc", t("set_reencode"), t("set_reencode_d"), s.allow_reencode)}${close}`;
    bind("#o-after", (e) => setUiPref("afterDone", e.target.value));
    bind("#o-dup", (e) => setUiPref("dup", e.target.value));
    bind("#o-scan", async (e) => { await saveSettings({ after_download_command: e.target.value.trim() }); e.target.value = state.settings.after_download_command || ""; });
    bind("#o-deep", (e) => saveSettings({ deep_check: e.target.checked }));
    bind("#o-reenc", (e) => saveSettings({ allow_reencode: e.target.checked }));
  } else if (tab === "sites") {
    pane.innerHTML = `${title("opt_sites")}<div class="row-s"><div><div class="row-title">${esc(t("set_cookies"))}</div><p class="row-desc">${esc(t("set_cookies_d"))}</p>
      <p class="row-desc path" id="s-cookie-path">${esc(s.cookies_file || t("cookies_none"))}</p>
      <label class="row-desc" style="display:flex;gap:8px;align-items:flex-start;margin-top:6px"><input type="checkbox" id="s-cookie-ok" ${s.cookies_file ? "checked" : ""}><span>${esc(t("set_cookies_consent"))}</span></label></div>
      <div style="display:grid;gap:6px"><button class="ghost" type="button" id="s-cookie-pick">${esc(t("choose"))}</button><button class="ghost" type="button" id="s-cookie-clear">${esc(t("remove"))}</button></div></div>${close}`;
    bind("#s-cookie-pick", async () => {
      if (!q("#s-cookie-ok").checked) return toast(t("set_cookies_consent"), true);
      const f = await tauri.dialog.open({ multiple: false, filters: [{ name: "cookies", extensions: ["txt"] }] });
      if (f && (await saveSettings({ cookies_file: f }))) q("#s-cookie-path").textContent = f;
    }, "onclick");
    bind("#s-cookie-clear", async () => { if (await saveSettings({ cookies_file: null })) { q("#s-cookie-path").textContent = t("cookies_none"); q("#s-cookie-ok").checked = false; } }, "onclick");
  } else if (tab === "browser") {
    const b = s.browser || {};
    const saveBrowser = (patch) => saveSettings({ browser: { ...state.settings.browser, ...patch } });
    pane.innerHTML = `${title("opt_browser")}<p class="row-desc" style="max-inline-size:none">${esc(t("br_intro"))}</p>
      ${toggleRow("o-br-cap", t("br_capture"), t("br_capture_d"), b.capture)}${toggleRow("o-br-ask", t("br_ask"), t("br_ask_d"), b.ask_before_start)}${toggleRow("o-br-media", t("br_media"), t("br_media_d"), b.detect_media)}
      <div class="row-s"><div><div class="row-title">${esc(t("br_min"))}</div><p class="row-desc">${esc(t("br_min_d"))}</p></div><input type="number" id="o-br-min" min="0" step="64" dir="ltr" value="${b.min_size_kb || 0}" style="inline-size:110px"></div>
      <div class="row-s" style="align-items:flex-start"><div style="flex:1"><div class="row-title">${esc(t("br_ext"))}</div><p class="row-desc">${esc(t("br_ext_d"))}</p><textarea id="o-br-ext" rows="3" dir="ltr" spellcheck="false" style="margin-top:6px;inline-size:100%">${esc((b.extensions || []).join(" "))}</textarea><button class="ghost" type="button" id="o-br-ext-reset" style="margin-top:6px">${esc(t("br_ext_reset"))}</button></div></div>
      <div class="row-s" style="align-items:flex-start"><div style="flex:1"><div class="row-title">${esc(t("br_excl"))}</div><p class="row-desc">${esc(t("br_excl_d"))}</p><textarea id="o-br-excl" rows="3" dir="ltr" spellcheck="false" placeholder="bank.example" style="margin-top:6px;inline-size:100%">${esc((b.excluded_hosts || []).join("\n"))}</textarea></div></div>
      <div class="opt-group-title">${esc(t("br_status"))}</div><div id="br-status"><span class="spinner"></span></div>
      <div class="opt-group-title">${esc(t("br_install"))}</div><p class="row-desc" style="max-inline-size:none">${esc(t("br_install_d"))}</p>
      <div style="display:flex;gap:8px;flex-wrap:wrap"><button class="ghost" type="button" id="o-br-chrome">${esc(t("br_open_chrome"))}</button><button class="ghost" type="button" id="o-br-firefox">${esc(t("br_open_firefox"))}</button></div>${close}`;
    const words = (v) => v.split(/[\s,;]+/).filter(Boolean);
    bind("#o-br-cap", (e) => saveBrowser({ capture: e.target.checked }));
    bind("#o-br-ask", (e) => saveBrowser({ ask_before_start: e.target.checked }));
    bind("#o-br-media", (e) => saveBrowser({ detect_media: e.target.checked }));
    bind("#o-br-min", async (e) => { await saveBrowser({ min_size_kb: Math.max(0, Math.round(Number(e.target.value) || 0)) }); e.target.value = state.settings.browser.min_size_kb; });
    bind("#o-br-ext", async (e) => { await saveBrowser({ extensions: words(e.target.value) }); e.target.value = state.settings.browser.extensions.join(" "); });
    bind("#o-br-excl", async (e) => { await saveBrowser({ excluded_hosts: words(e.target.value) }); e.target.value = state.settings.browser.excluded_hosts.join("\n"); });
    bind("#o-br-ext-reset", async () => { const def = await invoke("browser_defaults"); if (await saveBrowser({ extensions: def.extensions })) renderOptPane(tab, pane); }, "onclick");
    const showStatus = (st) => {
      const box = q("#br-status");
      if (!box) return;
      const row = (name, on) => `<div class="tool-line"><span>${icon(on ? "check" : "x", "sm")} ${esc(name)}</span><span class="row-desc">${esc(on ? t("br_ok") : t("br_no"))}</span></div>`;
      box.innerHTML = (st.supported ? row("Chrome", st.chrome) + row("Edge", st.edge) + row("Brave", st.brave) + row("Firefox", st.firefox) : `<p class="row-desc">${esc(t("br_unsupported"))}</p>`)
        + (st.host_exe ? "" : `<p class="row-desc">${esc(t("br_no_host"))}</p>`)
        + `<button class="ghost" type="button" id="o-br-repair" style="margin-top:8px">${esc(t("br_repair"))}</button>`;
      q("#o-br-repair").onclick = async () => { try { showStatus(await invoke("browser_register")); toast(t("br_repaired")); } catch (err) { toast(errText(err), true); } };
    };
    invoke("browser_status").then(showStatus).catch(() => {});
    const exportExt = (which) => async () => { try { await invoke("browser_export_extension", { browser: which }); toast(t("br_opened")); } catch (err) { toast(errText(err), true); } };
    bind("#o-br-chrome", exportExt("chrome"), "onclick");
    bind("#o-br-firefox", exportExt("firefox"), "onclick");
  } else if (tab === "ghk") {
    renderHotkeysPane(pane, title);
  } else if (tab === "keys") {
    pane.innerHTML = `${title("sc_title")}<p class="row-desc" style="max-inline-size:none">${esc(t("sc_hint"))}</p><div id="keys-pane"></div>${close}`;
    renderKeysInto(q("#keys-pane"));
  } else if (tab === "security") {
    pane.innerHTML = `${title("opt_security")}<p class="row-desc" style="max-inline-size:none">${esc(t("sec_intro"))}</p>
      ${["sec_1", "sec_2", "sec_3", "sec_4", "sec_5"].map((k) => `<div class="tool-line"><span>${icon("shield", "sm")} ${esc(t(k))}</span></div>`).join("")}
      ${toggleRow("o-motw", t("set_motw"), t("set_motw_d"), s.mark_of_web)}${close}`;
    bind("#o-motw", (e) => saveSettings({ mark_of_web: e.target.checked }));
  } else if (tab === "tools") {
    pane.innerHTML = `${title("tools")}<div id="tools-box"><span class="spinner"></span></div>${toggleRow("o-autot", t("set_auto_tools"), t("set_auto_tools_d"), s.auto_install_tools)}${close}`;
    bind("#o-autot", (e) => saveSettings({ auto_install_tools: e.target.checked }));
    loadTools();
  } else {
    pane.innerHTML = `${title("m_about")}<p class="note" style="font-size:13px">${esc(t("about"))}</p>${close}`;
  }
  const c = q("#op-close");
  if (c) c.onclick = () => closeDialog($("#dlg-opts"));
  $$("[data-seg]", pane).forEach((box) => box.addEventListener("click", async (e) => {
    const b = e.target.closest("button[data-v]");
    if (!b) return;
    const v = b.dataset.v, id = box.dataset.seg;
    $$("button", box).forEach((x) => x.setAttribute("aria-pressed", String(x === b)));
    if (id === "lang") await applyLanguage(v, true);
    else if (id === "theme") switchTheme(v, e);
    else if (id === "density") { setUiPref("density", v); applyDensity(); }
    else if (id === "fxp") {
      if (v === "auto") setUiPref("fxMode", "auto");
      else { setUiPref("fxMode", "custom"); setUiPref("fxFlags", { full: FX_FULL, reduced: FX_REDUCED, off: FX_OFF }[v]); }
      applyFx();
      if (tab === "anim") renderOptPane("anim", pane);
    }
  }));
}

async function loadTools() {
  const box = $("#tools-box");
  if (!box) return;
  try {
    const st = await invoke("tools_status");
    state.tools = st; updateStatusBar();
    const line = (name, ok, val) => `<div class="tool-line"><span>${esc(name)}</span><span class="${ok ? "ok" : "no"}" dir="ltr">${esc(ok ? val : t("missing"))}</span></div>`;
    const missing = !st.ffmpeg_found || !st.ytdlp_found || (!st.deno_found && st.can_install_ffmpeg);
    box.innerHTML = line(t("tool_ffmpeg"), !!st.ffmpeg, (st.ffmpeg || "").replace(/^ffmpeg version\s*/i, "").split(" ")[0]) +
      line(t("tool_ytdlp"), !!st.ytdlp, st.ytdlp || "") + line(t("tool_deno"), st.deno_found, "OK") +
      `<div class="tool-line"><span>${esc(t("adapters"))}</span><span dir="ltr">${esc(st.adapters.map((a) => `${a.id} ${a.status}`).join(", "))}</span></div>
       ${st.ffmpeg_error ? `<p class="note" dir="ltr">${esc(st.ffmpeg_error)}</p>` : ""}
       <div style="margin-top:8px;display:flex;gap:8px;flex-wrap:wrap">${missing ? btn("btn-inst", "primary", t("install_tools"), "download") : ""}${btn("btn-upd", "ghost", t("update_ytdlp"), "retry")}</div>`;
    $("#btn-inst") && ($("#btn-inst").onclick = () => installTools());
    $("#btn-upd").onclick = async (e) => {
      const b = e.currentTarget; b.disabled = true; b.querySelector("span").textContent = t("updating");
      try { await invoke("update_ytdlp"); toast(t("updated")); await loadTools(); } catch (err) { toast(errText(err), true); b.disabled = false; b.querySelector("span").textContent = t("update_ytdlp"); }
    };
  } catch (e) { box.textContent = errText(e); }
}

/* ---------------- download requests from the browser extension ---------------- */

const handoffQueue = [];
let handoffOpen = null;

function showNextHandoff() {
  if (handoffOpen || !handoffQueue.length) return;
  const p = (handoffOpen = handoffQueue.shift());
  const finish = () => { handoffOpen = null; setTimeout(showNextHandoff, 250); };
  const dups = p.duplicates || [];
  const policy = uiPref("dup");
  if (dups.length && policy === "skip") {
    invoke("handoff_dismiss", { token: p.token }).catch(() => {});
    toast(t("dup_skipped"));
    return finish();
  }
  // "Keep both", and the person does not want to be asked about captures either: nothing to show.
  if (dups.length && policy === "rename" && p.auto) {
    invoke("handoff_accept", { token: p.token, name: null }).then(() => toast(t("hf_added", { name: p.name })), (e) => toast(errText(e), true));
    return finish();
  }
  const old = unfinishedOf(dups);
  const warning = !dups.length || policy === "rename" ? "" :
    `<div class="err-box dup-note"><p class="ask-text" dir="auto">${esc(`${t("dup_q_" + dups[0].reason, { n: dups[0].name, p: dups[0].path })}\n${t("dup_keeps")}`)}</p>${old ? btn("hf-resume", "ghost", t("dup_resume"), "play") : ""}</div>`;
  const size = p.size ? fmtBytes(p.size) : t("hf_unknown");
  const note = p.resumable == null ? "" : `<p class="row-desc">${esc(t(p.resumable ? "hf_resumable" : "hf_not_resumable"))}</p>`;
  $("#handoff-body").innerHTML = `<h3 class="dlg-title">${esc(t("hf_title"))}</h3>
    <div class="row-s"><div style="flex:1"><div class="row-title">${esc(t("hf_name"))}</div><input type="text" id="hf-name" dir="ltr" spellcheck="false" value="${esc(p.name)}" style="inline-size:100%;margin-top:6px"></div></div>
    <dl class="kv"><dt>${esc(t("hf_size"))}</dt><dd>${esc(size)}</dd><dt>${esc(t("hf_from"))}</dt><dd class="ltr">${esc(p.host)}</dd><dt>${esc(t("hf_save"))}</dt><dd class="ltr">${esc(p.dir)}</dd></dl>${note}${warning}
    ${dlgBtns(btn("hf-cancel", "ghost", t("cancel")), btn("hf-start", "primary", t("hf_start"), "download"))}`;
  const dlgEl = $("#dlg-handoff");
  let answered = false;
  if ($("#hf-resume")) $("#hf-resume").onclick = async () => {
    try { await invoke("resume_task", { id: old.task_id }); } catch (e) { toast(errText(e), true); }
    closeDialog(dlgEl);   // closing dismisses the captured request
  };
  $("#hf-start").onclick = async () => {
    answered = true;
    try { await invoke("handoff_accept", { token: p.token, name: $("#hf-name").value.trim() || null }); toast(t("hf_added", { name: $("#hf-name").value.trim() || p.name })); }
    catch (e) { toast(e && e.code === "expired" ? t("hf_expired") : errText(e), true); }
    closeDialog(dlgEl);
  };
  $("#hf-cancel").onclick = () => closeDialog(dlgEl);
  dlgEl.addEventListener("close", () => { if (!answered) invoke("handoff_dismiss", { token: p.token }).catch(() => {}); finish(); }, { once: true });
  openDialog(dlgEl);
  $("#hf-name").select();
}

function wireHandoff() {
  tauri.event.listen("handoff-ask", (e) => { handoffQueue.push(e.payload); showNextHandoff(); });
  tauri.event.listen("handoff-added", (e) => { toast(t("hf_added", { name: e.payload.name })); });
  tauri.event.listen("handoff-error", (e) => toast(e.payload.code === "blocked_host" ? t("hf_blocked") : (e.payload.detail || e.payload.code), true));
  // A page or stream address: reuse the normal "add link" flow, which analyses it with the media engine.
  tauri.event.listen("handoff-media", async (e) => { await openAddUrl(e.payload.url); $("#add-ok")?.click(); });
}

/** What the page may know about the proxy password: only whether one is stored. */
function proxyCredHtml() {
  const st = state.settings.proxy_credentials;
  if (st === "saved") return `<p class="row-desc" id="o-proxy-cred">${esc(t("proxy_cred_saved"))} <button type="button" class="btn ghost sm" id="o-proxy-cred-clear">${esc(t("proxy_cred_remove"))}</button></p>`;
  if (st === "needs_reentry") return `<p class="row-desc" id="o-proxy-cred">${esc(t("proxy_cred_reenter"))}</p>`;
  return "";
}
