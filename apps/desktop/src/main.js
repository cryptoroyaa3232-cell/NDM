"use strict";

/* Start-up, theme / language / layout switching, tool installer, clipboard watcher, scheduler. */

const root = document.documentElement;

/* ---------------- theme, motion, layout, language ---------------- */

const darkQuery = window.matchMedia("(prefers-color-scheme: dark)");
const reduceQuery = window.matchMedia("(prefers-reduced-motion: reduce)");

function resolvedTheme() {
  const pref = state.settings?.theme || "system";
  return pref === "system" ? (darkQuery.matches ? "dark" : "light") : pref;
}

function paintTheme() {
  const r = resolvedTheme();
  root.dataset.theme = r;
  $("#theme-ico use").setAttribute("href", r === "dark" ? "#i-sun" : "#i-moon");
}
const applyTheme = paintTheme;

/** Changes the theme; the new colours grow out of the pressed button as a circle. */
async function switchTheme(next, origin) {
  state.settings.theme = next;
  const paint = () => paintTheme();
  const target = origin && origin.currentTarget instanceof Element ? origin.currentTarget : origin?.target;
  const from = target?.getBoundingClientRect?.();
  if (!document.startViewTransition || !fx.flag("theme") || !from || resolvedTheme() === root.dataset.theme) paint();
  else {
    const x = from.left + from.width / 2, y = from.top + from.height / 2;
    const radius = Math.hypot(Math.max(x, innerWidth - x), Math.max(y, innerHeight - y));
    try {
      const vt = document.startViewTransition(paint);
      await vt.ready;
      root.animate({ clipPath: [`circle(0px at ${x}px ${y}px)`, `circle(${radius}px at ${x}px ${y}px)`] }, { duration: 560, easing: "cubic-bezier(.2,.8,.2,1)", pseudoElement: "::view-transition-new(root)" });
    } catch { paint(); }
  }
  saveSettings({ theme: next });
}
const applyThemeSetting = (v) => switchTheme(v);
const toggleTheme = (ev) => switchTheme(root.dataset.theme === "dark" ? "light" : "dark", ev);

/** The five motion groups that are currently on. */
function currentFxFlags() {
  if (uiPref("fxMode") === "auto") return reduceQuery.matches ? FX_REDUCED : FX_LIGHT;
  return { ...FX_FULL, ...(uiPref("fxFlags") || {}) };
}
function applyFx() {
  const f = currentFxFlags();
  for (const k of ["ui", "progress", "bg", "done", "theme"]) root.dataset["fx" + k[0].toUpperCase() + k.slice(1)] = f[k] ? "1" : "0";
}

function applyDensity() { root.dataset.density = uiPref("density"); }
function applyZoom() { root.style.setProperty("--zoom", String((Number(uiPref("zoom")) || 100) / 100)); }

function applyStaticText() {
  root.lang = state.lang;
  root.dir = state.lang === "fa" ? "rtl" : "ltr";
  $$("[data-i18n]").forEach((el) => (el.textContent = t(el.dataset.i18n)));
  $$("[data-i18n-placeholder]").forEach((el) => el.setAttribute("placeholder", t(el.dataset.i18nPlaceholder)));
  $$("[data-i18n-label]").forEach((el) => { el.setAttribute("aria-label", t(el.dataset.i18nLabel)); el.title = t(el.dataset.i18nLabel); });
  document.title = "Nova";
}

function rebuildChrome() {
  renderMenubar(); renderToolbar(); renderHead(); renderTree(); syncRows();
}

async function applyLanguage(lang, keepOptions = false) {
  if (!(await saveSettings({ language: lang }))) return;
  state.lang = lang;
  applyStaticText(); rebuildChrome();
  if (keepOptions && $("#dlg-opts").open) {
    const tab = $(".opts-nav [aria-selected=true]")?.dataset.tab || "general";
    openOptions(tab);
  }
}

/* ---------------- banner & tool installer ---------------- */

function showBanner({ warn = false, spin = false, title, sub = "", progress = null, actions = [] }) {
  const b = $("#banner");
  b.hidden = false;
  b.className = "banner" + (warn ? " warn" : "");
  b.innerHTML = `${spin ? `<span class="ring-spin"></span>` : icon(warn ? "info" : "check")}<div class="b-text"><div class="b-title">${esc(title)}</div><div class="b-sub">${esc(sub)}</div></div>
    ${actions.map((a, i) => `<button class="${a.cls || "ghost"}" type="button" data-i="${i}">${esc(a.label)}</button>`).join("")}
    <button class="b-x" type="button" data-close aria-label="${esc(t("close"))}" title="${esc(t("close"))}">${icon("x")}</button>
    ${progress != null ? `<div class="b-bar"><i style="--p:${progress}%"></i></div>` : ""}`;
  $$("button[data-i]", b).forEach((x) => (x.onclick = () => actions[Number(x.dataset.i)].run()));
  $("button[data-close]", b).onclick = () => { b.hidden = true; };   // it can always be closed
}
const hideBanner = () => { $("#banner").hidden = true; };

let installing = false;
async function installTools() {
  if (installing) return;
  installing = true;
  const names = { ytdlp: "yt-dlp", ffmpeg: "FFmpeg", deno: "Deno" };
  const unlisten = await tauri.event.listen("tools-progress", (e) => {
    const p = e.payload, pct = p.total ? Math.round((p.downloaded / p.total) * 100) : null;
    showBanner({ spin: true, title: t("installing_tools"), sub: `${names[p.tool] || p.tool}${pct != null ? ` — ${num(pct, 0)}٪`.replace("٪", state.lang === "fa" ? "٪" : "%") : ""}  (${fmtBytes(p.downloaded)})`, progress: pct ?? 0 });
  });
  showBanner({ spin: true, title: t("installing_tools"), sub: t("installing_wait"), progress: 0 });
  try {
    await invoke("install_tools");
    toast(t("tools_ready"));
    hideBanner();
  } catch (e) {
    showBanner({ warn: true, title: t("install_failed"), sub: errText(e), actions: [{ label: t("retry"), cls: "primary", run: installTools }] });
  } finally {
    installing = false;
    if (typeof unlisten === "function") unlisten();
    try { state.tools = await invoke("tools_status"); updateStatusBar(); } catch { /* keep the old status */ }
  }
}

async function checkTools(auto) {
  try {
    const st = await invoke("tools_status");
    state.tools = st; updateStatusBar();
    const missing = !st.ytdlp_found || !st.ffmpeg_found;
    if (!missing) return hideBanner();
    if (auto && state.settings.auto_install_tools && (st.can_install_ffmpeg || !st.ytdlp_found)) return installTools();
    const names = [!st.ffmpeg_found && "FFmpeg", !st.ytdlp_found && "yt-dlp"].filter(Boolean).join(" + ");
    showBanner({
      warn: true, title: t("tools_missing", { n: names }),
      sub: st.can_install_ffmpeg ? t("tools_missing_d") : t("tools_missing_linux"),
      actions: (st.can_install_ffmpeg || !st.ytdlp_found) ? [{ label: t("install_tools"), cls: "primary", run: installTools }] : [],
    });
  } catch (e) { showBanner({ warn: true, title: t("tools_check_failed"), sub: errText(e) }); }
}

/* ---------------- clipboard watcher (IDM-style link capture) ---------------- */

async function clipCheck() {
  if (!uiPref("clip") || !state.settings) return;
  try {
    const text = (await navigator.clipboard.readText()).trim();
    if (!text || text === state.lastClip || !/^(https?:\/\/|magnet:\?)\S+$/i.test(text)) return;
    state.lastClip = text;
    if ([...state.tasks.values()].some((x) => x.source_url === text)) return;
    toast(t("clip_found"), false, { label: t("add"), run: () => analyze(text) });
  } catch { /* clipboard permission not granted: stay silent */ }
}

/* ---------------- scheduler ---------------- */

const fired = {};
let schedBackup = null;   // the speed limit to put back when a schedule that changed it stops

async function runSchedStart(sc) {
  schedStart(sc.queue);
  if (sc.limit > 0) {
    if (schedBackup === null) schedBackup = state.settings.speed_limit_kbps || 0;
    await saveSettings({ speed_limit_kbps: sc.limit });
  }
  if (sc.after && sc.after !== "none") { state.schedAfter = sc.after; state.sessionDone = true; }
  toast(t("sched_started"));
}
async function runSchedStop(sc) {
  schedStop(sc.queue);
  if (schedBackup !== null && sc.limit > 0) { await saveSettings({ speed_limit_kbps: schedBackup }); schedBackup = null; }
  toast(t("sched_stopped"));
}
function schedTick() {
  const list = getSchedules();
  if (!list.length) return;
  const d = new Date(), p = (x) => String(x).padStart(2, "0"), hm = `${p(d.getHours())}:${p(d.getMinutes())}`, key = `${d.toDateString()} ${hm}`;
  for (const sc of list) {
    if (!(sc.days || ALL_DAYS).includes(d.getDay())) continue;
    if (sc.on && hm === sc.start && fired[sc.id + "a"] !== key) { fired[sc.id + "a"] = key; runSchedStart(sc); }
    if (sc.stopOn && hm === sc.stop && fired[sc.id + "b"] !== key) { fired[sc.id + "b"] = key; runSchedStop(sc); }
  }
}

/* ---------------- after the queue finishes ---------------- */

let powerTimer = 0;
function queueIdleCheck() {
  const action = state.schedAfter || uiPref("afterDone");
  if (action === "none" || !state.sessionDone) return;
  if ([...state.tasks.values()].some((x) => isActive(x))) return;
  state.sessionDone = false;
  state.schedAfter = null;
  let left = 30;
  const label = { exit: "after_exit", shutdown: "after_shutdown", hibernate: "after_hibernate" }[action];
  $("#power-body").innerHTML = `<h2 class="dlg-title">${icon("clock")} ${esc(t("power_title"))}</h2><p class="dlg-sub">${esc(t("power_text", { a: t(label) }))}</p>
    <div class="power-count" id="power-n"></div><div class="dlg-actions">${btn("power-cancel", "ghost", t("cancel"))}${btn("power-now", "primary", t("power_now"))}</div>`;
  openDialog($("#dlg-power"));
  const fire = async () => {
    clearInterval(powerTimer); closeDialog($("#dlg-power"));
    try { await invoke("power_action", { action }); } catch (e) { toast(errText(e), true); }
  };
  const tick = () => { $("#power-n").textContent = num(left, 0); if (left-- <= 0) fire(); };
  clearInterval(powerTimer); tick(); powerTimer = setInterval(tick, 1000);
  $("#power-cancel").onclick = () => { clearInterval(powerTimer); closeDialog($("#dlg-power")); };
  $("#power-now").onclick = fire;
}

/* ---------------- wiring ---------------- */

function extractUrls(text) { return [...new Set((text.match(/https?:\/\/[^\s<>"']+/gi) || []))]; }

function wireChrome() {
  $("#btn-theme").onclick = (e) => toggleTheme(e);
  $("#empty-add").onclick = () => openAddUrl();
  $("#btn-speed-quick").onclick = (e) => openSpeedPopover(e);
  const onSearch = debounce((e) => { state.search = e.target.value; syncRows(); }, 120);
  $("#search").addEventListener("input", onSearch);
  darkQuery.addEventListener("change", paintTheme);
  reduceQuery.addEventListener("change", applyFx);
  window.addEventListener("focus", clipCheck);
  document.addEventListener("visibilitychange", () => { root.dataset.hidden = document.hidden ? "1" : "0"; });
  initShortcuts();

  document.addEventListener("dragover", (e) => { e.preventDefault(); });
  document.addEventListener("drop", (e) => {
    e.preventDefault();
    const urls = extractUrls(e.dataTransfer.getData("text/uri-list") || e.dataTransfer.getData("text/plain") || "");
    if (urls.length === 1) analyze(urls[0]);
    else if (urls.length > 1) openBatch(urls.join("\n"));
  });
}

async function init() {
  wireList();
  wireChrome();
  wireHandoff();
  tauri.event.listen("task-updated", (e) => upsertTask(e.payload));
  tauri.event.listen("task-removed", (e) => removeTask(e.payload));

  try { state.features = (await invoke("app_features")) || {}; } catch { state.features = {}; }
  tauri.event.listen("global-action", (e) => { if (e.payload === "add") openAddUrl(); });
  state.settings = await invoke("get_settings");
  await aiRefreshKey();
  state.lang = state.settings.language;
  paintTheme(); applyFx(); applyDensity(); applyZoom(); applyStaticText();
  rebuildChrome();
  (await invoke("list_tasks")).forEach((x) => state.tasks.set(x.id, x));
  syncRows();
  if (uiPref("resume")) { try { const n = await invoke("resume_interrupted"); if (n) toast(t("resumed_n", { n: num(n, 0) })); } catch { /* nothing to resume */ } }
  setInterval(sampleSpeeds, 1000);
  setInterval(schedTick, 15000);
  setTimeout(() => $("#splash")?.remove(), 1900);
  checkTools(true);
  clipCheck();
}

init().catch((e) => toast(errText(e), true));
