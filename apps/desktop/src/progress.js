"use strict";

/* A download's own window (desktop): live progress, pause/resume, cancel. Opened by the main window with the
   `open_progress_window` command; its label is `progress-<task id>`. */

(async () => {
  const win = tauri.window.getCurrentWindow();
  const id = String(win.label || "").replace(/^progress-/, "");
  const root = document.documentElement;
  const AUTOCLOSE_KEY = "nova.progress.autoclose";
  let task = null;
  let closing = false;

  const closeWindow = async () => {
    if (closing) return;
    closing = true;
    try { await win.close(); } catch { window.close(); }
  };

  const paintTheme = () => {
    const pref = (state.settings && state.settings.theme) || "system";
    const dark = pref === "dark" || (pref === "system" && window.matchMedia("(prefers-color-scheme: dark)").matches);
    root.dataset.theme = dark ? "dark" : "light";
  };

  const applyStrings = () => {
    root.lang = state.lang;
    root.dir = state.lang === "fa" ? "rtl" : "ltr";
    $$("[data-k]").forEach((el) => { el.textContent = t(el.dataset.k); });
  };

  const etaSecs = (x) => (x.status === "downloading" && x.speed > 0 && x.total ? (x.total - x.downloaded) / x.speed : NaN);
  const autoclose = () => $("#pw-autoclose").checked;

  function render() {
    if (!task) return;
    const k = taskKind(task);
    $("#pw-ico").style.setProperty("--fc", kindColor(k));
    $("#pw-ico").innerHTML = icon(KIND_ICON[k]);
    $("#pw-name").textContent = task.title;
    document.title = `${task.title} — Nova`;
    const pct = Math.round(Math.max(0, Math.min(1, task.progress || 0)) * 100);
    $("#pw-pct").textContent = `${num(pct, 0)}${state.lang === "fa" ? "٪" : "%"}`;
    $("#pw-bar").style.setProperty("--p", `${pct}%`);
    const filled = Math.floor((pct / 100) * 30);
    $$("#pw-blocks i").forEach((b, i) => { b.className = i < filled ? "on" : i === filled && task.status === "downloading" ? "head" : ""; });
    $("#pw-status").textContent = t("s_" + task.status) + (task.status === "failed" && task.error ? " — " + errText(task.error) : "");
    const size = task.total ? ` / ${fmtBytes(task.total)}` : "";
    $("#pw-done").textContent = `${fmtBytes(task.downloaded)}${size}`;
    $("#pw-speed").textContent = task.status === "downloading" ? fmtSpeed(task.speed) || "—" : "—";
    const eta = etaSecs(task);
    $("#pw-eta").textContent = isFinite(eta) ? fmtEta(eta) || "—" : "—";
    $("#pw-dest").textContent = task.dest;
    const active = isActive(task);
    const toggle = $("#pw-toggle");
    toggle.querySelector("span").textContent = t(active ? "a_pause" : "a_resume");
    toggle.querySelector("use").setAttribute("href", active ? "#i-pause" : "#i-play");
    const done = task.status === "done";
    toggle.hidden = done || task.status === "cancelled";
    $("#pw-cancel").hidden = done;
    $("#pw-open").hidden = !done;
    if (done && autoclose()) setTimeout(closeWindow, 1200);
  }

  const show = (text) => { $("#pw-root").hidden = true; const n = $("#pw-gone"); n.textContent = text; n.hidden = false; };

  try {
    const view = await invoke("get_settings");
    state.settings = view;
    state.lang = view.language === "en" ? "en" : "fa";
  } catch { /* defaults */ }
  paintTheme();
  applyStrings();
  window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", paintTheme);
  try { $("#pw-autoclose").checked = localStorage.getItem(AUTOCLOSE_KEY) === "1"; } catch { /* storage unavailable */ }
  $("#pw-autoclose").onchange = (e) => { try { localStorage.setItem(AUTOCLOSE_KEY, e.target.checked ? "1" : "0"); } catch { /* ignore */ } };

  const tasks = await invoke("list_tasks").catch(() => []);
  task = tasks.find((x) => x.id === id) || null;
  if (!task) { show(t("pw_gone")); return; }
  $("#pw-root").hidden = false;
  render();

  $("#pw-toggle").onclick = () => invoke(isActive(task) ? "pause_task" : "resume_task", { id }).catch(() => {});
  $("#pw-cancel").onclick = () => invoke("cancel_task", { id }).catch(() => {});
  // A program is never started from here: for those the folder opens instead (the main window asks first).
  $("#pw-open").onclick = () => invoke("open_task", { id }).catch((e) => { if (e && e.code === "risky_file") invoke("reveal_task", { id }).catch(() => {}); });
  $("#pw-folder").onclick = () => invoke("reveal_task", { id }).catch(() => {});
  $("#pw-close").onclick = closeWindow;
  window.addEventListener("keydown", (e) => { if (e.key === "Escape") closeWindow(); });

  await tauri.event.listen("task-updated", (e) => {
    if (e.payload && e.payload.id === id) { task = e.payload; render(); }
  });
  await tauri.event.listen("task-removed", (e) => {
    const gone = e.payload && (e.payload.id || e.payload);
    if (gone === id) closeWindow();
  });
  // Pick up a language/theme change made in the main window.
  await tauri.event.listen("settings-changed", async () => {
    try { state.settings = await invoke("get_settings"); state.lang = state.settings.language === "en" ? "en" : "fa"; paintTheme(); applyStrings(); render(); } catch { /* keep */ }
  });
})();
