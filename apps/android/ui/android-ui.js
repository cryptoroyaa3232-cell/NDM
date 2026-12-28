"use strict";
/* Nova for Android: the screens. Three tabs (queue, completed, settings) that you can swipe between, one card per
   download, and sheets for everything else. Nothing here is shared with the desktop app; the engine is reached only
   through window.nova (android-shim.js). */
(() => {
  const { invoke, on, phone } = window.nova;
  const root = document.documentElement;
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => [...r.querySelectorAll(s)];
  const TABS = ["queue", "completed", "settings"];

  const state = {
    tasks: new Map(),
    settings: null,
    lang: "fa",
    tab: "queue",
    cat: "all",
    sort: { key: "created", dir: "desc" },
    search: "",
    selected: new Set(),
    sub: null,           // settings sub-page, or null for the main menu
    published: {},       // task id -> { path } once the finished file is in Download/Nova download manager
    detailsId: null,
    lastTap: { id: "", at: 0 },
    hinted: false,
    lastClip: "",
    notifAsked: false,
    update: { status: "idle", versionCode: 0, tagName: "", sizeBytes: 0, manual: false },
    ready: false,
  };

  /* ---------------- text, numbers, sizes ---------------- */

  const t = (key, vars = {}) => {
    const s = (I18N[state.lang] && I18N[state.lang][key]) || I18N.en[key] || key;
    return s.replace(/\{(\w+)\}/g, (_, k) => (vars[k] ?? ""));
  };
  const isFa = () => state.lang === "fa";
  const num = (n, d = 1) => new Intl.NumberFormat(isFa() ? "fa-IR" : "en-US", { maximumFractionDigits: d }).format(n);
  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  const icon = (n, c = "") => `<svg class="i ${c}" aria-hidden="true"><use href="#i-${n}"/></svg>`;
  const pct = (p) => `${num(Math.round(Math.max(0, Math.min(1, p || 0)) * 100), 0)}${isFa() ? "٪" : "%"}`;

  function fmtBytes(n) {
    if (n == null) return "";
    const u = isFa() ? ["بایت", "کیلوبایت", "مگابایت", "گیگابایت", "ترابایت"] : ["B", "KB", "MB", "GB", "TB"];
    let v = n, i = 0;
    while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
    return `${num(v, i === 0 ? 0 : i >= 3 ? 2 : 1)} ${u[i]}`;
  }
  const fmtSpeed = (n) => (n > 0 ? `${fmtBytes(n)}${isFa() ? "/ث" : "/s"}` : "");
  function fmtClock(secs) {
    if (!isFinite(secs) || secs <= 0) return "";
    const h = Math.floor(secs / 3600), m = Math.floor((secs % 3600) / 60), s = Math.round(secs % 60);
    const p = (x) => num(x, 0).padStart(isFa() ? 1 : 2, isFa() ? "۰" : "0");
    return h ? `${num(h, 0)}:${p(m)}:${p(s)}` : `${num(m, 0)}:${p(s)}`;
  }
  const maskUrl = (u) => String(u).replace(/^([a-z][a-z0-9+.-]*:\/\/)[^/@\s]*@/i, "$1");
  function errText(e) {
    if (!e) return t("err_generic");
    if (typeof e === "string") return e;
    return (isFa() ? e.message_fa : e.message) || e.message || t("err_generic");
  }

  /* ---------------- file kinds and categories ---------------- */

  const EXT = {
    video: "mp4 mkv avi mov webm flv wmv m4v ts 3gp mpg mpeg ogv".split(" "),
    audio: "mp3 m4a aac flac wav ogg opus wma aiff mka".split(" "),
    archive: "zip rar 7z tar gz bz2 xz iso cab tgz zst".split(" "),
    doc: "pdf doc docx xls xlsx ppt pptx txt epub csv rtf odt mobi".split(" "),
    app: "apk xapk apks aab jar".split(" "),
    image: "jpg jpeg png gif webp svg bmp heic avif tif tiff ico".split(" "),
  };
  const CAT_OF = { video: "video", audio: "music", archive: "compressed", doc: "documents", app: "programs", image: "other", other: "other" };
  const KIND_ICON = { video: "video", audio: "audio", archive: "archive", doc: "doc", app: "app", image: "image", other: "file" };
  const CATS = ["all", "video", "music", "compressed", "documents", "programs", "other"];

  function taskKind(task) {
    const name = (task.dest || task.title || "").split(/[\\/]/).pop().toLowerCase();
    const ext = name.includes(".") ? name.split(".").pop() : "";
    for (const [k, list] of Object.entries(EXT)) if (list.includes(ext)) return k;
    return "other";
  }
  const taskCategory = (task) => CAT_OF[taskKind(task)];
  const ACTIVE = ["queued", "downloading", "muxing", "validating"];
  const isActive = (x) => ACTIVE.includes(x.status);
  const isResumable = (x) => ["paused", "failed", "cancelled"].includes(x.status);
  const etaOf = (x) => (x.status === "downloading" && x.speed > 0 && x.total ? (x.total - x.downloaded) / x.speed : Infinity);

  /* ---------------- toasts and the floating notice ---------------- */

  function toast(text, isErr = false, action = null) {
    const el = document.createElement("div");
    el.className = "toast" + (isErr ? " err" : "");
    el.append(Object.assign(document.createElement("span"), { textContent: text }));
    const dismiss = () => { el.classList.add("out"); setTimeout(() => el.remove(), 240); };
    if (action) {
      const b = document.createElement("button");
      b.type = "button"; b.textContent = action.label;
      b.onclick = () => { action.run(); dismiss(); };
      el.append(b);
    }
    $("#toasts").append(el);
    setTimeout(dismiss, action ? 8000 : isErr ? 6000 : 2800);
  }

  /** A warning that floats above the tab bar. It can always be closed and never moves the cards. */
  function showNotice({ text, sub = "", actions = [], tone = "warn", onDismiss = null }) {
    const n = $("#notice");
    let dismissed = false;
    const dismiss = () => {
      if (dismissed) return;
      dismissed = true;
      n.hidden = true;
      if (typeof onDismiss === "function") onDismiss();
    };
    n.hidden = false;
    n.className = "notice " + tone;
    n.innerHTML = `${icon("info")}<div class="n-text"><b>${esc(text)}</b>${sub ? `<span>${esc(sub)}</span>` : ""}</div>
      ${actions.map((a, i) => `<button type="button" class="n-act" data-i="${i}">${esc(a.label)}</button>`).join("")}
      <button type="button" class="n-x" aria-label="${esc(t("close"))}">${icon("x")}</button>`;
    $$(".n-act", n).forEach((b) => (b.onclick = () => {
      try { actions[Number(b.dataset.i)].run(); } finally { dismiss(); }
    }));
    $(".n-x", n).onclick = dismiss;
  }

  const UPDATE_DISMISSED_KEY = "ndm_update_notice_dismissed";
  function updateNoticeDismissed(versionCode) {
    try { return window.localStorage.getItem(UPDATE_DISMISSED_KEY) === String(versionCode); } catch { return false; }
  }
  function rememberDismissedUpdate(versionCode) {
    try { window.localStorage.setItem(UPDATE_DISMISSED_KEY, String(versionCode)); } catch { /* local storage may be disabled */ }
  }
  function downloadLatestUpdate() {
    const started = phone.downloadLatestUpdate();
    toast(t(started ? "update_download_requested" : "update_download_failed"), !started);
  }
  function handleUpdateCheck(result) {
    if (!result || !["available", "current", "error"].includes(result.status)) return;
    state.update = {
      status: result.status,
      versionCode: Number(result.versionCode) || 0,
      tagName: String(result.tagName || ""),
      sizeBytes: Number(result.sizeBytes) || 0,
      manual: !!result.manual,
    };
    if (state.tab === "settings" && state.sub === "about") renderSettings();
    if (result.status === "available") {
      const versionCode = state.update.versionCode;
      if (versionCode && !updateNoticeDismissed(versionCode)) {
        showNotice({
          tone: "update",
          text: t("update_available_title", { version: num(versionCode, 0) }),
          sub: t("update_available_text"),
          actions: [{ label: t("update_download"), run: downloadLatestUpdate }],
          onDismiss: () => rememberDismissedUpdate(versionCode),
        });
      }
    } else if (result.manual && result.status === "current") {
      toast(t("update_current"));
    } else if (result.manual && result.status === "error") {
      toast(t("update_failed"), true);
    }
  }
  function requestUpdateCheck(force = false) {
    state.update = { ...state.update, status: "checking", manual: !!force };
    if (state.tab === "settings" && state.sub === "about") renderSettings();
    phone.checkForUpdates(!!force);
  }

  /* ---------------- sheets: the dark area outside one closes it ---------------- */

  const layer = $("#layer");
  const sheets = [];

  function openSheet(html, { dismissible = true, onClose = null, cls = "" } = {}) {
    const wrap = document.createElement("div");
    wrap.className = "scrim";
    wrap.innerHTML = `<div class="sheet ${cls}" role="dialog" aria-modal="true"><div class="grip"></div><div class="sheet-body">${html}</div></div>`;
    const rec = { el: wrap, body: $(".sheet-body", wrap), dismissible, onClose, closed: false };
    rec.close = (silent = false) => {
      if (rec.closed) return;
      rec.closed = true;
      const i = sheets.indexOf(rec);
      if (i >= 0) sheets.splice(i, 1);
      wrap.classList.add("leaving");
      setTimeout(() => { wrap.remove(); if (!sheets.length) layer.hidden = true; }, root.dataset.anim === "0" ? 0 : 180);
      if (!silent && rec.onClose) rec.onClose();
    };
    // Only a touch that lands on the dark area itself counts; a touch inside the sheet never closes it.
    wrap.addEventListener("click", (e) => { if (e.target === wrap && rec.dismissible) rec.close(); });
    layer.hidden = false;
    layer.append(wrap);
    sheets.push(rec);
    requestAnimationFrame(() => wrap.classList.add("shown"));
    return rec;
  }
  const closeTopSheet = () => { const s = sheets[sheets.length - 1]; if (!s) return false; s.close(); return true; };

  const btn = (id, cls, label, ic = "") => `<button type="button" class="btn ${cls}" id="${id}">${ic ? icon(ic) : ""}<span>${esc(label)}</span></button>`;

  /* ---------------- backend helpers ---------------- */

  async function saveSettings(patch) {
    try {
      const next = { ...state.settings, ...patch };
      delete next.effective_download_dir;
      // The save folder on Android is fixed: the app's own area first, then Download/Nova download manager.
      next.download_dir = null;
      next.category_dirs = {};
      state.settings = await invoke("save_settings", { settings: next });
      return true;
    } catch (e) { toast(errText(e), true); return false; }
  }
  const uiPref = (k, d) => (state.settings && state.settings.ui && state.settings.ui[k] !== undefined ? state.settings.ui[k] : d);
  function setUiPref(k, v) {
    if (!state.settings) return Promise.resolve(false);
    return saveSettings({ ui: { ...(state.settings.ui || {}), [k]: v } });
  }

  async function act(id, what) {
    try { await invoke(what + "_task", { id }); }
    catch (e) { toast(errText(e), true); }
  }

  const publicPathOf = (task) => (state.published[task.id] && state.published[task.id].path) || "";
  const shownPathOf = (task) => publicPathOf(task) || task.dest;

  const canRedownload = (x) => !isActive(x) && !!x.job && (x.job.type === "file" || x.job.type === "media");

  async function redownload(task) {
    let r;
    if (task.job.type === "file") {
      try { await addOne(task.job.url, task.title); r = { ok: true, name: task.title }; } catch (e) { r = { error: errText(e) }; }
    } else {
      // A stream's addresses expire: the page is analysed again and the quality picked anew.
      toast(t("analyzing"));
      r = await addLink(task.source_url, "", "", false, { off: true });
    }
    if (r.ok) { toast(t("added", { n: r.name })); goTab("queue"); }
    else if (r.auth) openAdd(task.source_url);
    else if (!r.cancelled) toast(r.error || t("err_generic"), true);
  }

  async function openTask(task) {
    if (!task || task.status !== "done") return;
    if (!phone.openFile(task.id, task.dest)) toast(t("open_failed"), true);
  }

  /* ---------------- the cards ---------------- */

  const cards = new Map(); // task id -> element

  function makeCard(task) {
    const el = document.createElement("article");
    el.className = "card";
    el.dataset.id = task.id;
    // One compact row, like ADM's list: icon, name, one info line, one state icon, and a thin bar along the bottom.
    el.innerHTML = `<span class="ico"></span><div class="c-meta"><div class="nm" dir="auto"></div><div class="st"><span class="f1"></span><span class="f2"></span></div></div><span class="state"></span><div class="bar"><i></i></div><span class="tick" hidden></span>`;
    el._r = { ico: $(".ico", el), nm: $(".nm", el), f1: $(".f1", el), f2: $(".f2", el), state: $(".state", el), bar: $(".bar > i", el) };
    el._v = {};
    return el;
  }
  function setIf(el, key, value, apply) {
    if (el._v[key] === value) return;
    el._v[key] = value;
    apply(value);
  }

  function updateCard(el, task) {
    const r = el._r;
    const kind = taskKind(task);
    el.dataset.status = task.status;
    const sel = state.selected.has(task.id);
    el.setAttribute("aria-selected", String(sel));
    setIf(el, "kind", kind, (k) => { r.ico.style.setProperty("--fc", `var(--c-${k})`); r.ico.innerHTML = icon(KIND_ICON[k]); });
    setIf(el, "title", task.title, (v) => { r.nm.textContent = v; });
    const p = Math.round(Math.max(0, Math.min(1, task.progress || 0)) * 100);
    if (el._v.p !== p) { el._v.p = p; r.bar.style.setProperty("--p", `${p}%`); }
    const live = task.status === "downloading";
    const size = task.status === "done" ? fmtBytes(task.total ?? task.downloaded)
      : task.total ? `${fmtBytes(task.downloaded)} / ${fmtBytes(task.total)} · ${pct(task.progress)}` : `${fmtBytes(task.downloaded)} · ${pct(task.progress)}`;
    let right;
    if (live) right = `${icon("bolt")}${esc(fmtSpeed(task.speed) || "…")}`;
    else if (task.status === "failed" && task.error) right = `<span class="bad">${esc(errText(task.error))}</span>`;
    else right = esc(t("s_" + task.status));
    setIf(el, "f1", size, (v) => { r.f1.textContent = v; });
    setIf(el, "f2", right + (live ? "|1" : ""), () => { r.f2.innerHTML = right; r.f2.className = "f2" + (live ? " sp" : ""); });
    const sIcon = task.status === "done" ? "check" : isActive(task) ? "pausef" : "playf";
    setIf(el, "sicon", sIcon, (v) => { r.state.innerHTML = icon(v); });
  }

  function visibleTasks(tab) {
    const q = state.search.trim().toLowerCase();
    const list = [...state.tasks.values()].filter((x) => {
      if (tab === "queue" ? x.status === "done" : x.status !== "done") return false; // the two tabs never share a card
      if (state.cat !== "all" && taskCategory(x) !== state.cat) return false;
      return !q || (x.title || "").toLowerCase().includes(q) || (x.source_url || "").toLowerCase().includes(q);
    });
    const { key, dir } = state.sort;
    const sgn = dir === "asc" ? 1 : -1;
    const val = (x) => (key === "name" ? (x.title || "").toLowerCase() : key === "size" ? (x.total ?? x.downloaded ?? 0) : key === "speed" ? (x.speed || 0) : (x.created_ms || 0));
    list.sort((a, b) => { const A = val(a), B = val(b); return A < B ? -sgn : A > B ? sgn : 0; });
    return list;
  }

  function syncList(tab) {
    const host = $("#list-" + tab);
    const items = visibleTasks(tab);
    const want = new Set(items.map((x) => x.id));
    for (const el of [...host.children]) if (!want.has(el.dataset.id)) { el.remove(); }
    let prev = null;
    for (const task of items) {
      let el = cards.get(task.id);
      if (!el) { el = makeCard(task); cards.set(task.id, el); }
      updateCard(el, task);
      const at = prev ? prev.nextSibling : host.firstChild;
      if (el.parentNode !== host || at !== el) host.insertBefore(el, at);
      prev = el;
    }
    for (const id of [...cards.keys()]) if (!state.tasks.has(id)) { cards.get(id).remove(); cards.delete(id); }
    const empty = $("#empty-" + tab);
    empty.hidden = items.length > 0;
    if (!empty.hidden) {
      const searching = state.search.trim() || state.cat !== "all";
      empty.innerHTML = `<div class="empty-art">${icon(tab === "queue" ? "qcircle" : "checkc", "big")}</div>
        <p class="empty-title">${esc(t(searching ? "empty_search" : tab === "queue" ? "empty_queue" : "empty_done"))}</p>
        <p class="empty-text">${esc(t(searching ? "empty_search_d" : tab === "queue" ? "empty_queue_d" : "empty_done_d"))}</p>
        ${!searching && tab === "queue" ? `<button class="btn primary" type="button" id="empty-add">${icon("plus")}<span>${esc(t("add_url"))}</span></button>` : ""}`;
      const b = $("#empty-add", empty);
      if (b) b.onclick = () => openAdd();
    }
  }

  let flushTimer = 0, flushDirty = false;
  function flushNow() {
    flushTimer = 0; flushDirty = false;
    syncList("queue"); syncList("completed");
    renderHead(); renderSelection(); refreshDetails();
  }
  function scheduleFlush(urgent) {
    if (document.hidden) { flushDirty = true; return; }
    if (urgent) { clearTimeout(flushTimer); flushNow(); return; }
    if (!flushTimer) flushTimer = setTimeout(flushNow, 250);
  }
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) return;
    if (flushDirty || flushTimer) { clearTimeout(flushTimer); flushNow(); }
    resync();
    clipCheck();
  });

  function upsertTask(task) {
    const old = state.tasks.get(task.id);
    state.tasks.set(task.id, task);
    scheduleFlush(!old || old.status !== task.status);
    if (old && isActive(old) && task.status === "done") celebrate(task);
  }
  function removeTask(id) {
    state.tasks.delete(id);
    state.selected.delete(id);
    delete state.published[id];
    if (state.detailsId === id) { state.detailsId = null; closeTopSheet(); }
    scheduleFlush(true);
  }
  function celebrate(task) {
    const el = cards.get(task.id);
    if (!el || root.dataset.anim === "0") return;
    const tick = $(".tick", el);
    tick.hidden = false;
    setTimeout(() => { tick.hidden = true; }, 1600);
  }

  /** Re-reads the list from the engine: events can be missed while the screen was off. */
  async function resync() {
    try {
      const list = await invoke("list_tasks");
      const ids = new Set(list.map((x) => x.id));
      for (const id of [...state.tasks.keys()]) if (!ids.has(id)) state.tasks.delete(id);
      list.forEach((x) => state.tasks.set(x.id, x));
      state.published = { ...state.published, ...phone.published() };
      scheduleFlush(true);
    } catch { /* keep what is shown */ }
  }

  /* ---------------- header and the selection bar ---------------- */

  function renderHead() {
    const tab = state.tab;
    $("#title").textContent = t("tab_" + tab);
    const all = [...state.tasks.values()];
    const sub = $("#sub");
    if (tab === "settings") { sub.hidden = true; }
    else {
      sub.hidden = false;
      const shown = tab === "queue" ? all.filter((x) => x.status !== "done").length : all.filter((x) => x.status === "done").length;
      sub.textContent = t(shown === 1 ? "count_1" : "count_n", { n: num(shown, 0) });
      sub.classList.toggle("live", tab === "queue" && all.some((x) => x.status === "downloading"));
    }
    $("#btn-search").hidden = tab === "settings";
    $("#btn-ai").hidden = tab === "settings";
    $("#btn-filter").hidden = tab === "settings";
    $("#btn-filter").classList.toggle("on", state.cat !== "all");
    $("#btn-search").classList.toggle("on", !$("#searchbar").hidden);
    $$("#nav .it[data-tab]").forEach((b) => b.setAttribute("aria-selected", String(b.dataset.tab === tab)));
  }

  function renderSelection() {
    const n = state.selected.size;
    $("#head").hidden = n > 0;
    $("#selbar").hidden = n === 0;
    root.classList.toggle("selecting", n > 0);
    for (const [id, el] of cards) el.setAttribute("aria-selected", String(state.selected.has(id)));
    if (!n) return;
    $("#sel-count").textContent = t("selected_n", { n: num(n, 0) });
    const sel = selectedTasks();
    const anyActive = sel.some(isActive);
    const toggle = $("#sel-toggle");
    toggle.innerHTML = icon(anyActive ? "pausef" : "playf");
    toggle.title = toggle.ariaLabel = t(anyActive ? "a_pause" : "a_resume");
    toggle.disabled = !sel.some((x) => isActive(x) || isResumable(x));
  }

  const selectedTasks = () => [...state.selected].map((id) => state.tasks.get(id)).filter(Boolean);
  function toggleSelect(id) {
    if (state.selected.has(id)) state.selected.delete(id); else state.selected.add(id);
    renderSelection();
  }
  const clearSelection = () => { if (!state.selected.size) return false; state.selected.clear(); renderSelection(); return true; };

  async function bulk(what, tasks) {
    for (const x of tasks) await act(x.id, what);
  }

  /* ---------------- tabs, swipe and animation ---------------- */

  const track = $("#track"), pager = $("#pager");
  const isRtl = () => root.dir === "rtl";
  /** Where a tab sits from the left edge: with a right-to-left language the queue is the right-most tab. */
  const posOf = (tab) => (isRtl() ? TABS.length - 1 - TABS.indexOf(tab) : TABS.indexOf(tab));
  const tabAt = (pos) => TABS[isRtl() ? TABS.length - 1 - pos : pos];
  let width = 0;
  const measure = () => { width = pager.clientWidth || window.innerWidth || 360; };
  const animOn = () => root.dataset.anim !== "0";

  function place(tab, animate) {
    measure();
    track.style.transition = animate && animOn() ? "transform .3s cubic-bezier(.2,.8,.2,1)" : "none";
    track.style.transform = `translate3d(${-posOf(tab) * width}px,0,0)`;
  }

  function goTab(tab, { animate = true } = {}) {
    if (!TABS.includes(tab)) return;
    const changed = tab !== state.tab;
    if (changed) { clearSelection(); state.tab = tab; }
    place(tab, animate);
    TABS.forEach((n) => $("#pane-" + n).toggleAttribute("inert", n !== tab));
    if (tab === "settings" && !$("#searchbar").hidden) closeSearch();
    renderHead();
    if (!changed) { const pane = $("#pane-" + tab); if (pane.scrollTop) pane.scrollTo({ top: 0, behavior: animOn() ? "smooth" : "auto" }); }
  }

  /* One finger drags the whole track. The browser keeps vertical scrolling (touch-action: pan-y); we only take the
     gesture once it is clearly more horizontal than vertical, so the two never fight. The ends do not move. */
  const drag = { id: -1, mode: "idle", x0: 0, y0: 0, t0: 0, lastX: 0, lastT: 0, vx: 0, base: 0 };

  pager.addEventListener("pointerdown", (e) => {
    if (e.pointerType === "mouse" && e.button !== 0) return;
    if (sheets.length) return;
    measure();
    Object.assign(drag, { id: e.pointerId, mode: "pending", x0: e.clientX, y0: e.clientY, t0: e.timeStamp, lastX: e.clientX, lastT: e.timeStamp, vx: 0, base: -posOf(state.tab) * width });
  });
  pager.addEventListener("pointermove", (e) => {
    if (e.pointerId !== drag.id || drag.mode === "idle") return;
    const dx = e.clientX - drag.x0, dy = e.clientY - drag.y0;
    if (drag.mode === "pending") {
      if (Math.abs(dy) > 10 && Math.abs(dy) >= Math.abs(dx)) { drag.mode = "idle"; return; }      // a vertical scroll
      if (Math.abs(dx) < 10 || Math.abs(dx) < Math.abs(dy) * 1.4) return;
      drag.mode = "drag";
      cancelPress();
      try { pager.setPointerCapture(e.pointerId); } catch { /* pointer already gone */ }
      track.style.transition = "none";
      pager.classList.add("dragging");
    }
    const dt = Math.max(1, e.timeStamp - drag.lastT);
    drag.vx = 0.8 * drag.vx + 0.2 * ((e.clientX - drag.lastX) / dt);
    drag.lastX = e.clientX; drag.lastT = e.timeStamp;
    const x = Math.max(-(TABS.length - 1) * width, Math.min(0, drag.base + dx)); // no movement past the first or last tab
    track.style.transform = `translate3d(${x}px,0,0)`;
  });
  const endDrag = (e, cancelled) => {
    if (e.pointerId !== drag.id) return;
    const was = drag.mode;
    drag.mode = "idle"; drag.id = -1;
    pager.classList.remove("dragging");
    if (was !== "drag") return;
    suppressClick(); // the finger that swiped must not also tap a card
    const dx = e.clientX - drag.x0;
    let pos = posOf(state.tab);
    if (!cancelled && (Math.abs(dx) > width * 0.28 || Math.abs(drag.vx) > 0.45)) {
      const dir = (Math.abs(drag.vx) > 0.45 ? drag.vx : dx) < 0 ? 1 : -1;
      pos = Math.max(0, Math.min(TABS.length - 1, pos + dir));
    }
    goTab(tabAt(pos));
  };
  pager.addEventListener("pointerup", (e) => endDrag(e, false));
  pager.addEventListener("pointercancel", (e) => endDrag(e, true));
  window.addEventListener("resize", () => place(state.tab, false));

  /* ---------------- touching the cards ---------------- */

  let pressTimer = 0, pressId = "", pressX = 0, pressY = 0, pressFired = false, clickBlockedUntil = 0;
  const cancelPress = () => { clearTimeout(pressTimer); pressTimer = 0; };
  const suppressClick = () => { clickBlockedUntil = Date.now() + 350; };

  function cardOf(target) { return target.closest && target.closest(".card"); }

  for (const tab of ["queue", "completed"]) {
    const host = $("#list-" + tab);
    host.addEventListener("pointerdown", (e) => {
      const el = cardOf(e.target);
      pressFired = false;
      if (!el) return;
      pressId = el.dataset.id; pressX = e.clientX; pressY = e.clientY;
      cancelPress();
      pressTimer = setTimeout(() => {
        pressTimer = 0; pressFired = true; suppressClick();
        if (!state.selected.has(pressId)) toggleSelect(pressId);
        try { navigator.vibrate && navigator.vibrate(12); } catch { /* no vibrator */ }
      }, 480);
    });
    host.addEventListener("pointermove", (e) => { if (pressTimer && Math.hypot(e.clientX - pressX, e.clientY - pressY) > 9) cancelPress(); });
    for (const ev of ["pointerup", "pointercancel", "pointerleave"]) host.addEventListener(ev, cancelPress);
    host.addEventListener("contextmenu", (e) => e.preventDefault());
    host.addEventListener("click", (e) => {
      const el = cardOf(e.target);
      if (!el || pressFired || Date.now() < clickBlockedUntil) { pressFired = false; return; }
      onCardTap(el.dataset.id);
    });
  }

  /* The whole card is one control: a tap pauses a running download and resumes a stopped one. A finished card is
     opened with a double tap. While cards are selected a tap selects or unselects instead. */
  function onCardTap(id) {
    const task = state.tasks.get(id);
    if (!task) return;
    if (state.selected.size) { toggleSelect(id); return; }
    if (task.status === "done") { openTask(task); return; }   // one touch is enough
    const now = Date.now();
    const el = cards.get(id);
    if (el && now - (el._tapAt || 0) < 350) return;   // a second tap of a double tap must not undo the first
    if (el) el._tapAt = now;
    if (isActive(task)) act(id, "pause");
    else if (isResumable(task)) act(id, "resume");
  }

  /* ---------------- sheets: filter, delete, exit, details, menu ---------------- */

  function openFilter() {
    const all = [...state.tasks.values()].filter((x) => (state.tab === "queue" ? x.status !== "done" : x.status === "done"));
    const sorts = [["created", "sort_date"], ["name", "sort_name"], ["size", "sort_size"], ["speed", "sort_speed"]];
    const rec = openSheet(`<h3 class="s-title">${icon("filter")} ${esc(t("filter_cat"))}</h3>
      <div class="opt-list">${CATS.map((c) => `<button type="button" class="opt" data-cat="${c}" aria-checked="${state.cat === c}">${icon("check", "tick")}<span>${esc(t("cat_" + c))}</span><em>${num(c === "all" ? all.length : all.filter((x) => taskCategory(x) === c).length, 0)}</em></button>`).join("")}</div>
      <h3 class="s-title small">${esc(t("sort_by"))}</h3>
      <div class="opt-list">${sorts.map(([k, l]) => `<button type="button" class="opt" data-sort="${k}" aria-checked="${state.sort.key === k}">${icon("check", "tick")}<span>${esc(t(l))}</span></button>`).join("")}</div>`);
    rec.body.insertAdjacentHTML("beforeend", `<div class="s-actions col">${btn("flt-dup", "ghost", t("dup_find"), "copy")}</div>`);
    $("#flt-dup", rec.body).onclick = () => { rec.close(); openDuplicates(); };
    if (state.tab === "completed" && all.length) {
      // ADM's "clear old finished downloads": one tap to review and remove every finished item.
      rec.body.insertAdjacentHTML("beforeend", `<div class="s-actions col">${btn("flt-clear", "danger", t("clear_finished"), "trash")}</div>`);
      $("#flt-clear", rec.body).onclick = () => { rec.close(); openDelete(all); };
    }
    rec.body.onclick = (e) => {
      const c = e.target.closest("[data-cat]"), s = e.target.closest("[data-sort]");
      if (c) { state.cat = c.dataset.cat; rec.close(); scheduleFlush(true); }
      if (s) { state.sort = { key: s.dataset.sort, dir: s.dataset.sort === "name" ? "asc" : "desc" }; rec.close(); scheduleFlush(true); }
    };
  }

  function openDelete(tasks) {
    if (!tasks.length) return;
    const hasFiles = tasks.some((x) => x.status === "done");
    if (!hasFiles && !uiPref("android_confirm_delete", true)) {
      Promise.all(tasks.map((x) => invoke("remove_task", { id: x.id, delete_file: false }).catch((e) => toast(errText(e), true)))).then(() => { state.selected.clear(); scheduleFlush(true); });
      return;
    }
    const rec = openSheet(`<h3 class="s-title">${icon("trash")} ${esc(t("del_title", { n: num(tasks.length, 0) }))}</h3>
      <p class="s-sub">${esc(t(hasFiles ? "del_text_files" : "del_text"))}</p>
      <div class="s-actions col">${btn("del-list", "ghost", t("del_list"))}${hasFiles ? btn("del-file", "danger", t("del_file"), "trash") : ""}${btn("del-cancel", "ghost", t("cancel"))}</div>`);
    const run = async (withFile) => {
      rec.close();
      for (const x of tasks) { try { await invoke("remove_task", { id: x.id, delete_file: withFile }); } catch (e) { toast(errText(e), true); } }
      state.selected.clear();
      scheduleFlush(true);
    };
    $("#del-list", rec.body).onclick = () => run(false);
    const f = $("#del-file", rec.body);
    if (f) f.onclick = () => run(true);
    $("#del-cancel", rec.body).onclick = () => rec.close();
  }

  function openExit() {
    const rec = openSheet(`<h3 class="s-title">${icon("power")} ${esc(t("exit_title"))}</h3>
      <p class="s-sub">${esc(t("exit_text"))}</p>
      <div class="s-actions">${btn("exit-cancel", "ghost", t("cancel"))}${btn("exit-ok", "danger", t("exit"), "power")}</div>`);
    $("#exit-cancel", rec.body).onclick = () => rec.close();
    $("#exit-ok", rec.body).onclick = () => { rec.close(); phone.exitApp(); };
  }

  function detailsHtml(task) {
    const eta = etaOf(task);
    const rows = [
      ["d_status", t("s_" + task.status)],
      ["d_size", task.total ? fmtBytes(task.total) : "—"],
      ["d_done", fmtBytes(task.downloaded)],
      ["d_speed", task.status === "downloading" ? fmtSpeed(task.speed) || "—" : "—"],
      ["d_eta", isFinite(eta) ? fmtClock(eta) : "—"],
    ];
    const published = publicPathOf(task);
    return `<h3 class="s-title" dir="auto">${esc(task.title)}</h3>
      <div class="bar big"><i style="--p:${Math.round((task.progress || 0) * 100)}%"></i></div><div class="d-pct">${pct(task.progress)}</div>
      <dl class="kv">${rows.map(([k, v]) => `<dt>${esc(t(k))}</dt><dd>${esc(v)}</dd>`).join("")}
        <dt>${esc(t("d_url"))}</dt><dd class="ltr">${esc(maskUrl(task.source_url))}</dd>
        <dt>${esc(t(published ? "d_saved" : "d_saving"))}</dt><dd class="ltr">${esc(published || t("d_app_area"))}</dd></dl>
      ${task.status === "failed" && task.error ? `<p class="s-msg bad">${esc(errText(task.error))}</p>` : ""}`;
  }
  function openDetails(task) {
    state.detailsId = task.id;
    const again = canRedownload(task) ? btn("det-again", "ghost", t("a_redownload"), "retry") : "";
    const multi = multiCfg().on && task.job && task.job.type === "file"
      ? `<div id="det-multi"><div class="sc-line"><b>${esc(t("multi_this"))}</b><button type="button" class="sw" id="det-multi-sw" role="switch" aria-checked="false"><span class="switch"><i></i></span></button></div><div id="det-multi-body"></div></div>` : "";
    const rec = openSheet(`<div id="det">${detailsHtml(task)}</div>${multi}<div class="s-actions">${again}${btn("det-copy", "ghost", t("copy_link"), "copy")}${btn("det-close", "primary", t("close"))}</div>`, { onClose: () => { state.detailsId = null; } });
    $("#det-copy", rec.body).onclick = () => { phone.copy(task.source_url); toast(t("link_copied")); };
    $("#det-close", rec.body).onclick = () => rec.close();
    if (multi) {
      $("#det-multi-sw", rec.body).onclick = (e) => setTaskMulti(task.id, e.currentTarget.getAttribute("aria-checked") !== "true");
      startMultiPolling();
    }
    if (again) $("#det-again", rec.body).onclick = () => { rec.close(); redownload(task); };
  }
  function refreshDetails() {
    if (!state.detailsId) return;
    const task = state.tasks.get(state.detailsId), box = $("#det");
    if (task && box) box.innerHTML = detailsHtml(task);
  }

  function openMore() {
    const sel = selectedTasks();
    if (!sel.length) return;
    const one = sel.length === 1 ? sel[0] : null;
    const items = [];
    if (one && one.status === "done") items.push(["open", "open", t("a_open")], ["share", "link", t("a_share")]);
    if (one) items.push(["details", "info", t("details")]);
    if (one && canRedownload(one)) items.push(["again", "retry", t("a_redownload")]);
    items.push(["copy", "copy", t("copy_link")]);
    if (aiConnected()) {
      if (one && one.status !== "done") items.push(["askai", "sparkle", t("ai_ask_download")]);
      items.push(["suggest", "sparkle", t("ai_suggest")]);
    }
    const rec = openSheet(`<div class="opt-list menu">${items.map(([id, ic, label]) => `<button type="button" class="opt" data-m="${id}">${icon(ic)}<span>${esc(label)}</span></button>`).join("")}</div>`);
    rec.body.onclick = (e) => {
      const m = e.target.closest("[data-m]");
      if (!m) return;
      rec.close();
      if (m.dataset.m === "open") openTask(one);
      if (m.dataset.m === "again") { clearSelection(); redownload(one); }
      if (m.dataset.m === "share" && !phone.share(one.id, one.dest)) toast(t("open_failed"), true);
      if (m.dataset.m === "details") { clearSelection(); openDetails(one); }
      if (m.dataset.m === "askai") { clearSelection(); openTaskHelp(one); }
      if (m.dataset.m === "suggest") { const picked = sel.slice(); clearSelection(); openSuggest(picked); }
      if (m.dataset.m === "copy") { phone.copy(sel.map((x) => x.source_url).join("\n")); toast(t("link_copied")); }
    };
  }

  /* ---------------- adding links ---------------- */

  const FILE_EXT = new Set([...Object.values(EXT).flat()]);
  function nameFromUrl(u) {
    try {
      const last = new URL(u).pathname.split("/").filter(Boolean).pop() || "download";
      return decodeURIComponent(last);
    } catch { return "download"; }
  }
  const extOf = (name) => (name.includes(".") ? name.split(".").pop().toLowerCase() : "");
  const extractUrls = (text) => [...new Set(String(text).match(/https?:\/\/[^\s<>"']+/gi) || [])];

  /* ---- where finished files go: a default folder inside Downloads, optionally one folder per kind, or a folder picked per download ---- */
  const saveMode = () => uiPref("android_save_mode", "single");
  const saveBase = () => uiPref("android_base", "Nova download manager");
  const pushSaveConfig = () => phone.setSaveConfig(saveMode(), saveBase());
  const recentFolders = () => uiPref("android_folders", []) || [];
  const folderLabel = (sub) => `Download/${saveBase()}${sub ? "/" + sub : saveMode() === "type" ? "/…" : ""}`;

  function openFolderPicker(current, done) {
    const list = recentFolders();
    const rec = openSheet(`<h3 class="s-title">${icon("folder")} ${esc(t("folder_pick"))}</h3>
      <div class="opt-list"><button type="button" class="opt" data-f="" aria-checked="${!current}">${icon("check", "tick")}<span dir="ltr">${esc(folderLabel(""))}</span><em>${esc(t("folder_default"))}</em></button>
        ${list.map((f) => `<button type="button" class="opt" data-f="${esc(f)}" aria-checked="${current === f}">${icon("check", "tick")}<span dir="ltr">${esc(folderLabel(f))}</span></button>`).join("")}</div>
      <label class="lbl">${esc(t("folder_new"))}</label>
      <div class="field"><input id="fld-new" type="text" dir="ltr" maxlength="40" placeholder="${esc(t("folder_name_ph"))}" autocomplete="off" autocapitalize="off" spellcheck="false"><button type="button" class="btn primary" id="fld-ok">${icon("check")}</button></div>`);
    const pick = async (f) => {
      const clean = f.replace(/[\\/:*?"<>|]/g, "_").trim();
      if (clean) await setUiPref("android_folders", [clean, ...recentFolders().filter((x) => x !== clean)].slice(0, 8));
      rec.close(); done(clean);
    };
    rec.body.addEventListener("click", (e) => { const o = e.target.closest("[data-f]"); if (o) pick(o.dataset.f); });
    $("#fld-ok", rec.body).onclick = () => pick($("#fld-new", rec.body).value);
  }

  /** The very first download is when the app explains why it wants to show a notification. */
  async function maybeAskNotifications() {
    if (phone.notificationsAllowed() || uiPref("android_notif_asked", false)) return;
    await setUiPref("android_notif_asked", true);
    const rec = openSheet(`<h3 class="s-title">${icon("bell")} ${esc(t("notif_title"))}</h3><p class="s-sub">${esc(t("notif_text"))}</p>
      <div class="s-actions">${btn("notif-later", "ghost", t("notif_later"))}${btn("notif-allow", "primary", t("notif_allow"))}</div>`);
    $("#notif-later", rec.body).onclick = () => rec.close();
    $("#notif-allow", rec.body).onclick = () => { rec.close(); phone.requestNotifications(); };
  }

  async function addOne(url, name, folder = "") {
    const choice = typeof state.addMulti === "boolean" ? { multi: state.addMulti } : {};
    const id = await invoke("add_file", { url, name: name || nameFromUrl(url), ...choice });
    if (folder) phone.setTaskFolder(id, `${saveBase()}/${folder}`);   // a folder chosen for this download only
    return id;
  }

  /* ---------------- video and audio streams ---------------- */

  /**
   * Downloads a stream or a site's media: the person picks a quality (audio that comes separately is merged by the
   * core), and only the plan the core offered is sent back. Returns like [addLink], plus {cancelled:true}.
   */
  async function addMedia(url, info, folder = "", nameOverride = "", auto = false) {
    // Every finished file is checked with FFprobe and merged with FFmpeg: without them nothing can be delivered,
    // so say it now instead of failing after the download.
    const tools = await invoke("tools_status").catch(() => null);
    if (!tools || !tools.ffmpeg_found) return { error: t("media_no_ffmpeg") };
    const items = ((info && info.items) || []).filter((i) => i.options && i.options.length).slice(0, 100);
    if (!items.length) return { error: t("media_no_options") };
    const chosen = auto ? items.map((item) => ({ item, option: item.options[0] })) : await pickMedia(info, items);
    if (!chosen || !chosen.length) return { cancelled: true };
    const payload = chosen.map(({ item, option }) => ({
      source_url: url,
      title: String(nameOverride || item.title || info.title || nameFromUrl(url)).slice(0, 200),
      plan: option.plan,
    }));
    try {
      const ids = await invoke("add_media", { items: payload });
      if (folder) ids.forEach((id) => phone.setTaskFolder(id, `${saveBase()}/${folder}`));
      return { ok: true, name: payload.length > 1 ? String(info.title || payload[0].title) : payload[0].title };
    } catch (e) { return { error: errText(e) }; }
  }

  /** The quality chooser: resolves to [{item, option}] or null when dismissed. */
  function pickMedia(info, items) {
    return new Promise((resolve) => {
      let done = false;
      const finish = (v) => { if (!done) { done = true; resolve(v); } };
      const many = items.length > 1;
      const optionText = (o) => `${o.label}${o.est_size ? ` · ${fmtBytes(o.est_size)}` : ""}${o.needs_mux ? ` · ${t("media_merge")}` : ""}`;
      const rows = items.map((item, i) => `<div class="media-item">
          ${many ? `<label class="media-pick"><input type="checkbox" data-i="${i}" checked> <b dir="auto">${esc(item.title || info.title || "")}</b></label>` : ""}
          <select class="media-q" data-i="${i}" dir="ltr" aria-label="${esc(t("media_quality"))}">${item.options.map((o, j) => `<option value="${j}">${esc(optionText(o))}</option>`).join("")}</select>
        </div>`).join("");
      const rec = openSheet(`<h3 class="s-title">${icon("list")} ${esc(t("media_title"))}</h3>
        <p class="s-sub" dir="auto">${esc(info.title || "")}</p>
        <div class="media-list">${rows}</div>
        <div class="s-actions">${btn("media-cancel", "ghost", t("cancel"))}${btn("media-ok", "primary", t("media_download"), "check")}</div>`,
        { onClose: () => finish(null) });
      $("#media-cancel", rec.body).onclick = () => rec.close();
      $("#media-ok", rec.body).onclick = () => {
        const out = [];
        items.forEach((item, i) => {
          const box = $(`input[data-i="${i}"]`, rec.body);
          if (box && !box.checked) return;
          out.push({ item, option: item.options[Number($(`select[data-i="${i}"]`, rec.body).value)] });
        });
        finish(out);
        rec.close(true);
      };
    });
  }

  /* ---- downloads the person already has ---- */
  function askDuplicate(text, choices) {
    return new Promise((resolve) => {
      let answer = null;
      const rec = openSheet(`<h3 class="s-title">${icon("copy")} ${esc(t("dup_title"))}</h3><p class="s-sub" dir="auto">${esc(text)}</p>
        <div class="s-actions col">${choices.map(([id, cls, label]) => `<button type="button" class="btn ${cls}" data-dup="${id}"><span>${esc(label)}</span></button>`).join("")}</div>`,
        { onClose: () => resolve(answer) });   // the back button and a tap outside give up
      rec.body.onclick = (e) => { const b = e.target.closest("[data-dup]"); if (b) { answer = b.dataset.dup; rec.close(); } };
    });
  }

  /**
   * Null when the download should be added, else what addLink returns. `dup` is shared by one list of links, which
   * is asked about once; {off:true} is for a download the person has just asked to have again.
   */
  async function passDuplicates(query, dup) {
    if (dup.off) return null;
    const found = (await invoke("find_duplicates", query).catch(() => []) || [])
      // A finished file is moved to Download: missing from the app's own folder is not missing.
      .filter((d) => d.status !== "done" || d.file_exists || !!state.published[d.task_id]);
    if (!found.length) return null;
    if (dup.batch) {
      dup.answer ??= (await askDuplicate(t("dup_q_batch", { n: found[0].name }), [["skip", "ghost", t("dup_skip_all")], ["add", "primary", t("dup_add_all")]])) || "skip";
      return dup.answer === "add" ? null : { cancelled: true };
    }
    const old = found.find((d) => d.task_id && (d.status === "paused" || d.status === "failed"));
    const done = found.find((d) => d.task_id && d.status === "done");
    const shown = old || done || found[0];
    const choices = [["add", old ? "ghost" : "primary", t("dup_again")], ["cancel", "ghost", t("cancel")]];
    if (old) choices.unshift(["resume", "primary", t("dup_resume")]);
    else if (done) choices.unshift(["open", "ghost", t("a_open")]);
    const answer = await askDuplicate(`${t("dup_q_" + shown.reason, { n: shown.name })} ${t("dup_keeps")}`, choices);
    if (answer === "add") return null;
    if (answer === "resume") { await act(old.task_id, "resume"); return { cancelled: true, handled: "resume" }; }
    if (answer === "open") { openTask(state.tasks.get(done.task_id)); return { cancelled: true, handled: "open" }; }
    return { cancelled: true };
  }

  /** Adds one link. Returns {ok, name}, {auth:true}, {cancelled:true} or {error}. */
  async function addLink(url, folder = "", nameOverride = "", auto = false, dup = {}) {
    let name = null, size = null;
    try {
      const a = await invoke("analyze_link", { url });
      if (a && a.kind === "media") return (await passDuplicates({ url }, dup)) || await addMedia(url, a.info, folder, nameOverride, auto);
      if (a && a.kind === "file") { name = a.name; url = a.url || url; size = a.size; }
      else if (FILE_EXT.has(extOf(nameFromUrl(url)))) name = nameFromUrl(url);     // a plain video/audio file link
      else return { error: t("unsupported_link") };
    } catch (e) {
      if (e && e.code === "auth_required") return { auth: true };
      const fallback = nameFromUrl(url);
      if (e && (e.code === "invalid_url" || e.code === "blocked_host" || e.code === "blocked")) return { error: errText(e) };
      if (!FILE_EXT.has(extOf(fallback))) return { error: errText(e) };
      name = fallback;
    }
    if (nameOverride) name = nameOverride;
    const query = { url, name: name || nameFromUrl(url) };
    if (Number.isInteger(size) && size > 0) query.size = size;
    const stopped = await passDuplicates(query, dup);
    if (stopped) return stopped;
    try { await addOne(url, name, folder); return { ok: true, name }; } catch (e) { return { error: errText(e) }; }
  }

  function openAdd(prefill = "") {
    const rec = openSheet(`<h3 class="s-title">${icon("link")} ${esc(t("add_title"))}</h3>
      <p class="s-sub">${esc(t("add_sub"))}</p>
      <div class="field"><input id="add-url" type="url" dir="ltr" inputmode="url" placeholder="https://" autocomplete="off" autocapitalize="off" spellcheck="false" value="${esc(prefill)}"><button id="add-paste" class="round sm" type="button" aria-label="${esc(t("paste"))}">${icon("paste")}</button></div>
      <button type="button" class="folder-row" id="add-folder">${icon("folder")}<span class="fl-l">${esc(t("save_to"))}</span><b dir="ltr" id="add-folder-v">${esc(folderLabel(""))}</b>${icon("back", "chev")}</button>
      ${multiCfg().on ? `<div class="sc-line"><b>${esc(t("multi_this"))}</b><button type="button" class="sw" id="add-multi" role="switch" aria-checked="${!!multiCfg().all}"><span class="switch"><i></i></span></button></div>` : ""}
      <div id="add-sig" class="chips" hidden></div>
      ${aiConnected() ? btn("add-ai", "ghost", t("ai_analyze"), "sparkle") : ""}
      <div id="add-aibox" class="ai-card" hidden></div>
      <div id="add-msg" class="s-msg" hidden></div>
      <div class="row-btns">${btn("add-batch", "ghost", t("add_batch"), "list")}${btn("add-grab", "ghost", t("add_grab"), "net")}</div>
      <div class="s-actions">${btn("add-cancel", "ghost", t("cancel"))}${btn("add-ok", "primary", t("ok"), "check")}</div>`,
      { onClose: () => invoke("cancel_analyze").catch(() => {}) });
    const input = $("#add-url", rec.body), msg = $("#add-msg", rec.body), ok = $("#add-ok", rec.body);
    const say = (text, cls = "") => { msg.hidden = !text; msg.className = "s-msg " + cls; msg.textContent = text; };
    if (!prefill) {
      const clip = (phone.clipboard() || "").trim();
      if (/^https?:\/\/\S+$/i.test(clip)) input.value = clip;
    }
    let folder = "", pickName = "", sigTimer = 0;
    // Checks that never leave the device and never depend on the AI.
    const sigBox = $("#add-sig", rec.body);
    const checkSignals = () => {
      clearTimeout(sigTimer);
      sigTimer = setTimeout(async () => {
        const u = input.value.trim();
        if (!/^https?:\/\/\S+$/i.test(u)) { sigBox.hidden = true; return; }
        const r = await invoke("ai_link_signals", { url: u }).catch(() => null);
        const list = (r && r.ok && r.data) || [];
        sigBox.hidden = !list.length;
        sigBox.innerHTML = `<span class="lbl">${esc(t("ai_local_checks"))}</span>${sigChips(list)}`;
      }, 300);
    };
    input.addEventListener("input", checkSignals); checkSignals();
    const aiBtn = $("#add-ai", rec.body);
    if (aiBtn) aiBtn.onclick = async () => {
      const u = input.value.trim();
      if (!/^https?:\/\/\S+$/i.test(u)) return say(t("invalid_url"), "bad");
      const box = $("#add-aibox", rec.body);
      aiBtn.disabled = true; box.hidden = false; box.innerHTML = `<span class="ring-spin sm"></span> ${esc(t("ai_thinking"))}`;
      let probe = null;
      try { const a = await invoke("analyze_link", { url: u }); if (a && a.kind === "file") probe = { name: a.name, size: a.size ?? null, mime: "" }; } catch { /* the AI still sees the link */ }
      const r = await aiCall("ai_link", { url: u, probe });
      aiBtn.disabled = false;
      if (rec.closed) return;
      if (!r.ok) { box.innerHTML = `<span class="bad">${esc(aiErrorText(r))}</span>`; return; }
      const d = r.data;
      box.innerHTML = `<div>${riskChip(d.risk)}<span class="chip">${esc(t("cat_" + d.category))}</span></div><b dir="auto">${esc(d.suggested_name)}</b>
        ${d.reasons.length ? `<ul class="steps" dir="auto">${d.reasons.map((x) => `<li>${esc(x)}</li>`).join("")}</ul>` : ""}${d.note ? `<p class="note" dir="auto">${esc(d.note)}</p>` : ""}
        <p class="note dim">${esc(t("ai_no_guarantee"))}</p>${btn("ai-use", "primary", t("ai_use_suggestion"), "check")}`;
      $("#ai-use", box).onclick = () => { pickName = d.suggested_name; folder = d.folder; $("#add-folder-v", rec.body).textContent = folderLabel(folder); toast(t("ai_done")); };
    };
    const multiSw = $("#add-multi", rec.body);
    if (multiSw) multiSw.onclick = () => multiSw.setAttribute("aria-checked", String(multiSw.getAttribute("aria-checked") !== "true"));
    $("#add-folder", rec.body).onclick = () => openFolderPicker(folder, (f) => { folder = f; $("#add-folder-v", rec.body).textContent = folderLabel(f); });
    $("#add-paste", rec.body).onclick = () => { const c = (phone.clipboard() || "").trim(); if (c) input.value = c; input.focus(); };
    $("#add-cancel", rec.body).onclick = () => rec.close();
    $("#add-batch", rec.body).onclick = () => { const u = input.value; rec.close(); openBatch(u); };
    $("#add-grab", rec.body).onclick = () => { const u = input.value.trim(); rec.close(); openGrab(/^https?:\/\//i.test(u) ? u : ""); };
    const submit = async (url) => {
      ok.disabled = true;
      say(t("analyzing"), "busy");
      state.addMulti = multiSw ? multiSw.getAttribute("aria-checked") === "true" : null;
      const r = await addLink(url, folder, pickName);
      state.addMulti = null;
      ok.disabled = false;
      if (r.ok) { rec.close(true); toast(t("added", { n: r.name })); goTab("queue"); maybeAskNotifications(); return; }
      if (r.handled) { rec.close(true); if (r.handled === "resume") goTab("queue"); return; }
      if (r.cancelled) return say("");
      if (r.auth) return askAuth(url);
      say(r.error || t("err_generic"), "bad");
    };
    const askAuth = (url) => {
      rec.body.innerHTML = `<h3 class="s-title">${icon("shield")} ${esc(t("auth_title"))}</h3><p class="s-sub">${esc(t("auth_text"))}</p>
        <div class="field"><input id="auth-user" type="text" dir="ltr" autocomplete="username" placeholder="${esc(t("auth_user"))}"></div>
        <div class="field"><input id="auth-pass" type="password" dir="ltr" autocomplete="current-password" placeholder="${esc(t("auth_pass"))}"></div>
        <div id="auth-msg" class="s-msg" hidden></div>
        <div class="s-actions">${btn("auth-cancel", "ghost", t("cancel"))}${btn("auth-ok", "primary", t("ok"), "check")}</div>`;
      $("#auth-cancel", rec.body).onclick = () => rec.close();
      $("#auth-ok", rec.body).onclick = async () => {
        const u = $("#auth-user", rec.body).value, p = $("#auth-pass", rec.body).value;
        if (!u) return;
        const m = url.match(/^(https?:\/\/)(.*)$/i);
        const withAuth = `${m[1]}${encodeURIComponent(u)}:${encodeURIComponent(p)}@${m[2]}`;
        const r = await addLink(withAuth, folder);
        if (r.ok) { rec.close(true); toast(t("added", { n: r.name })); goTab("queue"); maybeAskNotifications(); }
        else if (r.handled) rec.close(true);
        else if (!r.cancelled) { const box = $("#auth-msg", rec.body); box.hidden = false; box.className = "s-msg bad"; box.textContent = r.auth ? t("auth_wrong") : r.error; }
      };
    };
    ok.onclick = () => {
      const url = input.value.trim();
      if (!/^https?:\/\/\S+$/i.test(url)) return say(t("invalid_url"), "bad");
      submit(url);
    };
    input.addEventListener("keydown", (e) => { if (e.key === "Enter") ok.click(); });
    setTimeout(() => { if (!prefill) input.focus(); }, 250);
  }

  function openBatch(seed = "") {
    const rec = openSheet(`<h3 class="s-title">${icon("list")} ${esc(t("batch_title"))}</h3><p class="s-sub">${esc(t("batch_hint"))}</p>
      <textarea id="batch-text" dir="ltr" rows="6" spellcheck="false" placeholder="https://…"></textarea>
      <div id="batch-msg" class="s-msg" hidden></div>
      <div class="s-actions">${btn("batch-cancel", "ghost", t("cancel"))}${btn("batch-ok", "primary", t("batch_add", { n: "0" }), "plus")}</div>`);
    const ta = $("#batch-text", rec.body), ok = $("#batch-ok", rec.body), msg = $("#batch-msg", rec.body);
    ta.value = seed;
    const urls = () => extractUrls(ta.value);
    const refresh = () => { const n = urls().length; $("span", ok).textContent = t("batch_add", { n: num(n, 0) }); ok.disabled = n === 0; };
    ta.addEventListener("input", refresh); refresh();
    $("#batch-cancel", rec.body).onclick = () => rec.close();
    ok.onclick = async () => {
      const list = urls();
      ok.disabled = true; ta.disabled = true;
      let added = 0, failed = 0, skipped = 0;
      const dup = { batch: true, answer: null };
      for (let i = 0; i < list.length; i++) {
        msg.hidden = false; msg.className = "s-msg busy"; msg.textContent = t("batch_progress", { i: num(i + 1, 0), n: num(list.length, 0) });
        const r = await addLink(list[i], "", "", true, dup);   // many links at once: the first (best) quality of each
        if (r.ok) added++; else if (r.cancelled) skipped++; else failed++;
      }
      rec.close(true);
      toast(t(failed ? "batch_done_some" : "batch_done", { n: num(added, 0), f: num(failed, 0) }) + (skipped ? ` ${t("dup_batch_skipped", { n: num(skipped, 0) })}` : ""), failed > 0 && added === 0);
      if (added) { goTab("queue"); maybeAskNotifications(); }
    };
  }

  const GRAB_KINDS = {
    all: [], image: EXT.image.filter((e) => ["jpg", "jpeg", "png", "gif", "webp"].includes(e)), video: EXT.video, audio: EXT.audio,
    document: EXT.doc, archive: EXT.archive, program: ["apk", "xapk", "apks"],
  };
  function openGrab(seed = "") {
    let gid = null, timer = 0, files = [];
    const rec = openSheet(`<h3 class="s-title">${icon("net")} ${esc(t("grab_title"))}</h3><p class="s-sub">${esc(t("grab_hint"))}</p><div id="grab-body"></div>`,
      { cls: "tall", onClose: () => { clearInterval(timer); if (gid) invoke("grab_forget", { id: gid }).catch(() => {}); } });
    const body = $("#grab-body", rec.body);
    const form = () => {
      body.innerHTML = `<div class="field"><input id="g-url" type="url" dir="ltr" inputmode="url" placeholder="https://" autocomplete="off" spellcheck="false" value="${esc(seed)}"></div>
        <label class="lbl">${esc(t("grab_depth"))}</label>
        <div class="seg" id="g-depth">${[0, 1, 2].map((d) => `<button type="button" data-v="${d}" aria-pressed="${d === 1}">${esc(t(d === 0 ? "grab_depth_0" : "grab_depth_n", { n: num(d, 0) }))}</button>`).join("")}</div>
        <label class="lbl">${esc(t("grab_types"))}</label>
        <div class="seg wrap" id="g-kind">${Object.keys(GRAB_KINDS).map((k) => `<button type="button" data-v="${k}" aria-pressed="${k === "all"}">${esc(t("grab_k_" + k))}</button>`).join("")}</div>
        <div id="g-msg" class="s-msg" hidden></div>
        <div class="s-actions">${btn("g-cancel", "ghost", t("cancel"))}${btn("g-go", "primary", t("grab_start"), "search")}</div>`;
      const seg = (id) => { const box = $(id, body); box.onclick = (e) => { const b = e.target.closest("button"); if (!b) return; $$("button", box).forEach((x) => x.setAttribute("aria-pressed", String(x === b))); }; };
      seg("#g-depth"); seg("#g-kind");
      $("#g-cancel", body).onclick = () => rec.close();
      $("#g-go", body).onclick = async () => {
        const url = $("#g-url", body).value.trim(), msg = $("#g-msg", body);
        if (!/^https?:\/\/\S+$/i.test(url)) { msg.hidden = false; msg.className = "s-msg bad"; msg.textContent = t("invalid_url"); return; }
        const depth = Number($("#g-depth [aria-pressed=true]", body).dataset.v), kind = $("#g-kind [aria-pressed=true]", body).dataset.v;
        try { gid = await invoke("grab_start", { options: { start_url: url, max_depth: depth, extensions: GRAB_KINDS[kind] } }); }
        catch (e) { msg.hidden = false; msg.className = "s-msg bad"; msg.textContent = errText(e); return; }
        running();
      };
    };
    const running = () => {
      body.innerHTML = `<div class="spin-row"><span class="ring-spin"></span><div><b>${esc(t("grab_running"))}</b><div id="g-stat" class="s-sub"></div></div></div>
        <div class="s-actions">${btn("g-stop", "danger", t("grab_stop"), "x")}</div>`;
      $("#g-stop", body).onclick = () => invoke("grab_cancel", { id: gid }).catch(() => {});
      clearInterval(timer);
      timer = setInterval(async () => {
        try {
          const s = await invoke("grab_status", { id: gid });
          if (!s) return;
          const stat = $("#g-stat", body);
          if (stat) stat.textContent = `${t("grab_pages")}: ${num(s.progress.pages_visited, 0)} · ${t("grab_found")}: ${num(s.progress.files_found, 0)}`;
          if (s.state !== "running") { clearInterval(timer); if (s.state === "failed") return failed(s.error); results(); }
        } catch (e) { clearInterval(timer); failed(e); }
      }, 600);
    };
    const failed = (e) => {
      body.innerHTML = `<p class="s-msg bad">${esc(t("grab_failed"))}: ${esc(errText(e))}</p><div class="s-actions">${btn("g-back", "primary", t("grab_back"))}</div>`;
      $("#g-back", body).onclick = form;
    };
    const results = async () => {
      try { files = (await invoke("grab_files", { id: gid })) || []; } catch (e) { return failed(e); }
      if (!files.length) {
        body.innerHTML = `<p class="s-sub">${esc(t("grab_none"))}</p><div class="s-actions">${btn("g-back", "primary", t("grab_back"))}</div>`;
        $("#g-back", body).onclick = form; return;
      }
      const picked = new Set(files.map((_, i) => i));
      const SHOW = 300;
      body.innerHTML = `<div class="field"><input id="g-filter" type="search" dir="auto" placeholder="${esc(t("grab_filter_ph"))}"></div>
        <div class="row-btns"><button type="button" class="btn ghost" id="g-all">${esc(t("select_all"))}</button><button type="button" class="btn ghost" id="g-none">${esc(t("grab_select_none"))}</button></div>
        <div class="gl" id="g-list"></div>
        <div class="s-actions">${btn("g-back", "ghost", t("grab_back"))}${btn("g-add", "primary", "", "plus")}</div>`;
      const list = $("#g-list", body), add = $("#g-add", body);
      const draw = () => {
        const q = $("#g-filter", body).value.trim().toLowerCase();
        const rows = files.map((f, i) => [f, i]).filter(([f]) => !q || f.name.toLowerCase().includes(q) || f.url.toLowerCase().includes(q)).slice(0, SHOW);
        list.innerHTML = rows.map(([f, i]) => `<label class="gl-row"><input type="checkbox" data-i="${i}" ${picked.has(i) ? "checked" : ""}><span class="gl-name" dir="auto">${esc(f.name)}</span></label>`).join("");
        $("span", add).textContent = t("grab_add", { n: num(picked.size, 0) });
        add.disabled = picked.size === 0;
      };
      list.onchange = (e) => { const c = e.target; if (c.dataset.i === undefined) return; if (c.checked) picked.add(Number(c.dataset.i)); else picked.delete(Number(c.dataset.i)); $("span", add).textContent = t("grab_add", { n: num(picked.size, 0) }); add.disabled = picked.size === 0; };
      $("#g-filter", body).oninput = draw;
      $("#g-all", body).onclick = () => { files.forEach((_, i) => picked.add(i)); draw(); };
      $("#g-none", body).onclick = () => { picked.clear(); draw(); };
      $("#g-back", body).onclick = form;
      add.onclick = async () => {
        add.disabled = true;
        try {
          const ids = await invoke("grab_queue", { id: gid, indexes: [...picked], subfolder: true });
          rec.close(); toast(t("grab_added", { n: num((ids || []).length, 0) })); goTab("queue"); maybeAskNotifications();
        } catch (e) { toast(errText(e), true); add.disabled = false; }
      };
      draw();
    };
    form();
  }

  /* ---------------- settings: only what works on a phone ---------------- */

  const connChoices = [1, 2, 4, 8, 12, 16, 24, 32].map((n) => [n, num(n, 0)]);
  const parallelChoices = [1, 2, 3, 4, 5, 6, 8, 10, 12, 16].map((n) => [n, num(n, 0)]);
  const limitChoices = () => [[0, t("limit_off")], ...[256, 512, 1024, 2048, 5120, 10240].map((k) => [k, `${fmtBytes(k * 1024)}${isFa() ? "/ث" : "/s"}`])];
  const retryChoices = [1, 3, 5, 6, 10, 20, 30].map((n) => [n, num(n, 0)]);
  const chunkChoices = () => [[0, t("chunk_auto")], ...[256, 512, 1024, 2048, 4096, 8192, 16384].map((k) => [k, fmtBytes(k * 1024)])];
  /** One-tap speed profiles; "custom" is whatever matches none of them. */
  const PROFILES = {
    eco: { connections: 4, max_concurrent: 2, dynamic_split: true, chunk_kb: 0 },
    balanced: { connections: 8, max_concurrent: 3, dynamic_split: true, chunk_kb: 0 },
    turbo: { connections: 32, max_concurrent: 3, dynamic_split: true, chunk_kb: 0, speed_limit_kbps: 0 },
  };
  const profileNow = () => Object.keys(PROFILES).find((p) => Object.entries(PROFILES[p]).every(([k, v]) => state.settings[k] === v)) || "custom";
  const secChoices = (list) => list.map((n) => [n, `${num(n, 0)} ${t("seconds")}`]);

  const SET_PAGES = {
    general: {
      icon: "palette", rows: () => [
        { key: "language", label: "set_language", type: "choice", options: [["fa", "فارسی"], ["en", "English"]], get: () => state.settings.language, set: (v) => setLanguage(v) },
        { key: "theme", label: "set_theme", type: "choice", options: [["system", t("theme_system")], ["light", t("theme_light")], ["dark", t("theme_dark")]], get: () => state.settings.theme || "system", set: async (v) => { if (await saveSettings({ theme: v })) applyTheme(); } },
        { key: "anim", label: "set_anim", desc: "set_anim_d", type: "toggle", get: () => uiPref("android_anim", true), set: async (v) => { if (await setUiPref("android_anim", v)) applyAnim(); } },
        { key: "clip", label: "set_clip", desc: "set_clip_d", type: "toggle", get: () => uiPref("android_clip", true), set: (v) => setUiPref("android_clip", v) },
        { key: "confirm_del", label: "set_confirm_del", type: "toggle", get: () => uiPref("android_confirm_delete", true), set: (v) => setUiPref("android_confirm_delete", v) },
        { key: "keep_on", label: "set_keep_on", desc: "set_keep_on_d", type: "toggle", get: () => uiPref("android_keep_on", false), set: async (v) => { if (await setUiPref("android_keep_on", v)) phone.setKeepOn(v); } },
      ],
    },
    downloads: {
      icon: "bolt", rows: () => [
        { key: "profile", label: "set_profile", desc: "set_profile_d", type: "choice", options: [...Object.keys(PROFILES).map((p) => [p, t("profile_" + p)]), ["custom", t("profile_custom")]], get: () => profileNow(), set: (v) => (PROFILES[v] ? saveSettings(PROFILES[v]) : null) },
        { key: "connections", label: "set_connections", desc: "set_connections_d", type: "choice", options: connChoices, get: () => state.settings.connections, set: (v) => saveSettings({ connections: v }) },
        { key: "max_concurrent", label: "set_parallel", type: "choice", options: parallelChoices, get: () => state.settings.max_concurrent, set: (v) => saveSettings({ max_concurrent: v }) },
        { key: "dynamic_split", label: "set_split", desc: "set_split_d", type: "toggle", get: () => state.settings.dynamic_split !== false, set: (v) => saveSettings({ dynamic_split: v }) },
        { key: "chunk_kb", label: "set_chunk", desc: "set_chunk_d", type: "choice", options: chunkChoices(), get: () => state.settings.chunk_kb || 0, set: (v) => saveSettings({ chunk_kb: v }) },
        { key: "speed_limit_kbps", label: "set_limit", type: "choice", options: limitChoices(), get: () => state.settings.speed_limit_kbps, set: (v) => saveSettings({ speed_limit_kbps: v }) },
        { key: "limit_custom", label: "set_limit_custom", type: "text", ph: "1500", get: () => (state.settings.speed_limit_kbps ? String(state.settings.speed_limit_kbps) : ""), set: (v) => saveSettings({ speed_limit_kbps: Math.min(10_000_000, Math.max(0, parseInt(v, 10) || 0)) }) },
        { key: "max_retries", label: "set_retries", type: "choice", options: retryChoices, get: () => state.settings.max_retries, set: (v) => saveSettings({ max_retries: v }) },
        { key: "awake", label: "set_awake", desc: "set_awake_d", type: "toggle", get: () => uiPref("android_keep_awake", true), set: async (v) => { if (await setUiPref("android_keep_awake", v)) phone.setKeepAwake(v); } },
        { key: "wifi", label: "set_wifi", desc: "set_wifi_d", type: "toggle", get: () => uiPref("android_wifi_only", false), set: async (v) => { if (await setUiPref("android_wifi_only", v)) phone.setWifiOnly(v); } },
      ],
    },
    network: {
      icon: "globe", extra: () => proxyCredPage(), rows: () => [
        { key: "connect_timeout_secs", label: "set_connect_to", type: "choice", options: secChoices([10, 15, 30, 60]), get: () => state.settings.connect_timeout_secs, set: (v) => saveSettings({ connect_timeout_secs: v }) },
        { key: "read_timeout_secs", label: "set_read_to", type: "choice", options: secChoices([15, 30, 60, 120]), get: () => state.settings.read_timeout_secs, set: (v) => saveSettings({ read_timeout_secs: v }) },
        { key: "proxy", label: "set_proxy", desc: "set_proxy_d", type: "text", ph: "http://host:port", get: () => state.settings.proxy || "", set: (v) => saveSettings({ proxy: v.trim() }) },
        { key: "user_agent", label: "set_ua", desc: "set_ua_d", type: "text", ph: "Mozilla/5.0 …", get: () => state.settings.user_agent || "", set: (v) => saveSettings({ user_agent: v.trim() }) },
      ],
    },
    multi: { icon: "net", rows: () => multiRows(), extra: () => multiExtra() },
    ai: { icon: "sparkle", custom: () => aiPage(), rows: () => aiRows() },
    sched: { icon: "clock", custom: () => schedPage() },
    storage: {
      icon: "folder", extra: () => storagePage(), rows: () => [
        { key: "save_mode", label: "set_save_mode", desc: "set_save_mode_d", type: "choice", options: [["single", t("save_single")], ["type", t("save_type")]], get: () => saveMode(), set: async (v) => { if (await setUiPref("android_save_mode", v)) pushSaveConfig(); } },
        { key: "base", label: "set_base", desc: "set_base_d", type: "text", ph: "Nova download manager", get: () => saveBase(), set: async (v) => { const c = v.replace(/[\\:*?"<>|]/g, "_").split("/").map((x) => x.trim()).filter((x) => x && x !== "." && x !== "..").slice(0, 3).join("/"); if (await setUiPref("android_base", c || "Nova download manager")) pushSaveConfig(); } },
      ],
    },
    notifications: {
      icon: "bell", extra: () => notificationsPage(), rows: () => [
        { key: "notify_done", label: "set_notify_done", desc: "set_notify_done_d", type: "toggle", get: () => uiPref("android_notify_done", true), set: async (v) => { if (await setUiPref("android_notify_done", v)) phone.setNotifyDone(v); } },
      ],
    },
    about: { icon: "info", custom: () => aboutPage() },
  };
  const SET_MENU = [
    ["general", "set_general", "set_general_d"], ["downloads", "set_downloads", "set_downloads_d"], ["multi", "set_multi", "set_multi_d"], ["ai", "set_ai", "set_ai_d"], ["sched", "set_sched", "set_sched_d"], ["network", "set_network", "set_network_d"],
    ["storage", "set_storage", "set_storage_d"], ["notifications", "set_notifications", "set_notifications_d"], ["about", "set_about", "set_about_d"],
  ];

  /* ---- several networks for one file (optional, off by default) ---- */
  const NETS = ["wifi", "mobile", "ethernet"];
  const multiCfg = () => ({ on: false, all: false, allow: ["wifi", "ethernet", "mobile"], mobile: false, priority: {}, connections: 16, capMb: 1024, auto: true, ...(uiPref("android_multi", {}) || {}) });
  async function setMultiCfg(patch) {
    const next = { ...multiCfg(), ...patch };
    if (await setUiPref("android_multi", next)) phone.setMulti(next);
  }
  const netName = (id) => t("net_" + id);
  const perSec = (bytes) => `${fmtBytes(bytes)}${isFa() ? "/ث" : "/s"}`;
  function multiRows() {
    const c = multiCfg();
    const rows = [{ key: "multi_on", label: "multi_on", desc: "multi_on_d", type: "toggle", get: () => multiCfg().on, set: (v) => setMultiCfg({ on: v }) }];
    if (!c.on) return rows;
    const toggle = (key, label, desc, get, set) => ({ key, label, desc, type: "toggle", get, set });
    const allow = (id) => toggle("allow_" + id, "net_" + id, "", () => multiCfg().allow.includes(id), (v) => setMultiCfg({ allow: v ? [...new Set([...multiCfg().allow, id])] : multiCfg().allow.filter((x) => x !== id) }));
    rows.push(
      toggle("multi_all", "multi_all", "multi_all_d", () => multiCfg().all, (v) => setMultiCfg({ all: v })),
      allow("wifi"), allow("ethernet"),
      toggle("multi_mobile", "multi_mobile", "multi_mobile_d", () => multiCfg().mobile, (v) => setMultiCfg({ mobile: v, ...(v ? { allow: [...new Set([...multiCfg().allow, "mobile"])] } : {}) })),
    );
    if (c.mobile) rows.push({ key: "multi_cap", label: "multi_cap", desc: "multi_cap_d", type: "choice", options: [[100, 100], [500, 500], [1024, 1024], [5120, 5120], [10240, 10240], [0, 0]].map(([v]) => [v, v ? fmtBytes(v * 1048576) : t("unlimited_data")]), get: () => multiCfg().capMb, set: (v) => setMultiCfg({ capMb: v }) });
    for (const id of NETS) {
      if (id === "mobile" ? !c.mobile : !c.allow.includes(id)) continue;
      rows.push({ key: "prio_" + id, label: "prio_" + id, type: "choice", options: [[1, t("prio_low")], [2, t("prio_normal")], [3, t("prio_high")]], get: () => (multiCfg().priority || {})[id] || 2, set: (v) => setMultiCfg({ priority: { ...multiCfg().priority, [id]: v } }) });
    }
    rows.push(
      { key: "multi_conn", label: "multi_conn", type: "choice", options: [2, 4, 8, 16, 32].map((n) => [n, num(n, 0)]), get: () => multiCfg().connections, set: (v) => setMultiCfg({ connections: v }) },
      toggle("multi_auto", "multi_auto", "multi_auto_d", () => multiCfg().auto, (v) => setMultiCfg({ auto: v })),
    );
    return rows;
  }
  function multiExtra() {
    const notes = [state.settings.proxy ? t("multi_proxy") : "", t("multi_note")].filter(Boolean);
    return `${multiCfg().on ? `<div id="mn-dash" class="mn-dash"></div>` : ""}${notes.map((n) => `<p class="note dim">${esc(n)}</p>`).join("")}`;
  }

  /** One download's routes: speed, volume and state of each, and which network delivered which part. */
  function routesHtml(task, st) {
    const routes = (st && st.routes) || [];
    if (!routes.length) return `<p class="note dim">${esc(t("multi_waiting"))}</p>`;
    const speed = routes.reduce((a, r) => a + (r.speed || 0), 0);
    const conns = routes.reduce((a, r) => a + (r.connections || 0), 0);
    const left = task.total && speed ? Math.round((task.total - task.downloaded) / speed) : 0;
    const eta = left ? `${num(Math.floor(left / 60), 0)}:${String(left % 60).padStart(2, "0")}` : "—";
    const head = task.status === "downloading"
      ? `<div class="mn-total"><b>${esc(perSec(speed))}</b><span>${esc(num(Math.round((task.progress || 0) * 100), 0))}%</span><span>${esc(t("multi_eta"))} <i dir="ltr">${esc(eta)}</i></span><span>${esc(t("multi_conns", { n: num(conns, 0) }))}</span></div>` : "";
    const list = routes.map((r) => `<div class="mn-route n-${esc(r.id)}"><i class="mn-dot"></i><div class="r-main"><b>${esc(netName(r.id))}</b>
      <span>${esc(t("rs_" + (r.state || "idle")))}${r.latency_ms != null ? ` · ${esc(num(r.latency_ms, 0))} ${esc(t("u_ms"))}` : ""}${r.connections ? ` · ${esc(t("multi_conns", { n: num(r.connections, 0) }))}` : ""}</span>
      ${r.error && r.state !== "active" ? `<span class="bad" dir="auto">${esc(String(r.error).slice(0, 120))}</span>` : ""}</div>
      <div class="mn-fig"><b>${r.speed ? esc(perSec(r.speed)) : "—"}</b><span>${esc(fmtBytes(r.bytes || 0))}</span></div></div>`).join("");
    const cells = (st.cells || []).map((c) => { const r = routes[c.route - 1]; return `<i class="${r ? "n-" + esc(r.id) : "n-old"}" style="opacity:${c.percent ? 0.35 + 0.65 * c.percent / 100 : 0.08}"></i>`; }).join("");
    const sha = st.sha256 ? `<p class="note dim">SHA-256</p><p class="mn-sha" dir="ltr">${esc(st.sha256)}</p>` : "";
    return `${head}${list}${cells ? `<div class="mn-cells" dir="ltr">${cells}</div>` : ""}${sha}`;
  }
  const statusOfTask = (id) => invoke("multi_status", { id }).catch(() => null);
  let multiTimer = 0, multiBusy = false;
  async function pollMulti() {
    const dash = $("#mn-dash"), det = $("#det-multi");
    const shownDash = dash && state.tab === "settings";
    if (!shownDash && !det) { clearInterval(multiTimer); multiTimer = 0; phone.watchNetworks(false); return; }
    if (multiBusy) return;
    multiBusy = true;
    try {
      if (det) {
        const task = state.tasks.get(state.detailsId);
        const st = task && (await statusOfTask(task.id));
        if (st && det.isConnected) {
          $("#det-multi-sw").setAttribute("aria-checked", String(!!st.on));
          $("#det-multi-body", det).innerHTML = st.on || (st.routes || []).length ? routesHtml(task, st) : "";
        }
      }
      if (shownDash) {
        const info = phone.multiInfo() || {};
        const nets = (info.networks || []).map((n) => `<i class="n-${esc(n)}">${esc(netName(n))}</i>`).join("") || `<i>${esc(t("multi_none"))}</i>`;
        const running = [...state.tasks.values()].filter((x) => x.status === "downloading" && x.job && x.job.type === "file").slice(0, 5);
        const blocks = [];
        for (const task of running) {
          const st = await statusOfTask(task.id);
          if (st && st.on) blocks.push(`<div class="mn-task"><h4 dir="auto">${esc(task.title)}</h4>${routesHtml(task, st)}</div>`);
        }
        if (dash.isConnected) dash.innerHTML = `<div class="mn-nets"><span>${esc(t("multi_networks"))}</span>${nets}</div>
          ${info.vpn ? `<p class="note">${esc(t("multi_vpn"))}</p>` : ""}
          ${info.locked ? `<div class="sc-warn"><span>${esc(t("multi_locked"))}</span><button type="button" class="btn sm" id="mn-unlock">${esc(t("multi_unlock"))}</button></div>` : ""}
          ${multiCfg().mobile ? `<p class="note dim">${esc(t("multi_month", { n: fmtBytes(info.monthMobile || 0) }))}</p>` : ""}
          ${blocks.join("") || `<p class="note dim">${esc(t("multi_idle"))}</p>`}`;
      }
    } finally { multiBusy = false; }
  }
  function startMultiPolling() {
    phone.watchNetworks(true);
    if (!multiTimer) multiTimer = setInterval(pollMulti, 1000);
    pollMulti();
  }
  /** The choice takes effect when the download starts: a running one is restarted (nothing is lost). */
  async function setTaskMulti(id, on) {
    try {
      await invoke("set_task_multi", { id, on });
      const task = state.tasks.get(id);
      if (task && task.status === "downloading") {
        await invoke("pause_task", { id });
        for (let i = 0; i < 40 && state.tasks.get(id)?.status !== "paused"; i++) await new Promise((r) => setTimeout(r, 100));
        await invoke("resume_task", { id });
      }
    } catch (e) { toast(errText(e), true); }
    pollMulti();
  }

  /* ---- schedules: start/stop times, days, speed limit and what happens at the end---- */
  const DAYS = [6, 0, 1, 2, 3, 4, 5];   // Saturday first
  const dayNames = () => (isFa() ? ["ش", "ی", "د", "س", "چ", "پ", "ج"] : ["Sat", "Sun", "Mon", "Tue", "Wed", "Thu", "Fri"]);
  const schedules = () => uiPref("android_schedules", []) || [];
  async function saveSchedules(list) {
    if (await setUiPref("android_schedules", list)) phone.setSchedule(list);
  }
  const minutesOf = (hhmm) => { const [h, m] = String(hhmm || "0:0").split(":").map(Number); return (h || 0) * 60 + (m || 0); };
  const everyDay = (sc) => !(sc.days || []).length || sc.days.length === 7;
  /** When this schedule starts next (mirrors Scheduler.kt), or null. */
  function nextStart(sc, now = new Date()) {
    if (!sc.on) return null;
    const at = minutesOf(sc.start);
    if (sc.mode === "once") {
      const [y, m, d] = String(sc.date || "").split("-").map(Number);
      const when = new Date(y, m - 1, d, Math.floor(at / 60), at % 60);
      return y && when > now ? when : null;
    }
    for (let i = 0; i <= 7; i++) {
      const when = new Date(now.getFullYear(), now.getMonth(), now.getDate() + i, Math.floor(at / 60), at % 60);
      if (when > now && (everyDay(sc) || sc.days.includes(when.getDay()))) return when;
    }
    return null;
  }
  function untilText(when) {
    if (!when) return t("sched_inactive");
    const mins = Math.max(1, Math.round((when - Date.now()) / 60000));
    const [d, h, m] = [Math.floor(mins / 1440), Math.floor((mins % 1440) / 60), mins % 60];
    const parts = [d && t("u_days", { n: num(d, 0) }), h && t("u_hours", { n: num(h, 0) }), !d && m && t("u_mins", { n: num(m, 0) })].filter(Boolean);
    return t("sched_in", { t: parts.join(isFa() ? " و " : " ") });
  }
  const rate = (kb) => `${fmtBytes(kb * 1024)}${isFa() ? "/ث" : "/s"}`;
  const schedDays = (sc) => {
    if (sc.mode === "once") return sc.date || "";
    if (everyDay(sc)) return t("sched_every_day");
    const names = dayNames();
    return DAYS.filter((d) => sc.days.includes(d)).map((d) => names[DAYS.indexOf(d)]).join(" ");
  };
  const schedChips = (sc) => [
    schedDays(sc),
    (sc.tasks || []).length ? t("sched_n_tasks", { n: num(sc.tasks.length, 0) }) : t("sched_all_tasks"),
    sc.limit ? rate(sc.limit) : "", sc.connections ? t("sched_conn_chip", { n: num(sc.connections, 0) }) : "",
    sc.wifi ? "Wi‑Fi" : "", sc.after === "exit" ? t("after_exit") : "",
  ].filter(Boolean);
  function schedPage() {
    const list = schedules();
    const cards = list.map((sc) => `<div class="sc-card${sc.on ? "" : " off"}">
      <button type="button" class="sc-main" data-sid="${esc(sc.id)}"><span class="sc-name">${esc(sc.name || t("sched_default"))}</span>
        <span class="sc-time" dir="ltr">${esc(sc.start)}${sc.stopOn ? ` → ${esc(sc.stop)}` : ""}</span>
        <span class="sc-chips">${schedChips(sc).map((c) => `<i>${esc(c)}</i>`).join("")}</span></button>
      <div class="sc-foot"><span class="sc-next">${esc(untilText(nextStart(sc)))}</span>
        <button type="button" class="btn sm" data-run="${esc(sc.id)}">${icon("playf")}<span>${esc(t("sched_run"))}</span></button>
        <button type="button" class="sw" data-toggle="${esc(sc.id)}" role="switch" aria-checked="${!!sc.on}"><span class="switch"><i></i></span></button></div></div>`).join("");
    const warn = phone.exactAlarms() ? "" : `<div class="sc-warn"><span>${esc(t("sched_exact"))}</span><button type="button" class="btn sm primary" id="sched-exact">${esc(t("sched_allow"))}</button></div>`;
    return `${warn}${cards || `<p class="note">${esc(t("sched_empty"))}</p>`}
      <div class="s-actions">${list.length < 8 ? `${btn("sched-night", "ghost", t("sched_night"), "moon")}${btn("sched-add", "primary", t("sched_new"), "plus")}` : ""}</div><p class="note dim">${esc(t("sched_note"))}</p>`;
  }
  async function toggleSchedule(id) {
    await saveSchedules(schedules().map((x) => (x.id === id ? { ...x, on: !x.on } : x)));
    renderSettings();
  }
  function openSchedule(existing, preset = {}) {
    const today = new Date(Date.now() - new Date().getTimezoneOffset() * 60000).toISOString().slice(0, 10);
    const sc = { id: Date.now().toString(36), name: "", on: true, mode: "repeat", date: today, start: "23:00", stopOn: false, stop: "07:00", days: [], tasks: [], limit: 0, parallel: 0, connections: 0, wifi: false, retry: true, after: "none", ...preset, ...(existing || {}) };
    const names = dayNames();
    const keepOr = (values, fmt) => [[0, t("sched_keep")], ...values.map((v) => [v, fmt(v)])];
    const seg = (id, options, cur, cls = "wrap") => `<div class="seg ${cls}" id="${id}">${options.map(([v, l]) => `<button type="button" data-v="${v}" aria-pressed="${String(v) === String(cur)}">${esc(l)}</button>`).join("")}</div>`;
    const sw = (id, label, on) => `<div class="sc-line"><b>${esc(label)}</b><button type="button" class="sw" id="${id}" role="switch" aria-checked="${!!on}"><span class="switch"><i></i></span></button></div>`;
    const open = [...state.tasks.values()].filter((x) => x.status !== "done").slice(0, 200);
    const chosen = new Set((sc.tasks || []).filter((id) => open.some((x) => x.id === id)));
    const rec = openSheet(`<h3 class="s-title">${icon("clock")} ${esc(t(existing ? "sched_edit" : "sched_new"))}</h3>
      <div class="field"><input id="sc-name" type="text" maxlength="40" placeholder="${esc(t("sched_default"))}" value="${esc(sc.name)}"></div>
      ${seg("sc-mode", [["repeat", t("sched_weekly")], ["once", t("sched_once")]], sc.mode, "")}
      <div class="sc-line"><b>${esc(t("sched_start_at"))}</b><input type="time" id="sc-start" value="${esc(sc.start)}" dir="ltr"></div>
      <div class="sc-line"><b>${esc(t("sched_stop_at"))}</b><input type="time" id="sc-stop" value="${esc(sc.stop)}" dir="ltr"><button type="button" class="sw" id="sc-stopon" role="switch" aria-checked="${sc.stopOn}"><span class="switch"><i></i></span></button></div>
      <div id="sc-once" class="sc-line"><b>${esc(t("sched_date"))}</b><input type="date" id="sc-date" value="${esc(sc.date || today)}" min="${today}" dir="ltr"></div>
      <div id="sc-week"><label class="lbl">${esc(t("sched_days"))}</label>
        <div class="seg wrap" id="sc-days">${DAYS.map((d, i) => `<button type="button" data-d="${d}" aria-pressed="${!(sc.days || []).length || sc.days.includes(d)}">${esc(names[i])}</button>`).join("")}</div></div>
      <label class="lbl">${esc(t("sched_which"))}</label>
      ${seg("sc-which", [["all", t("sched_all_tasks")], ["some", t("sched_some_tasks")]], chosen.size ? "some" : "all", "")}
      <div id="sc-tasks" class="sc-tasks">${open.length ? open.map((x) => `<label class="chk"><input type="checkbox" value="${esc(x.id)}" ${chosen.has(x.id) ? "checked" : ""}><span dir="auto">${esc(x.title)}</span></label>`).join("") : `<p class="note">${esc(t("empty_queue"))}</p>`}</div>
      <label class="lbl">${esc(t("sched_limit"))}</label>
      ${seg("sc-limit", keepOr([256, 512, 1024, 2048, 5120, 10240], rate), sc.limit || 0)}
      <label class="lbl">${esc(t("set_parallel"))}</label>
      ${seg("sc-parallel", keepOr([1, 2, 3, 5, 8], (n) => num(n, 0)), sc.parallel || 0)}
      <label class="lbl">${esc(t("set_connections"))}</label>
      ${seg("sc-conn", keepOr([4, 8, 16, 24, 32], (n) => num(n, 0)), sc.connections || 0)}
      ${sw("sc-wifi", t("set_wifi"), sc.wifi)}
      ${sw("sc-retry", t("sched_retry"), sc.retry !== false)}
      <label class="lbl">${esc(t("sched_after"))}</label>
      ${seg("sc-after", [["none", t("after_none")], ["exit", t("after_exit")]], sc.after || "none", "")}
      <p class="s-msg bad" id="sc-err" hidden></p>
      <div class="s-actions">${existing ? btn("sc-del", "danger", t("sched_delete"), "trash") : ""}${btn("sc-cancel", "ghost", t("cancel"))}${btn("sc-save", "primary", t("save"), "check")}</div>`, { cls: "tall" });
    const b = rec.body;
    const isOn = (id) => $("#" + id, b).getAttribute("aria-checked") === "true";
    const value = (id) => $(`#${id} [aria-pressed=true]`, b).dataset.v;
    const show = () => {
      const once = value("sc-mode") === "once";
      $("#sc-once", b).hidden = !once; $("#sc-week", b).hidden = once;
      $("#sc-tasks", b).hidden = value("sc-which") !== "some";
    };
    for (const id of ["sc-stopon", "sc-wifi", "sc-retry"]) $("#" + id, b).onclick = (e) => e.currentTarget.setAttribute("aria-checked", String(!isOn(id)));
    $("#sc-days", b).onclick = (e) => { const x = e.target.closest("button"); if (x) x.setAttribute("aria-pressed", String(x.getAttribute("aria-pressed") !== "true")); };
    for (const id of ["sc-mode", "sc-which", "sc-limit", "sc-parallel", "sc-conn", "sc-after"]) $("#" + id, b).onclick = (e) => { const x = e.target.closest("button"); if (x) { $$("button", $("#" + id, b)).forEach((y) => y.setAttribute("aria-pressed", String(y === x))); show(); } };
    show();
    $("#sc-cancel", b).onclick = () => rec.close();
    const del = $("#sc-del", b);
    if (del) del.onclick = async () => { rec.close(); await saveSchedules(schedules().filter((x) => x.id !== sc.id)); renderSettings(); };
    $("#sc-save", b).onclick = async () => {
      const pressed = $$("#sc-days button", b).filter((x) => x.getAttribute("aria-pressed") === "true").map((x) => Number(x.dataset.d));
      const tasks = value("sc-which") === "some" ? $$("#sc-tasks input", b).filter((x) => x.checked).map((x) => x.value) : [];
      const next = {
        id: sc.id, name: $("#sc-name", b).value.trim(), on: existing ? sc.on : true, mode: value("sc-mode"), date: $("#sc-date", b).value,
        start: $("#sc-start", b).value || "23:00", stopOn: isOn("sc-stopon"), stop: $("#sc-stop", b).value || "07:00",
        days: pressed.length === 7 ? [] : pressed, tasks, limit: Number(value("sc-limit")) || 0, parallel: Number(value("sc-parallel")) || 0,
        connections: Number(value("sc-conn")) || 0, wifi: isOn("sc-wifi"), retry: isOn("sc-retry"), after: value("sc-after"),
      };
      const problem = next.mode === "repeat" && !pressed.length ? "sched_err_days"
        : value("sc-which") === "some" && !tasks.length ? "sched_err_tasks"
        : next.stopOn && next.stop === next.start ? "sched_err_stop"
        : next.mode === "once" && !nextStart({ ...next, on: true }) ? "sched_err_past" : "";
      if (problem) { const err = $("#sc-err", b); err.hidden = false; err.textContent = t(problem); return; }
      const list = schedules();
      rec.close();
      await saveSchedules(list.some((x) => x.id === sc.id) ? list.map((x) => (x.id === sc.id ? next : x)) : [...list, next]);
      renderSettings();
    };
  }

  function storagePage() {
    return `<p class="note">${esc(t("storage_text"))}</p>
      <dl class="kv"><dt>${esc(t("storage_final"))}</dt><dd class="ltr">${esc(folderLabel(""))}</dd><dt>${esc(t("storage_temp"))}</dt><dd>${esc(t("storage_temp_v"))}</dd></dl>
      <p class="note dim">${esc(t("storage_perm"))}</p>
      <div class="s-actions">${btn("open-dl", "ghost", t("open_downloads"), "folder")}</div>`;
  }
  function notificationsPage() {
    const on = phone.notificationsAllowed();
    return `<p class="note">${esc(t("notif_panel"))}</p>
      <div class="row static"><div class="r-main"><b>${esc(t("notif_state"))}</b></div><span class="pill ${on ? "ok" : "off"}">${esc(t(on ? "notif_on" : "notif_off"))}</span></div>
      <div class="s-actions">${btn("notif-act", on ? "ghost" : "primary", t(on ? "notif_open_settings" : "notif_allow"), "bell")}</div>`;
  }
  /** Whether a proxy password is stored; its value never reaches the page. */
  function proxyCredPage() {
    const st = state.settings && state.settings.proxy_credentials;
    if (st === "saved") return `<div class="row static"><div class="r-main"><b>${esc(t("proxy_cred"))}</b></div><span class="pill ok">${esc(t("proxy_cred_saved"))}</span></div><div class="s-actions">${btn("proxy-cred-clear", "ghost", t("proxy_cred_remove"))}</div>`;
    if (st === "needs_reentry") return `<p class="note">${esc(t("proxy_cred_reenter"))}</p>`;
    return "";
  }
  function aboutPage() {
    const v = phone.version();
    const update = state.update || { status: "idle", versionCode: 0, sizeBytes: 0 };
    const statusKey = update.status === "checking" ? "update_checking" :
      update.status === "current" ? "update_current" :
      update.status === "available" ? "update_available_about" :
      update.status === "error" ? "update_failed" : "update_idle";
    const statusText = statusKey === "update_available_about"
      ? t(statusKey, { version: num(update.versionCode, 0), size: update.sizeBytes ? fmtBytes(update.sizeBytes) : "" })
      : t(statusKey);
    return `<div class="about-mark"><svg viewBox="92 68 852 852"><use href="#i-brand"/></svg></div>
      <p class="note">${esc(t("about_text"))}</p>
      <dl class="kv"><dt>${esc(t("about_version"))}</dt><dd class="ltr">${esc(v || "—")}</dd></dl>
      <p class="note dim" id="about-update-status" aria-live="polite">${esc(statusText)}</p>
      <div class="s-actions">
        ${btn("about-update-check", "ghost", t(update.status === "checking" ? "update_checking" : "update_check"), "retry")}
        ${update.status === "available" ? btn("about-update-download", "primary", t("update_download"), "download") : ""}
      </div>`;
  }

  function rowHtml(r) {
    const v = r.get();
    const shown = r.type === "choice" ? ((r.options.find(([k]) => k === v) || [])[1] ?? String(v ?? "")) : r.type === "text" ? (v ? v : t("none")) : "";
    return `<button type="button" class="row" data-k="${r.key}" ${r.type === "toggle" ? `role="switch" aria-checked="${!!v}"` : ""}>
      <div class="r-main"><b>${esc(t(r.label))}</b>${r.desc ? `<span>${esc(t(r.desc))}</span>` : ""}</div>
      ${r.type === "toggle" ? `<span class="switch"><i></i></span>` : `<span class="r-val ${r.type === "text" ? "ltr" : ""}">${esc(shown)}</span>${icon("back", "chev")}`}</button>`;
  }

  function renderSettings() {
    if (!state.settings) return;
    const box = $("#settings");
    if (!state.sub) {
      box.innerHTML = `<div class="menu-list">${SET_MENU.map(([id, label, desc]) => `<button type="button" class="row big" data-page="${id}"><span class="r-ico">${icon(SET_PAGES[id].icon)}</span><div class="r-main"><b>${esc(t(label))}</b><span>${esc(t(desc))}</span></div>${icon("back", "chev")}</button>`).join("")}</div>`;
      return;
    }
    const page = SET_PAGES[state.sub];
    const label = SET_MENU.find(([id]) => id === state.sub)[1];
    box.innerHTML = `<div class="sub-head"><button type="button" class="round" id="set-back" aria-label="${esc(t("back"))}">${icon("back", "flip")}</button><h2>${esc(t(label))}</h2></div>
      <div class="rows">${page.custom ? page.custom() : page.rows().map(rowHtml).join("")}${page.extra ? page.extra() : ""}</div>`;
    if (state.sub === "ai") bindAi(box);
    if (state.sub === "multi" && multiCfg().on) startMultiPolling();
    const updateCheck = $("#about-update-check", box);
    if (updateCheck) updateCheck.disabled = state.update.status === "checking";
    const od = $("#open-dl", box);
    if (od) od.onclick = () => { if (!phone.openDownloads()) toast(t("open_failed"), true); };
    const pc = $("#proxy-cred-clear", box);
    if (pc) pc.onclick = async () => { try { state.settings = await invoke("clear_proxy_credentials"); } catch (e) { toast(errText(e), true); } renderSettings(); };
    const a = $("#notif-act", box);
    if (a) a.onclick = () => { if (phone.notificationsAllowed()) phone.openNotificationSettings(); else phone.requestNotifications(); setTimeout(renderSettings, 1500); };
  }

  $("#settings").addEventListener("click", (e) => {
    if (e.target.closest("#about-update-check")) { requestUpdateCheck(true); return; }
    if (e.target.closest("#about-update-download")) { downloadLatestUpdate(); return; }
    const page = e.target.closest("[data-page]");
    if (page) { state.sub = page.dataset.page; renderSettings(); $("#pane-settings").scrollTop = 0; return; }
    if (e.target.closest("#set-back")) { state.sub = null; renderSettings(); return; }
    const run = e.target.closest("[data-run]");
    if (run) { toast(t(phone.runSchedule(run.dataset.run) ? "sched_started" : "err_generic")); return; }
    const toggle = e.target.closest("[data-toggle]");
    if (toggle) return toggleSchedule(toggle.dataset.toggle);
    if (e.target.closest("#sched-night")) return openSchedule(null, { name: t("sched_night"), start: "02:00", stopOn: true, stop: "08:00", wifi: true, connections: 16 });
    if (e.target.closest("#mn-unlock")) { phone.continueWithoutVpn(); return; }
    if (e.target.closest("#sched-exact")) { phone.requestExactAlarms(); return; }
    const sid = e.target.closest("[data-sid]");
    if (sid) return openSchedule(schedules().find((x) => x.id === sid.dataset.sid));
    if (e.target.closest("#sched-add")) return openSchedule(null);
    const rowEl = e.target.closest(".row[data-k]");
    if (!rowEl || !state.sub) return;
    const r = SET_PAGES[state.sub].rows().find((x) => x.key === rowEl.dataset.k);
    if (!r) return;
    if (r.type === "toggle") { Promise.resolve(r.set(!r.get())).then(renderSettings); return; }
    if (r.type === "choice") return openChoice(r);
    if (r.type === "text") return openText(r);
  });

  function openChoice(r) {
    const cur = r.get();
    const rec = openSheet(`<h3 class="s-title">${esc(t(r.label))}</h3><div class="opt-list">${r.options.map(([v, label]) => `<button type="button" class="opt" data-v="${esc(v)}" aria-checked="${String(v) === String(cur)}">${icon("check", "tick")}<span>${esc(label)}</span></button>`).join("")}</div>`);
    rec.body.onclick = async (e) => {
      const b = e.target.closest("[data-v]");
      if (!b) return;
      const opt = r.options.find(([v]) => String(v) === b.dataset.v);
      rec.close();
      await r.set(opt[0]);
      renderSettings();
    };
  }
  function openText(r) {
    const rec = openSheet(`<h3 class="s-title">${esc(t(r.label))}</h3>${r.desc ? `<p class="s-sub">${esc(t(r.desc))}</p>` : ""}
      <div class="field"><input id="txt" type="text" dir="ltr" autocomplete="off" autocapitalize="off" spellcheck="false" placeholder="${esc(r.ph || "")}" value="${esc(r.get())}"></div>
      <div class="s-actions">${btn("txt-cancel", "ghost", t("cancel"))}${btn("txt-ok", "primary", t("save"), "check")}</div>`);
    $("#txt-cancel", rec.body).onclick = () => rec.close();
    $("#txt-ok", rec.body).onclick = async () => { const v = $("#txt", rec.body).value; rec.close(); await r.set(v); renderSettings(); };
  }

  /* ---------------- language, theme, motion ---------------- */

  const darkQuery = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : { matches: false, addEventListener() {} };
  /** "System" asks the phone itself (the WebView does not always report it), then falls back to the media query. */
  const phoneIsDark = () => { const d = phone.isDark(); return d === null || d === undefined ? darkQuery.matches : d; };
  function applyTheme() {
    const pref = (state.settings && state.settings.theme) || "system";
    root.dataset.theme = pref === "system" ? (phoneIsDark() ? "dark" : "light") : pref;
    phone.setBars(root.dataset.theme === "dark");
  }
  function applyAnim() { root.dataset.anim = uiPref("android_anim", true) ? "1" : "0"; }

  function applyStaticText() {
    root.lang = state.lang;
    root.dir = state.lang === "fa" ? "rtl" : "ltr";
    $$("[data-i18n]").forEach((el) => (el.textContent = t(el.dataset.i18n)));
    $$("[data-placeholder]").forEach((el) => el.setAttribute("placeholder", t(el.dataset.placeholder)));
    $$("[data-label]").forEach((el) => { el.setAttribute("aria-label", t(el.dataset.label)); el.title = t(el.dataset.label); });
  }
  async function setLanguage(lang) {
    if (!(await saveSettings({ language: lang }))) return;
    state.lang = lang;
    applyStaticText();
    cards.forEach((el) => { el._v = {}; });   // texts and digits are rebuilt in the new language
    place(state.tab, false);
    renderSettings(); flushNow();
  }

  /* ---------------- clipboard link capture ---------------- */

  async function clipCheck() {
    if (!state.ready || !uiPref("android_clip", true) || sheets.length) return;
    const text = (phone.clipboard() || "").trim();
    if (!text || text === state.lastClip || !/^https?:\/\/\S+$/i.test(text)) return;
    state.lastClip = text;
    if ([...state.tasks.values()].some((x) => x.source_url === text)) return;
    toast(t("clip_found"), false, { label: t("add"), run: () => openAdd(text) });
  }

  /* ---------------- Back button ---------------- */

  /** Called by the phone's Back button. True means the page used it; false lets the app go to the background. */
  window.novaBack = () => {
    if (closeTopSheet()) return true;
    if (clearSelection()) return true;
    if (!$("#searchbar").hidden) { closeSearch(); return true; }
    if (state.tab === "settings" && state.sub) { state.sub = null; renderSettings(); return true; }
    return false;
  };

  function closeSearch() {
    $("#searchbar").hidden = true; $("#search").value = ""; state.search = ""; scheduleFlush(true); renderHead();
  }


  /* ---------------- Nova AI: optional, Google Gemini, the user's own key ----------------
     Without a key nothing is sent. The key is typed once, checked, and then kept by the phone in its secure store;
     the page never gets it back. Anything the AI proposes to change needs the user's confirmation. */

  const aiHasKey = () => phone.aiHasKey();
  const aiKeyNeedsReentry = () => phone.aiKeyNeedsReentry();
  const aiOn = () => uiPref("android_ai_on", false);
  const aiModel = () => uiPref("android_ai_model", "");
  const aiConnected = () => aiOn() && aiHasKey() && !!aiModel();
  const aiShare = () => uiPref("android_ai_share", false);
  let aiSeq = 0;
  const aiRid = () => `r${Date.now().toString(36)}${++aiSeq}`;
  const aiErr = (status) => t("ai_err_" + status) !== "ai_err_" + status ? t("ai_err_" + status) : t("ai_err_bad_request");
  const aiErrorText = (result) => {
    const status = result && result.status || "bad_request";
    const title = aiErr(status);
    const detail = String(result && result.message || "")
      .replace(/AIza[A-Za-z0-9_-]{16,}/g, "[API key hidden]")
      .replace(/\s+/g, " ")
      .trim()
      .slice(0, 240);
    return detail && !title.includes(detail) ? title + "\n" + detail : title;
  };

  /** One AI call. The API key never enters page storage. */
  async function aiCall(cmd, args, rid = aiRid()) {
    try { return await invoke(cmd, { model: aiModel(), lang: state.lang, request_id: rid, ...args }); }
    catch (e) {
      return {
        ok: false,
        status: e && e.code === "timeout" ? "timeout" : e && e.code === "ai_key_unavailable" ? "key_unavailable" : "network_error",
        message: String(e && (e.message_fa || e.message) || errText(e)),
      };
    }
  }

const aiRequestHistory = (history) => {
  let lastCompletedReply = -1;
  for (let i = 0; i < history.length; i++) {
    const message = history[i];
    if (message && message.role === "model" && !message.err) lastCompletedReply = i;
  }
  const completed = history.slice(0, lastCompletedReply + 1)
    .filter((message) => message && !message.err && (message.role === "user" || message.role === "model"));
  const pending = history.slice(lastCompletedReply + 1)
    .filter((message) => message && !message.err && message.role === "user");
  if (pending.length) completed.push(pending[pending.length - 1]);
  return completed.slice(-20).map(({ role, text }) => ({ role, text }));
};

  const SIG_LEVEL = { high: "bad", warn: "warn", info: "" };
  const sigChips = (list) => (list || []).map((x) => `<span class="chip ${SIG_LEVEL[x.level] || ""}">${esc(t("sig_" + x.code))}</span>`).join("");
  const riskChip = (r) => `<span class="chip ${r === "high" ? "bad" : r === "medium" ? "warn" : "okc"}">${esc(t("ai_risk_" + r))}</span>`;

  /* ---- what the AI may see: the user's list only when allowed; links lose passwords and query strings on the Rust side ---- */
  function aiContext() {
    if (!aiShare()) return undefined;
    const s = state.settings || {};
    return {
      downloads: [...state.tasks.values()].slice(0, 60).map((x) => ({ id: x.id, title: x.title, url: x.source_url, status: x.status, progress: x.progress || 0, downloaded: x.downloaded || 0, total: x.total ?? null, speed: x.speed || 0, error: x.error ? errText(x.error) : null })),
      settings: { connections: s.connections, max_concurrent: s.max_concurrent, speed_limit_kbps: s.speed_limit_kbps, max_retries: s.max_retries },
    };
  }
  const taskInfo = (x) => ({ id: x.id, title: x.title, url: x.source_url, status: x.status, progress: x.progress || 0, downloaded: x.downloaded || 0, total: x.total ?? null, speed: x.speed || 0, error: x.error ? errText(x.error) : null });

  /** A change the AI proposed. It only runs after the user presses Confirm. */
  function confirmAction(a, done = () => {}) {
    const task = a.id ? state.tasks.get(a.id) : null;
    const what = a.kind.startsWith("set_") ? `${t("ai_act_" + a.kind)}: ${a.value}` : `${t("ai_act_" + a.kind)}${task ? `: ${task.title}` : ""}`;
    const rec = openSheet(`<h3 class="s-title">${icon("sparkle")} ${esc(t("ai_action_confirm"))}</h3><p class="s-sub" dir="auto">${esc(a.label)}<br><b>${esc(what)}</b></p>
      <div class="s-actions">${btn("aa-no", "ghost", t("cancel"))}${btn("aa-yes", a.kind === "remove_from_list" ? "danger" : "primary", t("ok"), "check")}</div>`);
    $("#aa-no", rec.body).onclick = () => rec.close();
    $("#aa-yes", rec.body).onclick = async () => {
      rec.close();
      try {
        if (a.kind === "pause" || a.kind === "resume") await invoke(a.kind + "_task", { id: a.id });
        else if (a.kind === "remove_from_list") await invoke("remove_task", { id: a.id, delete_file: false });
        else if (a.kind === "set_speed_limit_kbps") await saveSettings({ speed_limit_kbps: a.value });
        else if (a.kind === "set_connections") await saveSettings({ connections: a.value });
        else if (a.kind === "set_max_concurrent") await saveSettings({ max_concurrent: a.value });
        toast(t("ai_done"));
        done();
      } catch (e) { toast(errText(e), true); }
    };
  }
  const actionButtons = (actions) => (actions || []).map((a, i) => `<button type="button" class="btn ghost ai-act" data-i="${i}">${icon("check")}<span dir="auto">${esc(a.label)}</span></button>`).join("");

  /* ---- chat: five resumable conversations, context-aware follow-ups ---- */
  const CHATS_KEY = "ndm_ai_chats_v1";
  const LEGACY_HIST_KEY = "ndm_ai_history";

  function chatTitle(messages) {
    const first = (messages || []).find((m) => m && m.role === "user" && typeof m.text === "string");
    const title = first ? first.text.replace(/\s+/g, " ").trim() : "";
    return title ? title.slice(0, 44) : t("ai_new_chat");
  }

  function saveChats(chats) {
    try {
      localStorage.setItem(CHATS_KEY, JSON.stringify(chats.slice(0, 5)));
      return true;
    } catch {
      return false;
    }
  }

  function loadChats() {
    try {
      const raw = localStorage.getItem(CHATS_KEY);
      if (raw) {
        const parsed = JSON.parse(raw);
        if (Array.isArray(parsed)) {
          return parsed
            .filter((s) => s && typeof s.id === "string" && Array.isArray(s.messages))
            .map((s) => ({
              id: s.id,
              title: typeof s.title === "string" ? s.title : chatTitle(s.messages),
              updatedAt: Number(s.updatedAt) || 0,
              messages: s.messages.filter((m) => m && (m.role === "user" || m.role === "model") && typeof m.text === "string").slice(-40),
            }))
            .sort((a, b) => b.updatedAt - a.updatedAt)
            .slice(0, 5);
        }
      }
    } catch {
      // Recover from a malformed history value by trying the one-session legacy format below.
    }

    // Migrate the previous single-chat history instead of discarding it.
    try {
      const legacy = JSON.parse(localStorage.getItem(LEGACY_HIST_KEY) || "[]");
      if (Array.isArray(legacy)) {
        const messages = legacy
          .filter((m) => m && (m.role === "user" || m.role === "model") && typeof m.text === "string")
          .slice(-40);
        if (messages.length) {
          const migrated = [{
            id: "migrated-" + Date.now().toString(36),
            title: chatTitle(messages),
            updatedAt: Date.now(),
            messages,
          }];
          if (saveChats(migrated)) localStorage.removeItem(LEGACY_HIST_KEY);
          return migrated;
        }
      }
    } catch {
      // A broken legacy value is ignored; it is never used for API credentials.
    }
    return [];
  }

  function newChatSession() {
    return { id: aiRid(), title: t("ai_new_chat"), updatedAt: Date.now(), messages: [] };
  }

  function persistChatSession(session, messages) {
    session.messages = messages.slice(-40);
    session.updatedAt = Date.now();
    session.title = chatTitle(session.messages);

    const sessions = loadChats().filter((s) => s.id !== session.id);
    if (!session.messages.length) {
      saveChats(sessions.slice(0, 5));
      return;
    }
    sessions.push({
      id: session.id,
      title: session.title,
      updatedAt: session.updatedAt,
      messages: session.messages,
    });
    sessions.sort((a, b) => b.updatedAt - a.updatedAt);
    saveChats(sessions.slice(0, 5));
  }

  function aiChatDate(value) {
    try {
      return new Date(value).toLocaleString(state.lang === "fa" ? "fa-IR" : "en-US", {
        month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
      });
    } catch {
      return "";
    }
  }

  function openAiHistory(onSelect) {
    const sessions = loadChats().sort((a, b) => b.updatedAt - a.updatedAt).slice(0, 5);
    const rec = openSheet(`<h3 class="s-title">${icon("history")} ${esc(t("ai_history"))}</h3>
      <p class="s-sub">${esc(t("ai_history_resume"))}</p>
      ${sessions.length ? `<div class="ai-history-list">${sessions.map((s) => {
        const last = s.messages[s.messages.length - 1];
        const preview = last ? String(last.text || "").replace(/\s+/g, " ").slice(0, 100) : "";
        return `<button type="button" class="ai-history-item" data-chat-id="${esc(s.id)}">
          <span class="ai-history-top"><b class="ai-history-title" dir="auto">${esc(s.title || t("ai_new_chat"))}</b><span class="ai-history-date ltr">${esc(aiChatDate(s.updatedAt))}</span></span>
          <span class="ai-history-preview" dir="auto">${esc(preview)}</span>
        </button>`;
      }).join("")}</div>` : `<p class="note">${esc(t("ai_history_empty"))}</p>`}
      <div class="s-actions"><button type="button" class="btn ghost" id="ai-history-close">${esc(t("close"))}</button></div>`, { cls: "tall" });
    $("#ai-history-close", rec.body).onclick = () => rec.close();
    rec.body.addEventListener("click", (e) => {
      const item = e.target.closest("[data-chat-id]");
      if (!item) return;
      rec.close();
      onSelect(item.dataset.chatId);
    });
  }

  function openAiSetup() {
    const rec = openSheet(`<h3 class="s-title">${icon("sparkle")} ${esc(t("ai_title"))}</h3><p class="s-sub">${esc(t("ai_setup_needed"))}</p>
      <div class="s-actions">${btn("ais-no", "ghost", t("close"))}${btn("ais-go", "primary", t("ai_open_settings"), "gear")}</div>`);
    $("#ais-no", rec.body).onclick = () => rec.close();
    $("#ais-go", rec.body).onclick = () => { rec.close(); state.sub = "ai"; goTab("settings"); renderSettings(); };
  }

  function localQuickPrompts() {
    const tasks = [...state.tasks.values()];
    const failed = tasks.some((x) => x.status === "failed");
    const active = tasks.some((x) => ["downloading", "queued", "active", "muxing", "validating"].includes(x.status));
    const prompts = [];
    if (failed) prompts.push(t("ai_q1"));
    if (active) prompts.push(t("ai_q2"));
    if (tasks.length) prompts.push(t("ai_q4"));
    prompts.push(t("ai_q5"));
    if (prompts.length < 3) prompts.push(t("ai_q3"), t("ai_q2"));
    return [...new Set(prompts)].slice(0, 3);
  }

  function openAiChat(chatId = null, forceNew = false) {
    if (!aiConnected()) return openAiSetup();

    const sessions = loadChats();
    let session = forceNew
      ? newChatSession()
      : sessions.find((s) => s.id === chatId) || sessions[0] || newChatSession();
    let hist = session.messages.slice(-40);
    let busyId = "";
    let epoch = 0;
    let disposed = false;

    const models = uiPref("android_ai_models", []) || [];
    const selectedModel = models.find((m) => m.id === aiModel());
    const modelName = selectedModel ? (selectedModel.name || selectedModel.id) : aiModel();

    const rec = openSheet(`<div class="ai-head">
        <div class="ai-head-main"><h3 class="s-title">${icon("sparkle")} ${esc(t("ai_title"))}</h3><span class="ai-model-line" dir="auto">${esc(modelName)}</span></div>
        <div class="ai-head-actions">
          <button type="button" class="btn ghost sm" id="ai-history">${icon("history")} ${esc(t("ai_history"))}</button>
          <button type="button" class="btn primary sm" id="ai-new">${icon("plus")} ${esc(t("ai_new_chat"))}</button>
          <button type="button" class="round sm" id="ai-clear" aria-label="${esc(t("ai_clear"))}" title="${esc(t("ai_clear"))}">${icon("trash")}</button>
        </div>
      </div>
      <div class="ai-context">${icon("shield-check")}<span>${esc(t(aiShare() ? "ai_chat_shared" : "ai_chat_private"))}</span></div>
      <div id="ai-log" class="ai-log"></div>
      <div id="ai-busy" class="s-msg busy ai-busy" hidden><span class="ring-spin sm"></span> ${esc(t("ai_thinking"))} <button type="button" class="btn ghost sm" id="ai-stop">${esc(t("ai_stop"))}</button></div>
      <div class="ai-in"><textarea id="ai-text" rows="1" dir="auto" enterkeyhint="send" autocomplete="off" autocapitalize="sentences" placeholder="${esc(t("ai_ph"))}"></textarea><button type="button" class="round primary" id="ai-send" aria-label="${esc(t("ai_send"))}" title="${esc(t("ai_send"))}">${icon("send")}</button></div>
      <p class="note dim ai-note">${esc(aiShare() ? t("ai_note_shared") : t("ai_note_private"))}</p>`, {
        cls: "tall chat",
        onClose: () => {
          disposed = true;
          epoch++;
          const active = busyId;
          busyId = "";
          if (active) invoke("ai_cancel", { request_id: active }).catch(() => {});
        },
      });

    const log = $("#ai-log", rec.body), input = $("#ai-text", rec.body);
    const busyBox = $("#ai-busy", rec.body), sendButton = $("#ai-send", rec.body), stopButton = $("#ai-stop", rec.body);
    const setBusy = (on) => {
      busyBox.hidden = !on;
      sendButton.disabled = on;
      stopButton.disabled = !on;
      input.disabled = on;
    };
    const persist = () => persistChatSession(session, hist);

    const draw = () => {
      if (!hist.length) {
        const prompts = localQuickPrompts();
        log.innerHTML = `<div class="ai-empty">
          <div class="ai-empty-title">${icon("sparkle")} ${esc(t("ai_hello"))}</div>
          <div class="ai-quick-list">${prompts.map((q, i) => `<button type="button" class="btn ghost ai-quick" data-ai-quick="${i}">${icon("arrow-up-right")}<span dir="auto">${esc(q)}</span></button>`).join("")}</div>
        </div>`;
        return;
      }

      let lastAssistant = -1;
      for (let i = hist.length - 1; i >= 0; i--) {
        if (hist[i].role === "model" && !hist[i].err) { lastAssistant = i; break; }
      }

      log.innerHTML = hist.map((m, i) => {
        const actions = !m.err && Array.isArray(m.actions) && m.actions.length
          ? `<div class="ai-actions">${actionButtons(m.actions)}</div>`
          : "";
        const retry = m.err && m.retry && i === hist.length - 1
          ? `<button type="button" class="btn ghost sm" data-ai-retry="1">${esc(t("ai_retry"))}</button>`
          : "";
        const copy = m.role === "model" && !m.err
          ? `<div class="ai-message-tools"><button type="button" data-ai-copy="${i}">${icon("copy")} ${esc(t("ai_copy_answer"))}</button></div>`
          : "";
        const suggestions = i === lastAssistant && Array.isArray(m.suggestions) && m.suggestions.length
          ? `<div class="ai-followups"><span class="ai-followups-label">${esc(t("ai_suggested_next"))}</span>
              ${m.suggestions.slice(0, 3).map((q, j) => `<button type="button" class="btn ghost ai-followup" data-ai-suggestion="${i}" data-suggestion-index="${j}" dir="auto">${esc(q)}</button>`).join("")}
            </div>`
          : "";
        return `<div class="msg ${m.role}${m.err ? " err" : ""}" data-message-index="${i}" dir="auto">${esc(m.text)}${actions}${retry}${suggestions}${copy}</div>`;
      }).join("");
      log.scrollTop = log.scrollHeight;
    };

    const resizeInput = () => {
      input.style.height = "auto";
      input.style.height = `${Math.min(input.scrollHeight, 132)}px`;
    };

    const send = async (text) => {
      if (busyId || disposed) return;
      if (typeof text === "string" && text.trim()) {
        hist.push({ role: "user", text: text.trim() });
      } else {
        const last = hist[hist.length - 1];
        if (!last || !last.err || !last.retry) return;
        last.retry = false;
      }
      hist = hist.slice(-40);
      persist();
      draw();

      const requestId = aiRid();
      const requestEpoch = epoch;
      busyId = requestId;
      setBusy(true);
      let result;
      try {
        const history = aiRequestHistory(hist);
        result = await aiCall("ai_chat", { history, context: aiContext() }, requestId);
      } catch (e) {
        result = { ok: false, status: e && e.code === "ai_key_unavailable" ? "key_unavailable" : "network_error", message: errText(e) };
      } finally {
        if (busyId === requestId) {
          busyId = "";
          setBusy(false);
        }
      }
      if (disposed || requestEpoch !== epoch) return;

      if (result && result.ok && typeof result.data?.reply === "string" && result.data.reply.trim()) {
        hist.push({
          role: "model",
          text: result.data.reply.trim(),
          actions: Array.isArray(result.data.actions) ? result.data.actions : [],
          suggestions: Array.isArray(result.data.suggestions)
            ? result.data.suggestions.filter((q) => typeof q === "string" && q.trim()).slice(0, 3)
            : [],
        });
      } else {
        const failure = result && result.ok
          ? { status: "bad_answer", message: "The service returned an empty answer" }
          : result || { status: "network_error", message: "" };
        hist.push({
          role: "model",
          err: true,
          text: aiErrorText(failure),
          retry: !["cancelled", "invalid_key", "key_unavailable"].includes(failure.status),
        });
      }
      hist = hist.slice(-40);
      persist();
      draw();
    };

    const submit = () => {
      const value = input.value.trim();
      if (!value || busyId) return;
      input.value = "";
      resizeInput();
      send(value);
    };

    sendButton.onclick = submit;
    input.addEventListener("input", resizeInput);
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && !e.shiftKey && !e.isComposing && e.keyCode !== 229) {
        e.preventDefault();
        submit();
      }
    });
    stopButton.onclick = () => {
      if (!busyId) return;
      stopButton.disabled = true;
      invoke("ai_cancel", { request_id: busyId }).catch(() => { if (!disposed) stopButton.disabled = false; });
    };

    $("#ai-history", rec.body).onclick = () => openAiHistory((id) => {
      rec.close();
      openAiChat(id);
    });
    $("#ai-new", rec.body).onclick = () => {
      rec.close();
      openAiChat(null, true);
    };
    $("#ai-clear", rec.body).onclick = () => {
      const active = busyId;
      if (active) {
        busyId = "";
        epoch++;
        setBusy(false);
        invoke("ai_cancel", { request_id: active }).catch(() => {});
      }
      hist = [];
      persist();
      draw();
      toast(t("ai_cleared"));
    };

    log.addEventListener("click", (e) => {
      const quick = e.target.closest("[data-ai-quick]");
      if (quick) return send(localQuickPrompts()[Number(quick.dataset.aiQuick)] || "");
      const suggested = e.target.closest("[data-ai-suggestion]");
      if (suggested) {
        const message = hist[Number(suggested.dataset.aiSuggestion)];
        const prompt = message?.suggestions?.[Number(suggested.dataset.suggestionIndex)];
        if (prompt) send(prompt);
        return;
      }
      const copyButton = e.target.closest("[data-ai-copy]");
      if (copyButton) {
        const message = hist[Number(copyButton.dataset.aiCopy)];
        if (message && phone.copy(message.text)) toast(t("ai_copied"));
        return;
      }
      if (e.target.closest("[data-ai-retry]")) return send("");
      const actionButton = e.target.closest(".ai-act");
      if (actionButton) {
        const message = e.target.closest("[data-message-index]");
        const item = message && hist[Number(message.dataset.messageIndex)];
        const action = item && item.actions && item.actions[Number(actionButton.dataset.i)];
        if (action) confirmAction(action, () => {});
      }
    });

    setBusy(false);
    draw();
  }

  /* ---- help with one download, and suggestions for several ---- */
  async function openTaskHelp(task) {
    if (!aiConnected()) return openAiSetup();
    const rec = openSheet(`<h3 class="s-title">${icon("sparkle")} ${esc(t("ai_ask_download"))}</h3><p class="s-sub" dir="auto">${esc(task.title)}</p><div id="th" class="s-msg busy"><span class="ring-spin sm"></span> ${esc(t("ai_thinking"))}</div>`, { cls: "tall" });
    const rid = aiRid();
    rec.onClose = () => invoke("ai_cancel", { request_id: rid }).catch(() => {});
    const r = await aiCall("ai_task", { task: taskInfo(task), settings: (aiContext() || {}).settings }, rid);
    if (rec.closed) return;
    const box = $("#th", rec.body);
    if (!r.ok) { box.className = "s-msg bad"; box.textContent = aiErrorText(r); return; }
    box.className = ""; box.innerHTML = `<p dir="auto">${esc(r.data.explanation)}</p>${r.data.steps.length ? `<label class="lbl">${esc(t("ai_steps"))}</label><ol class="steps" dir="auto">${r.data.steps.map((x) => `<li>${esc(x)}</li>`).join("")}</ol>` : ""}<div class="ai-actions">${actionButtons(r.data.actions)}</div>`;
    box.addEventListener("click", (e) => { const a = e.target.closest(".ai-act"); if (a) confirmAction(r.data.actions[Number(a.dataset.i)]); });
  }

  async function openSuggest(tasks) {
    if (!aiConnected()) return openAiSetup();
    const rec = openSheet(`<h3 class="s-title">${icon("sparkle")} ${esc(t("ai_suggest"))}</h3><div id="sg" class="s-msg busy"><span class="ring-spin sm"></span> ${esc(t("ai_thinking"))}</div>`, { cls: "tall" });
    const rid = aiRid();
    rec.onClose = () => invoke("ai_cancel", { request_id: rid }).catch(() => {});
    const r = await aiCall("ai_categorize", { items: tasks.slice(0, 40).map((x) => ({ id: x.id, name: x.title, url: x.source_url, size: x.total ?? null })) }, rid);
    if (rec.closed) return;
    const box = $("#sg", rec.body);
    if (!r.ok) { box.className = "s-msg bad"; box.textContent = aiErrorText(r); return; }
    box.className = "";
    box.innerHTML = r.data.map((x) => { const tk = state.tasks.get(x.id); return `<div class="sg-row"><b dir="auto">${esc(x.suggested_name || (tk && tk.title))}</b><span class="chip">${esc(t("cat_" + (x.category === "music" ? "music" : x.category)))}</span><span class="ltr sg-f">${esc(folderLabel(x.folder))}</span>${tk && tk.status !== "done" ? `<button type="button" class="btn ghost sm" data-ap="${esc(x.id)}" data-f="${esc(x.folder)}">${esc(t("ai_apply_folder"))}</button>` : ""}</div>`; }).join("") || `<p class="note">${esc(t("dup_none"))}</p>`;
    box.onclick = (e) => { const b = e.target.closest("[data-ap]"); if (!b) return; phone.setTaskFolder(b.dataset.ap, b.dataset.f ? `${saveBase()}/${b.dataset.f}` : ""); b.disabled = true; toast(t("ai_done")); };
  }

  /* ---- duplicates: found on the device, nothing is sent ---- */
  async function openDuplicates() {
    const r = await invoke("ai_duplicates", { items: [...state.tasks.values()].map((x) => ({ id: x.id, title: x.title, url: x.source_url, size: x.total ?? null })) }).catch(() => ({ ok: false }));
    const groups = (r && r.ok && r.data) || [];
    const rec = openSheet(`<h3 class="s-title">${icon("copy")} ${esc(t("dup_find"))}</h3>${groups.length ? groups.map((g, i) => `<div class="sg-row"><span class="chip">${esc(t("dup_" + g.reason))}</span><b dir="auto">${esc(g.ids.map((id) => (state.tasks.get(id) || {}).title).filter(Boolean).join(" ، "))}</b><button type="button" class="btn ghost sm" data-g="${i}">${esc(t("dup_select"))}</button></div>`).join("") : `<p class="note">${esc(t("dup_none"))}</p>`}`, { cls: "tall" });
    rec.body.onclick = (e) => {
      const b = e.target.closest("[data-g]"); if (!b) return;
      state.selected = new Set(groups[Number(b.dataset.g)].ids.filter((id) => state.tasks.has(id)));
      rec.close(); renderSelection();
    };
  }

  /* ---- settings page ---- */
  const aiStatus = () => (aiKeyNeedsReentry() ? "key_unavailable" : !aiHasKey() ? "none" : uiPref("android_ai_status", "connected"));
  function aiRows() {
    const models = uiPref("android_ai_models", []) || [];
    const freePriority = { "gemini-3.8-flash": 0, "gemini-3.5-flash-lite": 1 };
    const sorted = models.slice().sort((a, b) => (freePriority[a.id] ?? 9) - (freePriority[b.id] ?? 9));
    const options = sorted.map((m) => {
      const suffix = m.id === "gemini-3.8-flash" ? " · " + t("ai_free_primary")
        : m.id === "gemini-3.5-flash-lite" ? " · " + t("ai_free_lite") : "";
      return [m.id, (m.name || m.id) + suffix];
    });
    return [
      { key: "ai_on", label: "ai_on", type: "toggle", get: () => aiOn(), set: (v) => setUiPref("android_ai_on", v) },
      { key: "ai_model", label: "ai_model", type: "choice", options, get: () => aiModel(), set: (v) => setUiPref("android_ai_model", v) },
      { key: "ai_share", label: "ai_share", desc: "ai_share_d", type: "toggle", get: () => aiShare(), set: (v) => setUiPref("android_ai_share", v) },
    ];
  }
  function aiPage() {
    const rows = aiRows(), st = aiStatus(), has = aiHasKey(), needsReentry = aiKeyNeedsReentry(), ack = uiPref("android_ai_ack", false);
    return `${rowHtml(rows[0])}
      <div class="ai-box"><p class="note">${esc(t("ai_cost"))}</p>
        ${needsReentry ? `<p class="s-msg bad ai-key-note">${esc(t("ai_key_reentry"))}</p>` : ""}
        <label class="chk"><input type="checkbox" id="ai-ack" ${ack ? "checked" : ""}><span>${esc(t("ai_ack"))}</span></label>
        <div class="field"><input id="ai-key" type="password" dir="ltr" autocomplete="off" autocapitalize="off" spellcheck="false" placeholder="${esc(has ? "••••••••••••" : t("ai_key_placeholder"))}"><button type="button" class="btn ghost sm" id="ai-eye">${esc(t("ai_show"))}</button></div>
        <a class="link" href="https://aistudio.google.com/apikey" target="_blank" rel="noopener">${esc(t("ai_get_key"))}</a>
        <p class="note ai-key-note">${esc(t("ai_key_saved_hint"))}</p>
        <div class="row-btns">${btn("ai-verify", "primary", t("ai_verify"), "check")}${has ? btn("ai-del", "danger", t("ai_delete_key"), "trash") : ""}</div>
        <div class="row static"><div class="r-main"><b>${esc(t("ai_status"))}</b></div><span class="pill ${st === "connected" ? "ok" : st === "none" ? "" : "off"}">${esc(t("ai_status_" + st))}</span></div>
        <p id="ai-msg" class="s-msg" hidden></p></div>
      <div class="ai-free-box"><b>${esc(t("ai_free_tier"))}</b><p>${esc(t("ai_free_tier_note"))}</p></div>
      ${(uiPref("android_ai_models", []) || []).length ? rowHtml(rows[1]) : ""}${rowHtml(rows[2])}<p class="note dim">${esc(t("ai_privacy"))}</p>`;
  }
  function bindAi(box) {
    const key = $("#ai-key", box), ack = $("#ai-ack", box), ver = $("#ai-verify", box), msg = $("#ai-msg", box);
    const refresh = () => { ver.disabled = !(ack.checked && key.value.trim().length >= 8); };
    ack.onchange = async () => { await setUiPref("android_ai_ack", ack.checked); refresh(); };
    key.oninput = refresh; refresh();
    $("#ai-eye", box).onclick = (e) => { const show = key.type === "password"; key.type = show ? "text" : "password"; e.currentTarget.textContent = t(show ? "ai_hide" : "ai_show"); };
    ver.onclick = async () => {
      const typed = key.value.trim();
      ver.disabled = true; msg.hidden = false; msg.className = "s-msg busy"; msg.textContent = t("ai_checking");
      const r = await invoke("ai_verify", { api_key: typed, request_id: aiRid() }).catch((e) => ({
        ok: false,
        status: e && e.code === "timeout" ? "timeout" : "network_error",
        message: String(e && (e.message || e.message_fa) || errText(e)),
      }));
      const status = r.ok ? r.data.status : r.status;
      if (r.ok && status === "connected") {
        if (!phone.aiSaveKey(typed)) { msg.className = "s-msg bad"; msg.textContent = t("ai_store_failed"); refresh(); return; }
        const models = r.data.models || [];
        await setUiPref("android_ai_models", models);
        const cur = aiModel();
        await setUiPref("android_ai_model", models.some((m) => m.id === cur) ? cur : r.data.default_model || (models[0] && models[0].id) || "");
        await setUiPref("android_ai_status", "connected"); await setUiPref("android_ai_on", true);
        key.value = "";
        toast(t("ai_connected"));
      } else {
        const why = String((r.ok ? r.data.message : r.message) || "");
        msg.className = "s-msg bad"; msg.textContent = aiErrorText({ status, message: why });   // stays visible: the page is not redrawn
        // Failed verification never overwrites the state of an already saved key.
        // The stored credential remains until the user explicitly confirms Delete.
        refresh();
        return;
      }
      renderSettings();
    };
    const del = $("#ai-del", box);
    if (del) del.onclick = () => {
      const rec = openSheet(`<h3 class="s-title">${icon("trash")} ${esc(t("ai_delete_title"))}</h3><p class="s-sub">${esc(t("ai_delete_text"))}</p><div class="s-actions">${btn("ad-no", "ghost", t("cancel"))}${btn("ad-yes", "danger", t("ai_delete_key"), "trash")}</div>`);
      $("#ad-no", rec.body).onclick = () => rec.close();
      $("#ad-yes", rec.body).onclick = async () => {
        rec.close(); phone.aiDeleteKey();
        for (const k of ["android_ai_status", "android_ai_models", "android_ai_model"]) await setUiPref(k, k === "android_ai_models" ? [] : "");
        await setUiPref("android_ai_on", false);
        try {
          localStorage.removeItem(CHATS_KEY);
          localStorage.removeItem(LEGACY_HIST_KEY);
        } catch { /* nothing stored */ }
        renderSettings(); toast(t("ai_deleted"));
      };
    };
  }

  /* ---------------- start ---------------- */

  function wire() {
    $("#nav").addEventListener("click", (e) => {
      const b = e.target.closest(".it");
      if (!b) return;
      if (b.id === "btn-exit") return openExit();
      b.classList.remove("tap"); void b.offsetWidth; b.classList.add("tap");      // a small pop on the icon
      if (b.dataset.tab === "settings" && state.sub) { state.sub = null; renderSettings(); }
      goTab(b.dataset.tab);
    });
    $("#fab").onclick = (e) => { const f = e.currentTarget; f.classList.remove("tap"); void f.offsetWidth; f.classList.add("tap"); openAdd(); };
    $("#btn-filter").onclick = openFilter;
    $("#btn-ai").onclick = openAiChat;
    $("#btn-search").onclick = () => {
      const bar = $("#searchbar");
      if (bar.hidden) { bar.hidden = false; $("#search").focus(); renderHead(); } else closeSearch();
    };
    let st = 0;
    $("#search").addEventListener("input", (e) => { clearTimeout(st); st = setTimeout(() => { state.search = e.target.value; scheduleFlush(true); }, 120); });
    $("#sel-close").onclick = clearSelection;
    $("#sel-all").onclick = () => { visibleTasks(state.tab).forEach((x) => state.selected.add(x.id)); renderSelection(); };
    $("#sel-toggle").onclick = async () => {
      const sel = selectedTasks();
      await bulk(sel.some(isActive) ? "pause" : "resume", sel.filter((x) => (sel.some(isActive) ? isActive(x) : isResumable(x))));
      clearSelection();
    };
    $("#sel-delete").onclick = () => openDelete(selectedTasks());
    $("#sel-more").onclick = openMore;
    // Nothing on the page may be selected as text or flash a default highlight when touched.
    document.addEventListener("selectstart", (e) => { if (!e.target.closest || !e.target.closest("input, textarea")) e.preventDefault(); });

    on("task-updated", upsertTask);
    on("task-removed", removeTask);
    on("task-published", (p) => { state.published[p.id] = { path: p.path }; scheduleFlush(true); });
    on("open-url", (url) => { while (sheets.length) sheets[sheets.length - 1].close(); openAdd(url); });
    on("notice:publish-failed", (p) => showNotice({ tone: "err", text: t("publish_failed", { n: (p && p.name) || "" }), sub: (p && p.reason) || t("publish_failed_d") }));
    on("notice:wifi-paused", () => toast(t("wifi_paused")));
    on("notice:notifications", () => { if (state.tab === "settings" && state.sub === "notifications") renderSettings(); });
    on("notice:update-check", handleUpdateCheck);
    darkQuery.addEventListener && darkQuery.addEventListener("change", applyTheme);
    on("notice:theme", applyTheme);
    // A schedule changed the settings from outside this screen.
    on("notice:settings", async () => { try { state.settings = await invoke("get_settings"); renderSettings(); } catch { /* next save reads again */ } });
    window.addEventListener("focus", clipCheck);
  }

  async function init() {
    wire();
    state.settings = await invoke("get_settings");
    state.lang = state.settings.language === "en" ? "en" : "fa";
    applyTheme(); applyAnim(); applyStaticText();
    state.published = phone.published();
    phone.setWifiOnly(uiPref("android_wifi_only", false));
    phone.setSchedule(schedules());
    phone.setKeepAwake(uiPref("android_keep_awake", true));
    phone.setMulti(multiCfg());
    pushSaveConfig();
    phone.setKeepOn(uiPref("android_keep_on", false));
    phone.setNotifyDone(uiPref("android_notify_done", true));
    (await invoke("list_tasks")).forEach((x) => state.tasks.set(x.id, x));
    goTab("queue", { animate: false });
    renderSettings();
    flushNow();
    state.ready = true;
    setTimeout(() => { const sp = $("#splash"); if (sp) sp.remove(); }, 1650);
    setTimeout(clipCheck, 2000);
    setTimeout(() => phone.checkForUpdates(false), 1800);
  }

  window.addEventListener("error", (e) => showNotice({ tone: "err", text: t("js_error"), sub: String(e.message || e.error || "") }));
  window.addEventListener("unhandledrejection", (e) => showNotice({ tone: "err", text: t("js_error"), sub: String((e.reason && (e.reason.message || e.reason.code)) || e.reason || "") }));
  init().catch((e) => showNotice({ tone: "err", text: t("start_failed"), sub: errText(e), actions: [{ label: t("retry"), run: () => init().catch(() => {}) }] }));

  // For the test harness only.
  window.__novaTest = { state, goTab, openAdd, cards, flushNow, TABS };
})();
