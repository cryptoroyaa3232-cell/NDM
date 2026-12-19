"use strict";

/* System-wide shortcuts (desktop): the "Global hotkeys" page of the settings. The backend validates and registers
   them; this page records the keys and shows which ones the system accepted. */

const GHK_ACTIONS = ["show", "add", "pause_all", "resume_all"];
const GHK_DEFAULTS = { show: "Ctrl+Alt+Shift+N", add: "Ctrl+Alt+Shift+A", pause_all: "Ctrl+Alt+Shift+P", resume_all: "Ctrl+Alt+Shift+R" };

/** `KeyboardEvent` → `Ctrl+Alt+N`, or null while only modifiers are down / the key is not supported. */
function ghkFromEvent(e) {
  const c = e.code;
  let key = null;
  if (/^Key[A-Z]$/.test(c)) key = c.slice(3);
  else if (/^Digit[0-9]$/.test(c)) key = c.slice(5);
  else if (/^F([1-9]|1[0-9]|2[0-4])$/.test(c)) key = c;
  else key = { Space: "Space", Enter: "Enter", Tab: "Tab", Escape: "Esc", Backspace: "Backspace", Insert: "Insert", Delete: "Delete", Home: "Home", End: "End",
    PageUp: "PageUp", PageDown: "PageDown", ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right" }[c] || null;
  if (!key) return null;
  const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super"].filter(Boolean);
  return [...mods, key].join("+");
}

/** The same rule as the backend: two modifiers, or one modifier with a function key. */
function ghkAllowed(acc) {
  const parts = acc.split("+");
  const key = parts.pop();
  const isF = /^F\d+$/.test(key);
  return parts.length >= 2 || (parts.length === 1 && isF);
}

async function renderHotkeysPane(pane, title) {
  const s = state.settings;
  const cfg = s.global_hotkeys || { enabled: false, keys: { ...GHK_DEFAULTS } };
  const draft = { enabled: !!cfg.enabled, keys: { ...cfg.keys } };
  let status = [];
  try { const v = await invoke("hotkeys_status"); status = (v && v.items) || []; } catch { /* no status */ }
  const stat = (a) => status.find((x) => x.action === a);

  const paint = () => {
    pane.innerHTML = `${title("opt_ghk")}
      <p class="dlg-sub">${esc(t("ghk_hint"))}</p>
      ${toggleRow("ghk-on", t("ghk_enable"), "", draft.enabled)}
      ${GHK_ACTIONS.map((a) => {
        const st = stat(a);
        const badge = draft.enabled && st && st.accelerator === draft.keys[a]
          ? `<span class="badge ${st.ok ? "ok" : "err"}" title="${esc(st.error || "")}">${esc(st.ok ? t("ghk_ok") : t("ghk_fail", { why: st.error || t("ghk_taken_hint") }))}</span>` : "";
        return `<div class="row-s"><span class="row-title">${esc(t("ghk_" + a))}</span>
          <span style="display:flex;gap:8px;align-items:center">${badge}<input class="ghk-key ltr" id="ghk-${a}" type="text" readonly dir="ltr" value="${esc(draft.keys[a] || "")}" placeholder="${esc(t("ghk_none"))}" aria-label="${esc(t("ghk_" + a))}" style="inline-size:190px;text-align:center">
          <button type="button" class="ghost" data-ghk-clear="${a}" title="${esc(t("ghk_clear"))}" aria-label="${esc(t("ghk_clear"))}">${icon("x")}</button></span></div>`;
      }).join("")}
      <div class="dlg-actions" style="margin-block-start:10px"><button type="button" class="ghost" id="ghk-reset">${esc(t("ghk_reset"))}</button><button type="button" class="primary" id="ghk-save">${esc(t("save"))}</button></div>`;

    $("#ghk-on", pane).onchange = (e) => { draft.enabled = e.target.checked; paint(); };
    $$("[data-ghk-clear]", pane).forEach((b) => { b.onclick = () => { delete draft.keys[b.dataset.ghkClear]; paint(); }; });
    $("#ghk-reset", pane).onclick = () => { draft.keys = { ...GHK_DEFAULTS }; paint(); };
    GHK_ACTIONS.forEach((a) => {
      const input = $(`#ghk-${a}`, pane);
      input.onfocus = () => { input.dataset.prev = input.value; input.value = ""; input.placeholder = t("ghk_press"); };
      input.onblur = () => { input.value = draft.keys[a] || ""; input.placeholder = t("ghk_none"); };
      input.onkeydown = (e) => {
        if (e.key === "Tab") return; // keep keyboard navigation working
        e.preventDefault(); e.stopPropagation();
        const acc = ghkFromEvent(e);
        if (!acc) return;
        if (!ghkAllowed(acc)) return toast(t("ghk_invalid"), true);
        const other = GHK_ACTIONS.find((x) => x !== a && draft.keys[x] === acc);
        if (other) return toast(t("ghk_dup"), true);
        draft.keys[a] = acc;
        input.value = acc;
        input.blur();
      };
    });
    $("#ghk-save", pane).onclick = async () => {
      const ok = await saveSettings({ global_hotkeys: { enabled: draft.enabled, keys: draft.keys } });
      if (!ok) return;
      try { const v = await invoke("hotkeys_status"); status = (v && v.items) || []; } catch { status = []; }
      const failed = status.filter((x) => !x.ok);
      toast(failed.length ? t("ghk_fail", { why: failed.map((x) => x.accelerator).join("، ") }) : t("ghk_saved"), failed.length > 0);
      const saved = state.settings.global_hotkeys;
      if (saved) { draft.enabled = saved.enabled; draft.keys = { ...saved.keys }; }
      paint();
    };
  };
  paint();
}
