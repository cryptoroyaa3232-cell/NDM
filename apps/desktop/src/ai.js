"use strict";
/* Nova AI for Windows: optional helpers powered by Google Gemini with the user's own API key.
   Without a key nothing is sent. The key is typed once, checked, and kept in Windows Credential Manager by the
   app; this page never gets it back. Anything the AI proposes to change needs the user's confirmation. */

const aiOn = () => (state.settings.ui || {}).aiOn === true;
const aiModel = () => (state.settings.ui || {}).aiModel || "";
const aiShare = () => (state.settings.ui || {}).aiShare === true;
const aiModels = () => (state.settings.ui || {}).aiModels || [];
let aiKeyPresent = false;
let aiSeq = 0;
const aiRid = () => `r${Date.now().toString(36)}${++aiSeq}`;
const aiConnected = () => aiOn() && aiKeyPresent && !!aiModel();
const aiErr = (status) => (t("ai_err_" + status) !== "ai_err_" + status ? t("ai_err_" + status) : t("ai_err_bad_request"));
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

async function aiRefreshKey() {
  try { aiKeyPresent = !!(await invoke("ai_key_has")); } catch { aiKeyPresent = false; }
}

/** One AI call. Always resolves to {ok, data} or {ok:false, status, message}; the key is never part of it. */
async function aiCall(cmd, args, rid = aiRid()) {
  try { return await invoke("ai_call", { cmd, args: { model: aiModel(), lang: state.lang, request_id: rid, ...args } }); }
  catch (e) {
    return {
      ok: false,
      status: e && e.code === "timeout" ? "timeout" : "network_error",
      message: String(e && (e.message || e.message_fa) || errText(e)),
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

/** What the AI may see: the user's list only when allowed; links lose passwords and query strings in the core. */
const taskInfo = (x) => ({ id: x.id, title: x.title, url: x.source_url, status: x.status, progress: x.progress || 0, downloaded: x.downloaded || 0, total: x.total ?? null, speed: x.speed || 0, error: x.error ? errText(x.error) : null });
function aiContext() {
  if (!aiShare()) return undefined;
  const s = state.settings;
  return { downloads: [...state.tasks.values()].slice(0, 60).map(taskInfo), settings: { connections: s.connections, max_concurrent: s.max_concurrent, speed_limit_kbps: s.speed_limit_kbps, max_retries: s.max_retries } };
}

/** A change the AI proposed. It runs only after the user presses OK. */
function aiConfirmAction(a, after = () => {}) {
  const task = a.id ? state.tasks.get(a.id) : null;
  const what = a.kind.startsWith("set_") ? `${t("ai_act_" + a.kind)}: ${a.value}` : `${t("ai_act_" + a.kind)}${task ? `: ${task.title}` : ""}`;
  $("#ai-confirm-body").innerHTML = `<h2 class="dlg-title">${icon("sparkle")} ${esc(t("ai_action_confirm"))}</h2><p class="dlg-sub" dir="auto">${esc(a.label)}<br><b>${esc(what)}</b></p>${dlgBtns(btn("aa-no", "ghost", t("cancel")), btn("aa-yes", a.kind === "remove_from_list" ? "danger" : "primary", t("ok"), "check"))}`;
  openDialog($("#dlg-ai-confirm"));
  $("#aa-no").onclick = () => closeDialog($("#dlg-ai-confirm"));
  $("#aa-yes").onclick = async () => {
    closeDialog($("#dlg-ai-confirm"));
    try {
      if (a.kind === "pause" || a.kind === "resume") await taskAction(a.id, a.kind);
      else if (a.kind === "remove_from_list") await taskAction(a.id, "remove");
      else if (a.kind === "set_speed_limit_kbps") await saveSettings({ speed_limit_kbps: a.value });
      else if (a.kind === "set_connections") await saveSettings({ connections: a.value });
      else if (a.kind === "set_max_concurrent") await saveSettings({ max_concurrent: a.value });
      toast(t("ai_done")); after();
    } catch (e) { toast(errText(e), true); }
  };
}
const aiActionButtons = (actions) => (actions || []).map((a, i) => `<button type="button" class="ghost ai-act" data-i="${i}">${icon("check")}<span dir="auto">${esc(a.label)}</span></button>`).join("");

/* ---------------- settings tab: AI & Intelligence → Google Gemini ---------------- */

async function renderAiPane(pane) {
  await aiRefreshKey();
  const ui = state.settings.ui || {};
  const st = !aiKeyPresent ? "none" : ui.aiStatus || "connected";
  pane.innerHTML = `<h3 class="dlg-title">${esc(t("opt_ai"))}</h3>
    ${toggleRow("ai-on", t("ai_on"), t("set_ai_d"), aiOn())}
    <div class="ai-box"><div class="row-s"><span class="row-title">${esc(t("ai_provider"))}</span><b>Google Gemini</b></div>
      <p class="row-desc" style="max-inline-size:none">${esc(t("ai_cost"))}</p>
      <label class="chk"><input type="checkbox" id="ai-ack" ${ui.aiAck ? "checked" : ""}><span>${esc(t("ai_ack"))}</span></label>
      <div class="row-s"><span class="row-title">${esc(t("ai_key"))}</span><div style="display:flex;gap:8px;flex:1;max-inline-size:420px"><input id="ai-key" type="password" dir="ltr" autocomplete="off" spellcheck="false" placeholder="${esc(aiKeyPresent ? "••••••••••••" : "AIza…")}" style="flex:1"><button class="ghost" type="button" id="ai-eye">${esc(t("ai_show"))}</button></div></div>
      <p class="row-desc"><a href="https://aistudio.google.com/api-keys" target="_blank" rel="noopener" id="ai-link">${esc(t("ai_get_key"))}</a></p>
      <div class="dlg-actions" style="justify-content:flex-start">${btn("ai-verify", "primary", t("ai_verify"), "check")}${aiKeyPresent ? btn("ai-del", "danger", t("ai_delete_key"), "trash") : ""}</div>
      <div class="row-s"><span class="row-title">${esc(t("ai_status"))}</span><span class="pill ${st === "connected" ? "ok" : st === "none" ? "" : "off"}">${esc(t("ai_status_" + st))}</span></div>
      <p id="ai-msg" class="msg-line" hidden></p></div>
    ${aiModels().length ? `<div class="row-s"><span class="row-title">${esc(t("ai_model"))}</span>${selectHtml("ai-model", aiModels().map((m) => [m.id, m.name || m.id]), aiModel())}</div>` : ""}
    ${toggleRow("ai-share", t("ai_share"), t("ai_share_d"), aiShare())}
    <p class="row-desc" style="max-inline-size:none">${esc(t("ai_privacy"))}</p>${dlgBtns(btn("op-close", "primary", t("close")))}`;
  const q = (s) => $(s, pane);
  q("#op-close").onclick = () => closeDialog($("#dlg-opts"));
  const key = q("#ai-key"), ack = q("#ai-ack"), ver = q("#ai-verify"), msg = q("#ai-msg");
  const refresh = () => { ver.disabled = !(ack.checked && key.value.trim().length >= 8); };
  ack.onchange = async () => { await setUiPref("aiAck", ack.checked); refresh(); };
  key.oninput = refresh; refresh();
  q("#ai-eye").onclick = (e) => { const show = key.type === "password"; key.type = show ? "text" : "password"; e.currentTarget.textContent = t(show ? "ai_hide" : "ai_show"); };
  q("#ai-on").onchange = (e) => setUiPref("aiOn", e.target.checked);
  q("#ai-share").onchange = (e) => setUiPref("aiShare", e.target.checked);
  const model = q("#ai-model");
  if (model) model.onchange = (e) => setUiPref("aiModel", e.target.value);
  ver.onclick = async () => {
    const typed = key.value.trim();
    ver.disabled = true; msg.hidden = false; msg.className = "msg-line"; msg.textContent = t("ai_checking");
    let r;
    try { r = await invoke("ai_call", { cmd: "ai_verify", args: { api_key: typed, request_id: aiRid() } }); } catch (e) {
      r = {
        ok: false,
        status: e && e.code === "timeout" ? "timeout" : "network_error",
        message: String(e && (e.message || e.message_fa) || errText(e)),
      };
    }
    const status = r.ok ? r.data.status : r.status;
    if (r.ok && status === "connected") {
      try { await invoke("ai_key_save", { key: typed }); } catch (e) { msg.className = "msg-line bad"; msg.textContent = `${t("ai_store_failed")} ${errText(e)}`; refresh(); return; }
      const models = r.data.models || [];
      await setUiPref("aiModels", models);
      await setUiPref("aiModel", models.some((m) => m.id === aiModel()) ? aiModel() : r.data.default_model || (models[0] && models[0].id) || "");
      await setUiPref("aiStatus", "connected"); await setUiPref("aiOn", true);
      key.value = "";
      toast(t("ai_connected"));
    } else {
      msg.className = "msg-line bad"; msg.textContent = aiErrorText({ status, message: (r.ok ? r.data.message : r.message) || "" });   // stays visible: the pane is not redrawn
      if (aiKeyPresent) await setUiPref("aiStatus", status);
      refresh();
      return;
    }
    renderAiPane(pane);
  };
  const del = q("#ai-del");
  if (del) del.onclick = () => {
    $("#ai-confirm-body").innerHTML = `<h2 class="dlg-title">${icon("trash")} ${esc(t("ai_delete_title"))}</h2><p class="dlg-sub">${esc(t("ai_delete_text"))}</p>${dlgBtns(btn("ad-no", "ghost", t("cancel")), btn("ad-yes", "danger", t("ai_delete_key"), "trash"))}`;
    openDialog($("#dlg-ai-confirm"));
    $("#ad-no").onclick = () => closeDialog($("#dlg-ai-confirm"));
    $("#ad-yes").onclick = async () => {
      closeDialog($("#dlg-ai-confirm"));
      try { await invoke("ai_key_delete"); } catch (e) { toast(errText(e), true); return; }
      await setUiPref("aiStatus", ""); await setUiPref("aiModels", []); await setUiPref("aiModel", ""); await setUiPref("aiOn", false);
      try { localStorage.removeItem(AI_HIST_KEY); } catch { /* nothing stored */ }
      aiKeyPresent = false; renderAiPane(pane); toast(t("ai_deleted"));
    };
  };
}

/* ---------------- chat window ---------------- */

const AI_HIST_KEY = "ndm_ai_history_w";
const aiLoadHist = () => { try { return JSON.parse(localStorage.getItem(AI_HIST_KEY) || "[]"); } catch { return []; } };
const aiSaveHist = (h) => { try { localStorage.setItem(AI_HIST_KEY, JSON.stringify(h.slice(-40))); } catch { /* storage off: the chat still works */ } };

async function openAiChat() {
  await aiRefreshKey();
  if (!aiConnected()) {
    $("#ai-confirm-body").innerHTML = `<h2 class="dlg-title">${icon("sparkle")} ${esc(t("ai_title"))}</h2><p class="dlg-sub">${esc(t("ai_setup_needed"))}</p>${dlgBtns(btn("ais-no", "ghost", t("close")), btn("ais-go", "primary", t("ai_open_settings"), "gear"))}`;
    openDialog($("#dlg-ai-confirm"));
    $("#ais-no").onclick = () => closeDialog($("#dlg-ai-confirm"));
    $("#ais-go").onclick = () => { closeDialog($("#dlg-ai-confirm")); openOptions("ai"); };
    return;
  }
  let hist = aiLoadHist().filter((m) => m && (m.role === "user" || m.role === "model") && typeof m.text === "string").slice(-40);
  let busyId = "";
  let epoch = 0;
  let disposed = false;
  $("#ai-body").innerHTML = `<div class="ai-head"><h2 class="dlg-title">${icon("sparkle")} ${esc(t("ai_title"))}</h2><button type="button" class="ghost" id="ai-clear">${icon("trash")}<span>${esc(t("ai_clear"))}</span></button></div>
    <div id="ai-log" class="ai-log"></div>
    <div id="ai-busy" class="msg-line busy" hidden>${esc(t("ai_thinking"))} <button type="button" class="ghost" id="ai-stop">${esc(t("ai_stop"))}</button></div>
    <div class="ai-in"><textarea id="ai-text" rows="2" dir="auto" placeholder="${esc(t("ai_ph"))}"></textarea>${btn("ai-send", "primary", t("ai_send"), "check")}</div>
    <p class="row-desc ai-note" style="max-inline-size:none">${esc(t(aiShare() ? "ai_note_shared" : "ai_note_private"))}</p>
    ${dlgBtns(btn("ai-close", "ghost", t("close")))}`;
  openDialog($("#dlg-ai"));
  const dialog = $("#dlg-ai");
  dialog.addEventListener("cancel", (e) => {
    e.preventDefault();
    if (!disposed) {
      disposed = true;
      cancelActive();
      closeDialog(dialog);
    }
  });
  dialog.addEventListener("close", () => {
    if (!disposed) {
      disposed = true;
      cancelActive();
    }
  });
  const log = $("#ai-log"), input = $("#ai-text"), busyBox = $("#ai-busy");
  const sendButton = $("#ai-send"), stopButton = $("#ai-stop");
  const setBusy = (on) => { busyBox.hidden = !on; sendButton.disabled = on; stopButton.disabled = !on; };
  const draw = () => {
    if (!hist.length) {
      log.innerHTML = `<p class="note">${esc(t("ai_hello"))}</p><div class="chips">${[1, 2, 3, 4].map((i) => `<button type="button" class="chip pick" data-q="${i}">${esc(t("ai_q" + i))}</button>`).join("")}</div>`;
      return;
    }
    log.innerHTML = hist.map((m, i) => {
      const actions = !m.err && Array.isArray(m.actions) && m.actions.length
        ? `<div class="ai-actions">${aiActionButtons(m.actions)}</div>`
        : "";
      const retry = m.err && m.retry && i === hist.length - 1
        ? `<button type="button" class="ghost" data-ai-retry="1">${esc(t("ai_retry"))}</button>`
        : "";
      return `<div class="msg ${m.role}${m.err ? " err" : ""}" data-message-index="${i}" dir="auto">${esc(m.text)}${actions}${retry}</div>`;
    }).join("");
    log.scrollTop = log.scrollHeight;
  };
  const persist = () => aiSaveHist(hist);
  const cancelActive = () => {
    const active = busyId;
    if (!active) return;
    busyId = "";
    epoch++;
    setBusy(false);
    invoke("ai_call", { cmd: "ai_cancel", args: { request_id: active } }).catch(() => {});
  };
  const send = async (text) => {
    if (busyId || disposed) return;
    if (text) {
      hist.push({ role: "user", text });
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
      result = { ok: false, status: "network_error", message: errText(e) };
    } finally {
      if (busyId === requestId) {
        busyId = "";
        setBusy(false);
      }
    }
    if (disposed || requestEpoch !== epoch) return;
    if (result && result.ok && typeof result.data?.reply === "string" && result.data.reply.trim()) {
      hist.push({ role: "model", text: result.data.reply.trim(), actions: Array.isArray(result.data.actions) ? result.data.actions : [] });
    } else {
      const failure = result && result.ok
        ? { status: "bad_answer", message: "The service returned an empty answer" }
        : result || { status: "network_error", message: "" };
      hist.push({
        role: "model",
        err: true,
        text: aiErrorText(failure),
        retry: !["cancelled", "invalid_key"].includes(failure.status),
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
    send(value);
  };
  sendButton.onclick = submit;
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      submit();
    }
  });
  stopButton.onclick = () => {
    if (!busyId) return;
    stopButton.disabled = true;
    invoke("ai_call", { cmd: "ai_cancel", args: { request_id: busyId } }).catch(() => { if (!disposed) stopButton.disabled = false; });
  };
  $("#ai-clear").onclick = () => {
    cancelActive();
    hist = [];
    persist();
    draw();
    toast(t("ai_cleared"));
  };
  const closeChat = () => {
    if (disposed) return;
    disposed = true;
    cancelActive();
    closeDialog($("#dlg-ai"));
  };
  $("#ai-close").onclick = closeChat;
  log.onclick = (e) => {
    const quick = e.target.closest("[data-q]");
    if (quick) return send(t("ai_q" + quick.dataset.q));
    if (e.target.closest("[data-ai-retry]")) return send("");
    const actionButton = e.target.closest(".ai-act");
    if (actionButton) {
      const message = e.target.closest("[data-message-index]");
      const item = message && hist[Number(message.dataset.messageIndex)];
      const action = item && item.actions && item.actions[Number(actionButton.dataset.i)];
      if (action) aiConfirmAction(action);
    }
  };
  setBusy(false);
  draw();
  setTimeout(() => input.focus(), 60);
}

/* ---------------- one download, suggestions, duplicates ---------------- */

async function aiTaskHelp(task) {
  await aiRefreshKey();
  if (!aiConnected()) return openAiChat();
  const rid = aiRid();
  $("#ai-help-body").innerHTML = `<h2 class="dlg-title">${icon("sparkle")} ${esc(t("ai_ask_download"))}</h2><p class="dlg-sub" dir="auto">${esc(task.title)}</p><div id="th" class="msg-line busy">${esc(t("ai_thinking"))}</div>${dlgBtns(btn("th-close", "ghost", t("close")))}`;
  openDialog($("#dlg-ai-help"));
  $("#th-close").onclick = () => { invoke("ai_call", { cmd: "ai_cancel", args: { request_id: rid } }).catch(() => {}); closeDialog($("#dlg-ai-help")); };
  const r = await aiCall("ai_task", { task: taskInfo(task), settings: (aiContext() || {}).settings }, rid);
  const box = $("#th");
  if (!box) return;
  if (!r.ok) { box.className = "msg-line bad"; box.textContent = aiErrorText(r); return; }
  box.className = "";
  box.innerHTML = `<p dir="auto">${esc(r.data.explanation)}</p>${r.data.steps.length ? `<div class="opt-group-title">${esc(t("ai_steps"))}</div><ol class="steps" dir="auto">${r.data.steps.map((x) => `<li>${esc(x)}</li>`).join("")}</ol>` : ""}<div class="ai-actions">${aiActionButtons(r.data.actions)}</div>`;
  box.onclick = (e) => { const a = e.target.closest(".ai-act"); if (a) aiConfirmAction(r.data.actions[Number(a.dataset.i)]); };
}

async function aiSuggest(tasks) {
  await aiRefreshKey();
  if (!aiConnected()) return openAiChat();
  const rid = aiRid();
  $("#ai-help-body").innerHTML = `<h2 class="dlg-title">${icon("sparkle")} ${esc(t("ai_suggest"))}</h2><div id="sg" class="msg-line busy">${esc(t("ai_thinking"))}</div>${dlgBtns(btn("th-close", "ghost", t("close")))}`;
  openDialog($("#dlg-ai-help"));
  $("#th-close").onclick = () => { invoke("ai_call", { cmd: "ai_cancel", args: { request_id: rid } }).catch(() => {}); closeDialog($("#dlg-ai-help")); };
  const r = await aiCall("ai_categorize", { items: tasks.slice(0, 40).map((x) => ({ id: x.id, name: x.title, url: x.source_url, size: x.total ?? null })) }, rid);
  const box = $("#sg");
  if (!box) return;
  if (!r.ok) { box.className = "msg-line bad"; box.textContent = aiErrorText(r); return; }
  box.className = "";
  box.innerHTML = r.data.map((x) => `<div class="sg-row"><b dir="auto">${esc(x.suggested_name)}</b><span class="chip">${esc(t("cat_" + x.category))}</span><span class="ltr sg-f">${esc(x.folder || "")}</span><button type="button" class="ghost" data-copy="${esc(x.suggested_name)}">${esc(t("ai_copy_name"))}</button></div>`).join("") || `<p class="note">${esc(t("dup_none"))}</p>`;
  box.onclick = (e) => { const b = e.target.closest("[data-copy]"); if (b) { copyText(b.dataset.copy); } };
}

/** Duplicates are found on this computer; nothing is sent. */
async function aiDuplicates() {
  let groups = [];
  try {
    const r = await invoke("ai_call", { cmd: "ai_duplicates", args: { items: [...state.tasks.values()].map((x) => ({ id: x.id, title: x.title, url: x.source_url, size: x.total ?? null })) } });
    groups = (r && r.ok && r.data) || [];
  } catch { groups = []; }
  $("#ai-help-body").innerHTML = `<h2 class="dlg-title">${icon("copy")} ${esc(t("dup_find"))}</h2>${groups.length ? groups.map((g, i) => `<div class="sg-row"><span class="chip">${esc(t("dup_" + g.reason))}</span><b dir="auto">${esc(g.ids.map((id) => (state.tasks.get(id) || {}).title).filter(Boolean).join(" ، "))}</b><button type="button" class="ghost" data-g="${i}">${esc(t("dup_select"))}</button></div>`).join("") : `<p class="note">${esc(t("dup_none"))}</p>`}${dlgBtns(btn("th-close", "ghost", t("close")))}`;
  openDialog($("#dlg-ai-help"));
  $("#th-close").onclick = () => closeDialog($("#dlg-ai-help"));
  $("#ai-help-body").onclick = (e) => {
    const b = e.target.closest("[data-g]"); if (!b) return;
    state.selected = new Set(groups[Number(b.dataset.g)].ids.filter((id) => state.tasks.has(id)));
    closeDialog($("#dlg-ai-help")); refreshSelection();
  };
}

/* ---------------- the file dialog: local checks always, AI analysis on request ---------------- */

async function aiLinkBlock(result) {
  const box = $("#fi-ai");
  if (!box) return;
  let signals = [];
  try { const r = await invoke("ai_call", { cmd: "ai_link_signals", args: { url: result.url } }); signals = (r && r.ok && r.data) || []; } catch { signals = []; }
  await aiRefreshKey();
  box.innerHTML = `${signals.length ? `<div class="chips"><span class="row-desc">${esc(t("ai_local_checks"))}</span>${sigChips(signals)}</div>` : ""}${aiConnected() ? btn("fi-ai-run", "ghost", t("ai_analyze"), "sparkle") : ""}<div id="fi-ai-out" class="ai-card" hidden></div>`;
  const run = $("#fi-ai-run");
  if (!run) return;
  run.onclick = async () => {
    const out = $("#fi-ai-out");
    run.disabled = true; out.hidden = false; out.textContent = t("ai_thinking");
    const r = await aiCall("ai_link", { url: result.url, probe: { name: result.name, size: result.size ?? null, mime: "" } });
    run.disabled = false;
    if (!out.isConnected) return;
    if (!r.ok) { out.innerHTML = `<span class="bad">${esc(aiErrorText(r))}</span>`; return; }
    const d = r.data;
    out.innerHTML = `<div>${riskChip(d.risk)}<span class="chip">${esc(t("cat_" + d.category))}</span></div><b dir="auto">${esc(d.suggested_name)}</b>
      ${d.reasons.length ? `<ul class="steps" dir="auto">${d.reasons.map((x) => `<li>${esc(x)}</li>`).join("")}</ul>` : ""}${d.note ? `<p class="row-desc" dir="auto">${esc(d.note)}</p>` : ""}
      <p class="row-desc">${esc(t("ai_no_guarantee"))}</p>${btn("ai-use", "primary", t("ai_use_suggestion"), "check")}`;
    $("#ai-use").onclick = () => {
      const name = $("#fi-name"); if (name && d.suggested_name) name.value = d.suggested_name;
      const sel = $("#fi-dir");
      if (sel && d.folder) {
        // the suggested folder goes inside the folder this kind of file would go to anyway
        const dir = `${defaultDirFor(d.suggested_name || result.name).replace(/[\\/]+$/, "")}\\${d.folder.replace(/\//g, "\\")}`;
        if (![...sel.options].some((o) => o.value === dir)) sel.insertAdjacentHTML("beforeend", `<option value="${esc(dir)}">${esc(dir)}</option>`);
        sel.value = dir;
      }
      toast(t("ai_done"));
    };
  };
}
