"use strict";

/* Keyboard shortcuts: a registry with defaults, user overrides and a recorder. */

const SHORTCUTS = [
  { id: "add", g: "sc_g_tasks", key: "Ctrl+N", label: "add_url", run: () => openAddUrl() },
  { id: "paste", g: "sc_g_tasks", key: "Ctrl+V", label: "paste_add", plain: true, run: () => pasteAndAdd() },
  { id: "batch", g: "sc_g_tasks", key: "Ctrl+Shift+N", label: "tb_batch", run: () => openBatch() },
  { id: "resume", g: "sc_g_downloads", key: "Ctrl+R", label: "tb_resume", run: () => bulk("resume") },
  { id: "pause", g: "sc_g_downloads", key: "Ctrl+P", label: "tb_stop", run: () => bulk("pause") },
  { id: "toggle", g: "sc_g_downloads", key: "Space", label: "sc_toggle", plain: true, run: () => selectedTasks().forEach((x) => taskAction(x.id, isActive(x) ? "pause" : "resume")) },
  { id: "resumeall", g: "sc_g_downloads", key: "Ctrl+Shift+R", label: "tb_qstart", run: () => resumeAll() },
  { id: "stopall", g: "sc_g_downloads", key: "Ctrl+Shift+S", label: "tb_stopall", run: () => stopAll() },
  { id: "open", g: "sc_g_downloads", key: "Enter", label: "sc_open", plain: true, run: () => { const x = selectedTasks()[0]; if (x) x.status === "done" ? taskAction(x.id, "open") : taskAction(x.id, isActive(x) ? "pause" : "resume"); } },
  { id: "exit", g: "sc_g_downloads", key: "Ctrl+Q", label: "m_exit", run: () => exitApp() },
  { id: "redo", g: "sc_g_downloads", key: "F5", label: "a_redownload", run: () => { const x = selectedTasks()[0]; if (x) redownload(x); } },
  { id: "delete", g: "sc_g_list", key: "Delete", label: "a_remove", plain: true, run: () => deleteSelected(false) },
  { id: "deletefile", g: "sc_g_list", key: "Shift+Delete", label: "a_remove_file", plain: true, run: () => deleteSelected(true) },
  { id: "delcomp", g: "sc_g_list", key: "Ctrl+Shift+Delete", label: "tb_delcomp", run: () => deleteCompleted() },
  { id: "selectall", g: "sc_g_list", key: "Ctrl+A", label: "sc_selectall", plain: true, run: () => { visibleTasks().forEach((x) => state.selected.add(x.id)); refreshSelection(); } },
  { id: "copyurl", g: "sc_g_list", key: "Ctrl+Shift+C", label: "a_copy_url", run: () => { const x = selectedTasks()[0]; if (x) copyText(x.source_url); } },
  { id: "props", g: "sc_g_list", key: "Alt+Enter", label: "a_props", run: () => { const x = selectedTasks()[0]; if (x) openProps(x); } },
  { id: "search", g: "sc_g_list", key: "Ctrl+F", label: "sc_search", run: () => focusSearch() },
  { id: "s1", g: "sc_g_view", key: "Alt+1", label: "scr_queue", run: () => goScreen("queue") },
  { id: "s2", g: "sc_g_view", key: "Alt+2", label: "scr_active", run: () => goScreen("active") },
  { id: "s3", g: "sc_g_view", key: "Alt+3", label: "scr_completed", run: () => goScreen("completed") },
  { id: "s4", g: "sc_g_view", key: "Alt+4", label: "cat_all", run: () => goScreen("all") },
  { id: "theme", g: "sc_g_view", key: "Ctrl+Shift+D", label: "sc_theme", run: () => toggleTheme() },
  { id: "options", g: "sc_g_app", key: "Ctrl+,", label: "tb_options", run: () => openOptions() },
  { id: "sched", g: "sc_g_app", key: "Ctrl+T", label: "tb_sched", run: () => openScheduler() },
  { id: "speed", g: "sc_g_app", key: "Ctrl+L", label: "tb_speed", run: () => openSpeedPopover() },
  { id: "keys", g: "sc_g_app", key: "F1", label: "sc_help", run: () => openKeys() },
];

const KEY_NAMES = { " ": "Space", Escape: "Esc", ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right" };

/** "Ctrl+Shift+N" for a keyboard event; "" for a bare modifier press. */
function comboOf(e) {
  if (["Control", "Shift", "Alt", "Meta"].includes(e.key)) return "";
  let k = KEY_NAMES[e.key] || e.key;
  if (k.length === 1) k = k.toUpperCase();
  return [e.ctrlKey || e.metaKey ? "Ctrl" : "", e.altKey ? "Alt" : "", e.shiftKey ? "Shift" : "", k].filter(Boolean).join("+");
}

const effectiveKey = (s) => (uiPref("shortcuts") || {})[s.id] ?? s.key;

function findConflict(id, combo) {
  return SHORTCUTS.find((s) => s.id !== id && effectiveKey(s) === combo);
}

function focusSearch() {
  const el = $("#search");
  el.focus(); el.select();
}

function goScreen(name) {
  name === "all" ? setFilter("all", "") : setFilter("state", { queue: "unfinished", active: "active", completed: "finished" }[name]);
}

let recording = null;

function initShortcuts() {
  document.addEventListener("keydown", (e) => {
    if (recording) {
      e.preventDefault(); e.stopPropagation();
      const combo = comboOf(e);
      if (e.key === "Escape") { recording.done(); return; }
      if (!combo || (combo.length === 1 && !/^F\d+$/.test(combo) && !/^(Delete|Enter|Space)$/.test(combo) && !e.ctrlKey && !e.altKey)) return;
      const clash = findConflict(recording.id, combo);
      if (clash) { toast(t("sc_conflict", { n: t(clash.label) }), true); return; }
      const next = { ...(uiPref("shortcuts") || {}), [recording.id]: combo };
      setUiPref("shortcuts", next);
      recording.done();
      return;
    }
    if (e.key === "Escape") { hideMenu(); $("#pop").hidden = true; return; }
    const combo = comboOf(e);
    if (!combo) return;
    const hit = SHORTCUTS.find((s) => effectiveKey(s) === combo);
    if (!hit) return;
    const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName);
    const modal = document.querySelector("dialog[open]");
    if (hit.plain && (typing || modal)) return;          // plain keys must not steal typing
    if (modal && hit.id !== "keys") return;
    e.preventDefault();
    hit.run();
  });
}

/* ---------------- cheat sheet & editor ---------------- */

function renderKeysInto(box) {
  const groups = [...new Set(SHORTCUTS.map((s) => s.g))];
  const custom = uiPref("shortcuts") || {};
  box.innerHTML = `<div class="key-grid">${groups.map((g) => `<div class="kg">${esc(t(g))}</div>` +
    SHORTCUTS.filter((s) => s.g === g).map((s) => `<span class="kl">${esc(t(s.label))}</span><kbd data-kbd="${s.id}">${esc(effectiveKey(s))}</kbd><span><button type="button" data-rec="${s.id}">${esc(t("sc_change"))}</button>${custom[s.id] ? `<button type="button" data-reset="${s.id}">${esc(t("sc_reset"))}</button>` : ""}</span>`).join("")).join("")}</div>`;
  box.onclick = (e) => {
    const r = e.target.closest("[data-rec]"), z = e.target.closest("[data-reset]");
    if (z) {
      const next = { ...custom }; delete next[z.dataset.reset];
      setUiPref("shortcuts", next); renderKeysInto(box);
    } else if (r) {
      const k = $(`[data-kbd="${r.dataset.rec}"]`, box);
      k.textContent = t("sc_press"); k.classList.add("rec");
      recording = { id: r.dataset.rec, done: () => { recording = null; renderKeysInto(box); } };
    }
  };
}

function openKeys() {
  $("#keys-body").innerHTML = `<h2 class="dlg-title">${icon("keyboard")} ${esc(t("sc_title"))}</h2><p class="dlg-sub">${esc(t("sc_hint"))}</p><div id="keys-list"></div>
    <div class="dlg-actions"><button class="ghost" type="button" id="keys-reset">${esc(t("sc_reset_all"))}</button><button class="primary" type="button" id="keys-close">${esc(t("close"))}</button></div>`;
  renderKeysInto($("#keys-list"));
  $("#keys-reset").onclick = () => { setUiPref("shortcuts", {}); renderKeysInto($("#keys-list")); };
  $("#keys-close").onclick = () => { recording = null; closeDialog($("#dlg-keys")); };
  openDialog($("#dlg-keys"));
}
