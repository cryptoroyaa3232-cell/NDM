"use strict";

/* Download list: table (IDM) / cards (ADM), category tree, selection, menus, toolbar. */

const COLS = [
  { key: "name", label: "col_name", cmp: (a, b) => a.title.localeCompare(b.title) },
  { key: "size", label: "col_size", cmp: (a, b) => (a.total ?? a.downloaded) - (b.total ?? b.downloaded) },
  { key: "status", label: "col_status", cmp: (a, b) => a.progress - b.progress },
  { key: "eta", label: "col_eta", cmp: (a, b) => etaOf(a) - etaOf(b) },
  { key: "speed", label: "col_speed", cmp: (a, b) => a.speed - b.speed },
  { key: "created", label: "col_date", cmp: (a, b) => a.created_ms - b.created_ms },
  { key: "dest", label: "col_dest", cmp: (a, b) => a.dest.localeCompare(b.dest) },
];

const etaOf = (task) => (task.status === "downloading" && task.speed > 0 && task.total ? (task.total - task.downloaded) / task.speed : Infinity);
const rowEls = new Map();

/* ---------------- tree / tabs ---------------- */

const TREE = [
  { grp: "grp_cats" },
  { id: "all", type: "all", icon: "inbox", label: "cat_all" },
  { id: "compressed", type: "cat", icon: "archive", color: "--c-archive", label: "cat_compressed" },
  { id: "documents", type: "cat", icon: "doc", color: "--c-doc", label: "cat_documents" },
  { id: "music", type: "cat", icon: "audio", color: "--c-audio", label: "cat_music" },
  { id: "programs", type: "cat", icon: "app", color: "--c-app", label: "cat_programs" },
  { id: "video", type: "cat", icon: "video", color: "--c-video", label: "cat_video" },
  { id: "other", type: "cat", icon: "file", color: "--c-other", label: "cat_other" },
  { grp: "grp_state" },
  { id: "unfinished", type: "state", icon: "hourglass", color: "--warn", label: "st_unfinished" },
  { id: "active", type: "state", icon: "play", color: "--accent", label: "st_active" },
  { id: "finished", type: "state", icon: "checkc", color: "--ok", label: "st_finished" },
  { grp: "grp_queues" },
  { id: "queue", type: "state", icon: "layers", color: "--accent", label: "q_main" },
];

/* ---------------- user queues (IDM's "Queues"): named lists you can start, stop and schedule on their own ---------------- */

const userQueues = () => uiPref("queues") || [];
const queueOf = (id) => (uiPref("taskQueue") || {})[id] || null;
const queueTasks = (qid) => [...state.tasks.values()].filter((x) => queueOf(x.id) === qid);
const treeNodes = () => [...TREE, ...userQueues().map((q) => ({ id: `uq:${q.id}`, type: "uq", icon: "layers", color: "--accent", name: q.name, qid: q.id }))];
const startQueue = (qid) => bulk("resume", queueTasks(qid).filter(isResumable));
const stopQueue = (qid) => bulk("pause", queueTasks(qid).filter(isActive));
/** What the scheduler starts and stops: everything, or one queue. */
const schedStart = (qid) => (qid && qid !== "all" ? startQueue(qid) : resumeAll());
const schedStop = (qid) => (qid && qid !== "all" ? stopQueue(qid) : stopAll());

async function assignQueue(tasks, qid) {
  const map = { ...(uiPref("taskQueue") || {}) };
  for (const x of tasks) { if (qid) map[x.id] = qid; else delete map[x.id]; }
  await setUiPref("taskQueue", map);
  renderTree(); syncRows(); updateToolbar();
  const q = userQueues().find((y) => y.id === qid);
  toast(qid && q ? t("q_added", { n: tasks.length, q: q.name }) : t("q_removed", { n: tasks.length }));
}

async function deleteQueue(qid) {
  const q = userQueues().find((y) => y.id === qid);
  if (!q || !(await confirmUser(t("q_delete_confirm", { q: q.name })))) return;
  await setUiPref("queues", userQueues().filter((y) => y.id !== qid));
  const map = { ...(uiPref("taskQueue") || {}) };
  for (const id of Object.keys(map)) if (map[id] === qid) delete map[id];
  await setUiPref("taskQueue", map);
  if (state.filter.value === `uq:${qid}`) state.filter = { type: "all", value: "all" };
  renderTree(); syncRows(); updateToolbar();
}

function openQueueDialog(existing = null) {
  $("#queue-body").innerHTML = `<h2 class="dlg-title">${icon("layers")} ${esc(t(existing ? "q_rename" : "q_new"))}</h2>
    <div class="row-s"><span class="row-title">${esc(t("q_name"))}</span><input id="q-name" type="text" value="${esc(existing ? existing.name : "")}" maxlength="40" autocomplete="off"></div>
    ${dlgBtns(btn("q-cancel", "ghost", t("cancel")), btn("q-save", "primary", t("save"), "check"))}`;
  openDialog($("#dlg-queue"));
  setTimeout(() => $("#q-name").focus(), 50);
  $("#q-cancel").onclick = () => closeDialog($("#dlg-queue"));
  const save = async () => {
    const name = $("#q-name").value.trim();
    if (!name) return toast(t("q_empty_name"), true);
    const list = userQueues();
    if (existing) await setUiPref("queues", list.map((y) => (y.id === existing.id ? { ...y, name } : y)));
    else await setUiPref("queues", [...list, { id: Date.now().toString(36), name }]);
    closeDialog($("#dlg-queue"));
    renderTree(); syncRows(); updateToolbar();
  };
  $("#q-save").onclick = save;
  $("#q-name").addEventListener("keydown", (e) => { if (e.key === "Enter") save(); });
}

/** IDM's export of the download list: one address per line, ready to copy and import again with "Batch download". */
function openExport() {
  const all = [...state.tasks.values()];
  const body = $("#export-body");
  const draw = (only) => {
    const list = (only === "unfinished" ? all.filter((x) => x.status !== "done") : all).map((x) => x.source_url);
    $("#export-text").value = list.join("\n");
    $("#export-count").textContent = t("export_count", { n: num(list.length, 0) });
  };
  body.innerHTML = `<h2 class="dlg-title">${icon("list")} ${esc(t("export_title"))}</h2><p class="dlg-sub">${esc(t("export_hint"))}</p>
    <div class="row-s"><span class="row-title">${esc(t("export_which"))}</span>${selectHtml("export-which", [["all", t("export_all")], ["unfinished", t("export_unfinished")]], "all")}</div>
    <textarea id="export-text" dir="ltr" spellcheck="false" readonly></textarea><p class="note" id="export-count"></p>
    ${dlgBtns(btn("export-close", "ghost", t("close")), btn("export-copy", "primary", t("a_copy_url"), "copy"))}`;
  draw("all");
  openDialog($("#dlg-export"));
  $("#export-which").onchange = (e) => draw(e.target.value);
  $("#export-close").onclick = () => closeDialog($("#dlg-export"));
  $("#export-copy").onclick = () => copyText($("#export-text").value);
}

function matchesNode(task, node) {
  switch (node.type) {
    case "all": return true;
    case "uq": return queueOf(task.id) === node.qid;
    case "cat": return taskCategory(task) === node.id;
    default:
      if (node.id === "finished") return task.status === "done";
      if (node.id === "active") return isActive(task);
      if (node.id === "unfinished") return task.status !== "done";
      return isActive(task) || task.status === "paused"; // main queue: everything waiting or running
  }
}

function renderTree() {
  const tree = $("#tree");
  const tasks = [...state.tasks.values()];
  tree.innerHTML = treeNodes().map((n) => {
    if (n.grp) return `<div class="grp">${esc(t(n.grp))}</div>`;
    const cnt = tasks.filter((x) => matchesNode(x, n)).length;
    const sel = state.filter.type === n.type && state.filter.value === n.id;
    return `<button class="node" type="button" data-type="${n.type}" data-id="${n.id}" aria-selected="${sel}" style="${n.color ? `--nc:var(${n.color})` : ""}">${icon(n.icon)}<span>${esc(n.name ?? t(n.label))}</span><span class="cnt">${num(cnt, 0)}</span></button>`;
  }).join("");
}

function setFilter(type, value) {
  state.filter = { type, value };
  state.selected.clear();
  renderTree(); syncRows(); updateToolbar();
}

/* ---------------- header ---------------- */

function renderHead() {
  $("#thead").innerHTML = COLS.map((c) => {
    const s = state.sort.key === c.key ? state.sort.dir : "";
    return `<button class="th" type="button" data-key="${c.key}" ${s ? `data-sort="${s}"` : ""} role="columnheader">${esc(t(c.label))}${icon("chev", "sm arr")}</button>`;
  }).join("");
}

/* ---------------- rows ---------------- */

function makeRow(task) {
  const el = document.createElement("div");
  el.className = "row";
  el.dataset.id = task.id;
  el.setAttribute("role", "row");
  el.innerHTML = `<div class="c c-name"><span class="ico"><span class="k"></span><span class="s"></span></span><span class="nm"></span></div><div class="c c-size"></div>
    <div class="c c-status"><span class="st"></span><div class="bar"><i></i></div></div>
    <div class="c c-eta"></div><div class="c c-speed"></div><div class="c c-date"></div><div class="c c-dest"></div>
    `;
  el._r = { ico: $(".ico", el), nm: $(".nm", el), size: $(".c-size", el), st: $(".st", el), bar: $(".bar > i", el), eta: $(".c-eta", el), speed: $(".c-speed", el), date: $(".c-date", el), dest: $(".c-dest", el), k: $(".ico .k", el), s: $(".ico .s", el) };
  el._v = {};
  return el;
}

function setIf(el, key, field, value, apply) {
  if (el._v[key] === value) return;
  el._v[key] = value;
  apply(field, value);
}

function updateRow(el, task) {
  const r = el._r;
  const kind = taskKind(task);
  el.dataset.status = task.status;
  el.setAttribute("aria-selected", String(state.selected.has(task.id)));
  const text = (f, v) => (f.textContent = v), html = (f, v) => (f.innerHTML = v);
  setIf(el, "kind", r.ico, kind, (f, k) => { f.style.setProperty("--fc", kindColor(k)); r.k.innerHTML = icon(KIND_ICON[k]); });
  const sIcon = { downloading: "playf", muxing: "playf", validating: "playf", queued: "pausef", paused: "pausef", done: "check", failed: "x", cancelled: "x" }[task.status] || "playf";
  setIf(el, "sico", r.s, sIcon, (f, v) => (f.innerHTML = icon(v)));
  setIf(el, "title", r.nm, task.title, (f, v) => { text(f, v); f.title = v; });
  const size = task.status === "done" ? fmtBytes(task.total) : task.total ? fmtBytes(task.total) : task.downloaded ? fmtBytes(task.downloaded) : "";
  setIf(el, "size", r.size, size, text);
  const pct = Math.round(Math.max(0, Math.min(1, task.progress)) * 100);
  const stText = task.status === "downloading" || task.status === "paused" ? `${t("s_" + task.status)} ${num(pct, 0)}٪`.replace("٪", state.lang === "fa" ? "٪" : "%") : t("s_" + task.status);
  setIf(el, "st", r.st, stText, text);
  if (el._v.pct !== pct) { el._v.pct = pct; r.bar.style.setProperty("--p", `${pct}%`); }
  const eta = etaOf(task);
  setIf(el, "eta", r.eta, isFinite(eta) ? fmtEta(eta) : "", text);
  setIf(el, "speed", r.speed, task.status === "downloading" ? fmtSpeed(task.speed) : "", text);
  setIf(el, "date", r.date, fmtDate(task.created_ms), text);
  setIf(el, "dest", r.dest, task.dest, (f, v) => { text(f, v); f.title = v; });
  if (task.status === "failed" && task.error) r.st.title = errText(task.error); else r.st.removeAttribute("title");
}

function visibleTasks() {
  const q = state.search.trim().toLowerCase();
  const node = treeNodes().find((n) => n.type && n.type === state.filter.type && (n.id === state.filter.value || n.type === "all")) || TREE[1];
  const cmp = (COLS.find((c) => c.key === state.sort.key) || COLS[5]).cmp;
  const sign = state.sort.dir === "asc" ? 1 : -1;
  return [...state.tasks.values()]
    .filter((x) => matchesNode(x, node) && (!q || x.title.toLowerCase().includes(q) || x.source_url.toLowerCase().includes(q)))
    .sort((a, b) => sign * cmp(a, b) || b.created_ms - a.created_ms);
}

/* Creates, updates, removes and reorders row elements without rebuilding them. */
function syncRows() {
  const box = $("#rows");
  const tasks = visibleTasks();
  const keep = new Set(tasks.map((x) => x.id));
  for (const [id, el] of rowEls) {
    if (!keep.has(id)) { rowEls.delete(id); el.remove(); }
  }
  let prev = null;
  tasks.forEach((task, i) => {
    let el = rowEls.get(task.id);
    if (!el) { el = makeRow(task); el.style.setProperty("--i", String(Math.min(i, 14))); rowEls.set(task.id, el); }
    updateRow(el, task);
    const expected = prev ? prev.nextSibling : box.firstChild;
    if (el !== expected) box.insertBefore(el, expected);
    prev = el;
  });
  $("#empty").hidden = tasks.length > 0;
  const empty = state.tasks.size === 0;
  $("#empty .empty-title").textContent = t(empty ? "empty_title" : "empty_filtered");
  $("#empty .empty-text").textContent = t(empty ? "empty_text" : "empty_filtered_text");
  renderTreeCounts();
  updateStatusBar();
}

function renderTreeCounts() {
  const tasks = [...state.tasks.values()];
  const nodes = treeNodes().filter((n) => n.id);
  const counts = new Map(nodes.map((n) => [n.id, 0]));
  for (const x of tasks) for (const n of nodes) if (matchesNode(x, n)) counts.set(n.id, counts.get(n.id) + 1);
  $$("#tree .node[data-id]").forEach((b) => {
    const el = $(".cnt", b), v = num(counts.get(b.dataset.id) ?? 0, 0);
    if (el.textContent !== v) el.textContent = v;
  });
}

function removeRowAnimated(id) {
  const el = rowEls.get(id);
  rowEls.delete(id);
  if (!el) return;
  if (!fx.flag("ui")) return el.remove();
  el.classList.add("leaving");
  setTimeout(() => el.remove(), 300);
}

/* A task that just finished gets a drawn check-mark, confetti and a chime. */
function celebrate(task) {
  const el = rowEls.get(task.id);
  if (el && fx.flag("done")) {
    $(".c-status", el).insertAdjacentHTML("beforeend", `<svg class="tick" viewBox="0 0 22 22"><circle cx="11" cy="11" r="10"/><path d="m6.5 11.5 3 3 6-6.5"/></svg>`);
    setTimeout(() => $(".tick", el)?.remove(), 2700);
    const r = el.getBoundingClientRect();
    fx.confetti(r.left + r.width / 2, r.top + r.height / 2);
  }
  fx.beep("done");
}

/* Progress ticks arrive many times a second per download. Rebuilding the whole list for each one is what
   made the window heavy, so ticks are merged into one repaint every 250 ms (status changes are immediate),
   and nothing is painted while the window is hidden. */
let flushTimer = 0, flushDirty = false;
function flushNow() {
  flushTimer = 0; flushDirty = false;
  syncRows(); updateToolbar();
}
function scheduleFlush(urgent) {
  if (document.hidden) { flushDirty = true; return; }
  if (urgent) { clearTimeout(flushTimer); flushNow(); return; }
  if (!flushTimer) flushTimer = setTimeout(flushNow, 250);
}
document.addEventListener("visibilitychange", () => { if (!document.hidden && (flushDirty || flushTimer)) { clearTimeout(flushTimer); flushNow(); } });

function upsertTask(task) {
  const old = state.tasks.get(task.id);
  state.tasks.set(task.id, task);
  const changed = !old || old.status !== task.status;
  scheduleFlush(changed);
  if (old && isActive(old) && task.status === "done") { celebrate(task); state.sessionDone = true; }
  if (old && isActive(old) && !isActive(task)) queueIdleCheck();
  if (old && old.status !== "failed" && task.status === "failed") fx.beep("error");
}

function removeTask(id) {
  state.tasks.delete(id);
  state.selected.delete(id);
  removeRowAnimated(id);
  syncRows();
  updateToolbar();
}

/* ---------------- status bar ---------------- */

function updateStatusBar() {
  const all = [...state.tasks.values()];
  const active = all.filter((x) => x.status === "downloading");
  $("#sb-count").textContent = t("sb_count", { n: num(all.length, 0), a: num(active.length, 0) });
  const total = active.reduce((s, x) => s + x.speed, 0);
  fx.tween($("#sb-speed"), total, (v) => (v > 1 ? fmtSpeed(v) : state.lang === "fa" ? "۰" : "0"));
  const kbps = state.settings?.speed_limit_kbps || 0;
  $("#sb-limit").innerHTML = kbps ? `${icon("speed", "sm")} ${esc(t("limit_on", { v: fmtBytes(kbps * 1024) + (state.lang === "fa" ? "/ث" : "/s") }))}` : "";
  $("#speed-quick-label").textContent = kbps ? fmtBytes(kbps * 1024) + (state.lang === "fa" ? "/ث" : "/s") : t("unlimited");
  $("#btn-speed-quick").classList.toggle("on", !!kbps);
  const st = state.tools;
  $("#sb-tools").innerHTML = st
    ? `<span class="dot ${st.ffmpeg ? "ok" : "no"}"></span>FFmpeg &nbsp; <span class="dot ${st.ytdlp ? "ok" : "no"}"></span>yt-dlp`
    : "";
}

/* One sample per second feeds the status-bar and per-download speed graphs. */
function sampleSpeeds() {
  const active = [...state.tasks.values()].filter((x) => x.status === "downloading");
  const total = active.reduce((s, x) => s + x.speed, 0);
  state.speedHist.push(total);
  if (state.speedHist.length > 60) state.speedHist.shift();
  fx.spark($("#sb-spark"), state.speedHist, 120, 24);
  for (const x of active) {
    const h = state.taskHist.get(x.id) || [];
    h.push(x.speed);
    if (h.length > 60) h.shift();
    state.taskHist.set(x.id, h);
  }
}

/* ---------------- selection ---------------- */

function selectedTasks() { return [...state.selected].map((id) => state.tasks.get(id)).filter(Boolean); }

function select(id, { ctrl = false, shift = false } = {}) {
  const order = visibleTasks().map((x) => x.id);
  if (shift && state.anchor && order.includes(state.anchor)) {
    const [a, b] = [order.indexOf(state.anchor), order.indexOf(id)].sort((x, y) => x - y);
    if (!ctrl) state.selected.clear();
    order.slice(a, b + 1).forEach((x) => state.selected.add(x));
  } else if (ctrl) {
    state.selected.has(id) ? state.selected.delete(id) : state.selected.add(id);
    state.anchor = id;
  } else {
    state.selected = new Set([id]);
    state.anchor = id;
  }
  refreshSelection();
}

function refreshSelection() {
  for (const [id, el] of rowEls) el.setAttribute("aria-selected", String(state.selected.has(id)));
  updateToolbar();
}

/* ---------------- task actions ---------------- */

async function taskAction(id, act) {
  try {
    if (act === "pause") await invoke("pause_task", { id });
    else if (act === "resume") await invoke("resume_task", { id });
    else if (act === "cancel") await invoke("cancel_task", { id });
    else if (act === "reveal") await invoke("reveal_task", { id });
    else if (act === "open") await openTaskSafely(id);
    else if (act === "remove") await invoke("remove_task", { id, deleteFile: false });
    else if (act === "remove-file") await invoke("remove_task", { id, deleteFile: true });
  } catch (e) { toast(errText(e), true); }
}

/** Programs and scripts only open after an explicit confirmation. */
async function openTaskSafely(id) {
  try { await invoke("open_task", { id }); }
  catch (e) {
    if (e && e.code === "risky_file") { if (await confirmUser(t("confirm_risky"))) await invoke("open_task", { id, allowRisky: true }); }
    else throw e;
  }
}

async function bulk(act, tasks = selectedTasks()) {
  for (const task of tasks) await taskAction(task.id, act);
}

async function redownload(task) {
  try {
    if (task.job.type === "file") await invoke("add_file", { url: task.job.url, name: task.title });
    else await invoke("add_media", { items: [{ source_url: task.source_url, title: task.title, plan: task.job.plan }] });
    toast(t("added"));
  } catch (e) { toast(errText(e), true); }
}

const resumeAll = () => bulk("resume", [...state.tasks.values()].filter(isResumable));
const stopAll = () => bulk("pause", [...state.tasks.values()].filter(isActive));

async function deleteSelected(withFile) {
  const list = selectedTasks();
  if (!list.length) return;
  if (withFile && !(await confirmUser(t("confirm_remove_file")))) return;
  for (const task of list) await taskAction(task.id, withFile ? "remove-file" : "remove");
}
async function deleteCompleted() {
  const done = [...state.tasks.values()].filter((x) => x.status === "done");
  if (!done.length) return toast(t("nothing_completed"));
  for (const task of done) await taskAction(task.id, "remove");
}

/* ---------------- menus ---------------- */

function showMenu(items, x, y, host = $("#ctx")) {
  host.innerHTML = items.map((it, i) => it === "-" ? "<hr>" : `<button type="button" role="menuitem" data-i="${i}" ${it.disabled ? "disabled" : ""}>${it.icon ? icon(it.icon, "sm") : `<span style="inline-size:14px"></span>`}<span>${esc(it.label)}</span>${it.check ? icon("check", "sm") : ""}${it.sc ? `<span class="sc">${esc(it.sc)}</span>` : ""}</button>`).join("");
  host.hidden = false;
  const w = host.offsetWidth, h = host.offsetHeight;
  const rtl = document.documentElement.dir === "rtl";
  let left = x;
  if (rtl && !host._anchorLeft) left = x - w;
  host.style.left = `${Math.max(6, Math.min(left, innerWidth - w - 6))}px`;
  host.style.top = `${Math.max(6, Math.min(y, innerHeight - h - 6))}px`;
  host.onclick = (e) => {
    const b = e.target.closest("button[data-i]");
    if (!b) return;
    hideMenu();
    items[Number(b.dataset.i)].act?.();
  };
}
function hideMenu() { $("#ctx").hidden = true; $$("#menubar button").forEach((b) => b.setAttribute("aria-expanded", "false")); }

function rowMenu(task) {
  const one = selectedTasks().length === 1;
  return [
    { label: t("a_open"), icon: "open", disabled: !(one && task.status === "done"), act: () => taskAction(task.id, "open") },
    { label: t("a_reveal"), icon: "folder", disabled: !one, act: () => taskAction(task.id, "reveal") },
    "-",
    { label: t("a_resume"), icon: "play", disabled: !selectedTasks().some(isResumable), act: () => bulk("resume") },
    { label: t("a_pause"), icon: "pause", disabled: !selectedTasks().some(isActive), act: () => bulk("pause") },
    { label: t("a_cancel"), icon: "stop", disabled: !selectedTasks().some((x) => isActive(x) || x.status === "paused"), act: () => bulk("cancel") },
    { label: t("a_redownload"), icon: "retry", disabled: !one, act: () => redownload(task) },
    "-",
    ...(aiConnected() ? [{ label: t("ai_ask_download"), icon: "sparkle", disabled: !one || task.status === "done", act: () => aiTaskHelp(task) }, { label: t("ai_suggest"), icon: "sparkle", act: () => aiSuggest(selectedTasks()) }, "-"] : []),
    ...userQueues().map((q) => ({ label: t("q_add_to", { q: q.name }), icon: "layers", check: selectedTasks().every((x) => queueOf(x.id) === q.id), act: () => assignQueue(selectedTasks(), q.id) })),
    { label: t("q_remove_from"), icon: "layers", disabled: !selectedTasks().some((x) => queueOf(x.id)), act: () => assignQueue(selectedTasks(), null) },
    "-",
    { label: t("a_copy_url"), icon: "copy", disabled: !one, act: () => copyText(task.source_url) },
    { label: t("a_props"), icon: "info", disabled: !one, act: () => openProps(task) },
    "-",
    { label: t("a_remove"), icon: "trash", sc: "Del", act: () => deleteSelected(false) },
    { label: t("a_remove_file"), icon: "trashok", disabled: !selectedTasks().some((x) => x.status === "done"), act: () => deleteSelected(true) },
  ];
}

/** Like IDM's File > Exit: running downloads are paused (progress kept) and Nova really quits, not just to the tray. */
async function exitApp() {
  const running = [...state.tasks.values()].filter(isActive);
  if (running.length && !(await confirmUser(t("exit_confirm")))) return;
  for (const x of running) { try { await invoke("pause_task", { id: x.id }); } catch { /* already stopped */ } }
  try { await invoke("power_action", { action: "exit" }); } catch (e) { toast(errText(e), true); }
}

async function copyText(s) {
  try { await navigator.clipboard.writeText(s); toast(t("copied")); } catch { toast(t("err_clipboard"), true); }
}

/* ---------------- IDM-style toolbar ---------------- */

const TOOLBAR = [
  { id: "add", icon: "plus", c: "--ok", label: "tb_add", act: () => openAddUrl() },
  { id: "resume", icon: "play", c: "--accent", label: "tb_resume", need: (s) => s.some(isResumable), act: () => bulk("resume") },
  { id: "stop", icon: "stop", c: "--warn", label: "tb_stop", need: (s) => s.some(isActive), act: () => bulk("pause") },
  { id: "stopall", icon: "stopall", c: "--danger", label: "tb_stopall", always: true, act: stopAll },
  "|",
  { id: "delete", icon: "trash", c: "--danger", label: "tb_delete", need: (s) => s.length > 0, act: () => deleteSelected(false) },
  { id: "delcomp", icon: "trashok", c: "--c-other", label: "tb_delcomp", always: true, act: deleteCompleted },
  "|",
  { id: "options", icon: "gear", c: "--c-other", label: "tb_options", always: true, act: () => openOptions() },
  { id: "sched", icon: "clock", c: "--c-doc", label: "tb_sched", always: true, act: () => openScheduler() },
  { id: "qstart", icon: "qstart", c: "--ok", label: "tb_qstart", always: true, act: resumeAll },
  { id: "qstop", icon: "qstop", c: "--warn", label: "tb_qstop", always: true, act: stopAll },
  "|",
  { id: "batch", icon: "list", c: "--c-audio", label: "tb_batch", always: true, act: () => openBatch() },
  { id: "grab", icon: "globe", c: "--c-image", label: "tb_grab", always: true, act: () => openGrabber() },
  { id: "speed", icon: "speed", c: "--accent", label: "tb_speed", always: true, act: (e) => openSpeedPopover(e) },
  "|",
  { id: "ai", icon: "sparkle", c: "--c-audio", label: "ai_title", always: true, act: () => openAiChat() },
];

function renderToolbar() {
  $("#toolbar").innerHTML = TOOLBAR.map((b, i) => b === "|" ? `<span class="tb-sep"></span>` : `<button class="tb" type="button" data-tb="${i}" style="--tc:var(${b.c})"><span class="tb-ico">${icon(b.icon)}</span><span class="tb-lbl">${esc(t(b.label))}</span></button>`).join("");
  updateToolbar();
}

function updateToolbar() {
  const sel = selectedTasks();
  $$("#toolbar .tb").forEach((el) => {
    const b = TOOLBAR[Number(el.dataset.tb)];
    el.disabled = !(b.always || (b.need && b.need(sel)));
  });
}

/* ---------------- menu bar ---------------- */

function menuDefs() {
  const themeItem = (v, l) => ({ label: t(l), check: state.settings.theme === v, act: () => applyThemeSetting(v) });
  const fxPreset = uiPref("fxMode") === "auto" ? "auto" : fxPresetOf({ ...FX_FULL, ...(uiPref("fxFlags") || {}) });
  const fxItem = (v, l) => ({ label: t(l), check: fxPreset === v, act: () => {
    if (v === "auto") setUiPref("fxMode", "auto");
    else { setUiPref("fxMode", "custom"); setUiPref("fxFlags", { full: FX_FULL, reduced: FX_REDUCED, off: FX_OFF }[v]); }
    applyFx();
  } });
  return [
    { label: "m_tasks", items: () => [
      { label: t("add_url"), icon: "plus", sc: "Ctrl+N", act: () => openAddUrl() },
      { label: t("tb_batch"), icon: "list", act: () => openBatch() },
      { label: t("tb_grab"), icon: "globe", act: () => openGrabber() },
      { label: t("paste_add"), icon: "paste", sc: "Ctrl+V", act: pasteAndAdd },
      "-",
      { label: t("q_new"), icon: "layers", act: () => openQueueDialog() },
      { label: t("m_export"), icon: "list", act: openExport },
      { label: t("dup_find"), icon: "copy", act: aiDuplicates },
      { label: t("ai_title"), icon: "sparkle", act: openAiChat },
      "-",
      { label: t("m_exit"), icon: "stop", sc: "Ctrl+Q", act: () => exitApp() },
    ] },
    { label: "m_downloads", items: () => [
      { label: t("tb_resume"), icon: "play", act: () => bulk("resume") },
      { label: t("tb_stop"), icon: "stop", act: () => bulk("pause") },
      { label: t("tb_stopall"), icon: "stopall", act: stopAll },
      "-",
      { label: t("tb_qstart"), icon: "qstart", act: resumeAll },
      { label: t("tb_delcomp"), icon: "trashok", act: deleteCompleted },
      "-",
      { label: t("tb_sched"), icon: "clock", act: () => openScheduler() },
      { label: t("tb_speed"), icon: "speed", act: () => openSpeedPopover() },
    ] },
    { label: "m_view", items: () => [
      themeItem("system", "theme_system"), themeItem("light", "theme_light"), themeItem("dark", "theme_dark"), "-",
      { label: "فارسی", check: state.lang === "fa", act: () => applyLanguage("fa") },
      { label: "English", check: state.lang === "en", act: () => applyLanguage("en") }, "-",
      fxItem("auto", "fx_auto"), fxItem("full", "fx_full"), fxItem("reduced", "fx_reduced"), fxItem("off", "fx_off"), "-",
    ] },
    { label: "m_help", items: () => [
      { label: t("sc_title"), icon: "keyboard", sc: "F1", act: () => openKeys() },
      { label: t("tools"), icon: "wrench", act: () => openOptions("tools") },
      { label: t("m_about"), icon: "info", act: () => openOptions("about") },
    ] },
  ];
}

function renderMenubar() {
  $("#menubar").innerHTML = menuDefs().map((m, i) => `<button type="button" role="menuitem" aria-haspopup="true" aria-expanded="false" data-m="${i}">${esc(t(m.label))}</button>`).join("");
}

async function pasteAndAdd() {
  try {
    const text = (await navigator.clipboard.readText()).trim();
    if (/^https?:\/\//i.test(text)) return analyze(text.split(/\s+/)[0]);
    openAddUrl();
  } catch { openAddUrl(); }
}

/* ---------------- wiring ---------------- */

function wireList() {
  $("#tree").addEventListener("click", (e) => {
    const b = e.target.closest(".node");
    if (!b) return;
    setFilter(b.dataset.type, b.dataset.id);
  });
  $("#tree").addEventListener("contextmenu", (e) => {
    const b = e.target.closest(".node");
    if (!b || !["uq", "state"].includes(b.dataset.type) || (b.dataset.type === "state" && b.dataset.id !== "queue")) return;
    e.preventDefault();
    const q = b.dataset.type === "uq" ? userQueues().find((y) => `uq:${y.id}` === b.dataset.id) : null;
    const items = q ? [
      { label: t("q_start"), icon: "qstart", act: () => startQueue(q.id) },
      { label: t("q_stop"), icon: "stopall", act: () => stopQueue(q.id) },
      "-",
      { label: t("q_rename"), icon: "gear", act: () => openQueueDialog(q) },
      { label: t("q_delete"), icon: "trash", act: () => deleteQueue(q.id) },
    ] : [
      { label: t("q_start"), icon: "qstart", act: resumeAll },
      { label: t("q_stop"), icon: "stopall", act: stopAll },
      "-",
      { label: t("q_new"), icon: "plus", act: () => openQueueDialog() },
    ];
    showMenu(items, e.clientX, e.clientY);
  });
  $("#thead").addEventListener("click", (e) => {
    const b = e.target.closest(".th");
    if (!b) return;
    const key = b.dataset.key;
    state.sort = { key, dir: state.sort.key === key && state.sort.dir === "asc" ? "desc" : "asc" };
    renderHead(); syncRows();
  });
  const rows = $("#rows");
  /* The whole card is one control. A plain click selects it and pauses a running download or resumes a stopped one;
     Ctrl/Shift-click only changes the selection (several downloads can be picked and then paused or resumed
     together). A finished download is opened by double-clicking it. */
  let lastToggle = { id: "", at: 0 };
  rows.addEventListener("click", (e) => {
    const el = e.target.closest(".row");
    if (!el) { state.selected.clear(); return refreshSelection(); }
    const task = state.tasks.get(el.dataset.id);
    const multi = e.ctrlKey || e.metaKey || e.shiftKey;
    select(el.dataset.id, { ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey });
    if (multi || !task || task.status === "done") return;
    const now = Date.now();
    if (lastToggle.id === task.id && now - lastToggle.at < 350) return;   // the second click of a double-click must not undo the first
    lastToggle = { id: task.id, at: now };
    if (isActive(task)) { taskAction(task.id, "pause"); toast(t("tap_paused", { n: task.title })); }
    else if (isResumable(task)) { taskAction(task.id, "resume"); toast(t("tap_resumed", { n: task.title })); }
  });
  rows.addEventListener("dblclick", (e) => {
    const el = e.target.closest(".row");
    const task = el && state.tasks.get(el.dataset.id);
    if (task && task.status === "done") taskAction(task.id, "open");
  });
  rows.addEventListener("contextmenu", (e) => {
    const el = e.target.closest(".row");
    if (!el) return;
    e.preventDefault();
    if (!state.selected.has(el.dataset.id)) select(el.dataset.id);
    showMenu(rowMenu(state.tasks.get(el.dataset.id)), e.clientX, e.clientY);
  });
  let pressTimer = 0;  // long-press = context menu on touch screens
  rows.addEventListener("touchstart", (e) => {
    const el = e.target.closest(".row");
    if (!el) return;
    const touch = e.touches[0];
    pressTimer = setTimeout(() => {
      if (!state.selected.has(el.dataset.id)) select(el.dataset.id);
      showMenu(rowMenu(state.tasks.get(el.dataset.id)), touch.clientX, touch.clientY);
    }, 520);
  }, { passive: true });
  ["touchend", "touchmove", "touchcancel"].forEach((n) => rows.addEventListener(n, () => clearTimeout(pressTimer), { passive: true }));

  $("#toolbar").addEventListener("click", (e) => {
    const el = e.target.closest(".tb");
    if (el) TOOLBAR[Number(el.dataset.tb)].act(e);
  });
  $("#menubar").addEventListener("click", (e) => {
    const b = e.target.closest("button[data-m]");
    if (!b) return;
    const open = b.getAttribute("aria-expanded") === "true";
    hideMenu();
    if (open) return;
    b.setAttribute("aria-expanded", "true");
    const r = b.getBoundingClientRect();
    const host = $("#ctx");
    host._anchorLeft = false;
    showMenu(menuDefs()[Number(b.dataset.m)].items(), document.documentElement.dir === "rtl" ? r.right : r.left, r.bottom + 4);
  });
  document.addEventListener("pointerdown", (e) => {
    if (!e.target.closest("#ctx") && !e.target.closest("#menubar")) hideMenu();
    if (!e.target.closest("#pop") && !e.target.closest("#btn-speed-quick") && !e.target.closest('[data-tb]')) $("#pop").hidden = true;
  });
}
