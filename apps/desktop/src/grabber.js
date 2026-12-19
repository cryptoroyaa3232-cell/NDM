"use strict";

/* Site grabber: walks a site from a start page and lists the files it links to; the person ticks the ones to
   download and they join the queue. The walk runs in the backend; this file starts it, polls its progress and
   shows the result. */

const GRAB_KINDS = ["image", "video", "audio", "document", "archive", "program", "other"];
const GRAB_EXT = {
  image: "jpg jpeg png gif webp bmp svg avif tif tiff heic",
  video: "mp4 mkv avi mov webm flv wmv m4v ts 3gp mpg mpeg ogv",
  audio: "mp3 m4a aac flac wav ogg opus wma aiff mka",
  document: "pdf doc docx xls xlsx ppt pptx txt epub csv rtf odt mobi",
  archive: "zip rar 7z tar gz bz2 xz iso cab tgz zst",
  program: "exe msi apk dmg deb rpm appimage msix pkg jar",
};
const GRAB_ICON = { image: "image", video: "video", audio: "audio", document: "doc", archive: "archive", program: "app", other: "file" };
const GRAB_COLOR = { image: "image", video: "video", audio: "audio", document: "doc", archive: "archive", program: "app", other: "other" };
const GRAB_SHOW_MAX = 500; // rows drawn at once; the filter narrows a longer list

let grabRun = null; // { id, timer, files, kind, filter, selected }

function grabStopPolling() {
  if (grabRun && grabRun.timer) { clearTimeout(grabRun.timer); grabRun.timer = 0; }
}

async function grabDiscard() {
  if (!grabRun) return;
  grabStopPolling();
  const id = grabRun.id;
  grabRun = null;
  if (id) { try { await invoke("grab_forget", { id }); } catch { /* already gone */ } }
}

function openGrabber(prefill = "") {
  grabDiscard();
  const chips = GRAB_KINDS.slice(0, 6).map((k) => `<button type="button" class="chip-btn" data-gk="${k}" aria-pressed="false">${esc(t("grab_k_" + k))}</button>`).join("");
  $("#grab-body").innerHTML = `<h2 class="dlg-title">${icon("globe")} ${esc(t("tb_grab"))}</h2>
    <p class="dlg-sub">${esc(t("grab_hint"))}</p>
    <div style="display:flex;gap:8px"><input id="gr-url" type="text" dir="ltr" inputmode="url" spellcheck="false" placeholder="https://" value="${esc(prefill)}" aria-label="${esc(t("grab_url"))}"></div>
    <div class="row-s"><span class="row-title">${esc(t("grab_depth"))}</span>${selectHtml("gr-depth", [0, 1, 2, 3, 4, 5].map((n) => [n, n === 0 ? t("grab_depth_0") : t("grab_depth_n", { n: num(n, 0) })]), 2)}</div>
    <div class="row-s"><span class="row-title">${esc(t("grab_scope"))}</span>${selectHtml("gr-scope", [["host", t("grab_scope_host")], ["folder", t("grab_scope_folder")], ["domain", t("grab_scope_domain")], ["any", t("grab_scope_any")]], "host")}</div>
    <div class="row-s" style="align-items:flex-start"><span class="row-title">${esc(t("grab_types"))}</span>
      <div style="display:flex;flex-wrap:wrap;gap:6px;justify-content:flex-end;max-inline-size:70%"><button type="button" class="chip-btn on" id="gr-all" aria-pressed="true">${esc(t("grab_k_all"))}</button>${chips}</div></div>
    <div class="row-s"><span class="row-title">${esc(t("grab_custom"))}</span><input id="gr-ext" type="text" dir="ltr" spellcheck="false" placeholder="torrent srt vtt" style="inline-size:200px"></div>
    <div class="row-s"><span class="row-title">${esc(t("grab_max_pages"))}</span><input id="gr-pages" type="number" min="1" max="2000" value="200" style="inline-size:100px"></div>
    ${toggleRow("gr-robots", t("grab_robots"), "", true)}${toggleRow("gr-hosts", t("grab_other_hosts"), "", true)}
    <p class="note">${esc(t("grab_polite"))}</p>
    ${dlgBtns(btn("gr-cancel", "ghost", t("cancel")), btn("gr-go", "primary", t("grab_start"), "search"))}`;
  openDialog($("#dlg-grab"));
  const all = $("#gr-all"), kinds = $$("[data-gk]");
  const sync = () => { const any = kinds.some((c) => c.classList.contains("on")); all.classList.toggle("on", !any); all.setAttribute("aria-pressed", String(!any)); };
  all.onclick = () => { kinds.forEach((c) => { c.classList.remove("on"); c.setAttribute("aria-pressed", "false"); }); sync(); };
  kinds.forEach((c) => { c.onclick = () => { c.classList.toggle("on"); c.setAttribute("aria-pressed", String(c.classList.contains("on"))); sync(); }; });
  $("#gr-cancel").onclick = () => closeDialog($("#dlg-grab"));
  $("#gr-go").onclick = () => grabStart();
  $("#gr-url").addEventListener("keydown", (e) => { if (e.key === "Enter") grabStart(); });
  setTimeout(() => $("#gr-url") && $("#gr-url").focus(), 60);
}

function grabCollectOptions() {
  const exts = new Set();
  $$("[data-gk].on").forEach((c) => (GRAB_EXT[c.dataset.gk] || "").split(" ").forEach((e) => e && exts.add(e)));
  $("#gr-ext").value.split(/[\s,;]+/).forEach((e) => { e = e.replace(/^\./, "").toLowerCase(); if (e) exts.add(e); });
  return {
    start_url: $("#gr-url").value.trim(),
    max_depth: Number($("#gr-depth").value),
    scope: $("#gr-scope").value,
    extensions: [...exts],
    max_pages: Math.max(1, Math.min(2000, Number($("#gr-pages").value) || 200)),
    respect_robots: $("#gr-robots").checked,
    files_any_host: $("#gr-hosts").checked,
  };
}

async function grabStart() {
  const options = grabCollectOptions();
  if (!/^https?:\/\//i.test(options.start_url)) return toast(t("err_empty_url"), true);
  $("#gr-go").disabled = true;
  let id;
  try { id = await invoke("grab_start", { options }); } catch (e) { $("#gr-go").disabled = false; return toast(errText(e), true); }
  grabRun = { id, timer: 0, files: [], kind: "all", filter: "", selected: new Set(), options };
  grabRenderRunning();
  grabPoll();
}

function grabRenderRunning() {
  $("#grab-body").innerHTML = `<h2 class="dlg-title">${icon("globe")} ${esc(t("grab_running"))}</h2>
    <p class="dlg-sub ltr" id="gp-current" style="word-break:break-all;min-block-size:1.4em"></p>
    <div class="bar"><i style="--p:100%;animation:none;opacity:.35"></i></div>
    <dl class="kv"><dt>${esc(t("grab_pages"))}</dt><dd id="gp-pages">۰</dd><dt>${esc(t("grab_queued"))}</dt><dd id="gp-queued">۰</dd>
    <dt>${esc(t("grab_found"))}</dt><dd id="gp-files">۰</dd><dt>${esc(t("grab_errors"))}</dt><dd id="gp-errors">۰</dd></dl>
    ${dlgBtns(btn("gp-stop", "danger", t("grab_stop"), "stop"))}`;
  $("#gp-stop").onclick = () => { $("#gp-stop").disabled = true; invoke("grab_cancel", { id: grabRun.id }).catch(() => {}); };
}

async function grabPoll() {
  const run = grabRun;
  if (!run) return;
  let st = null;
  try { st = await invoke("grab_status", { id: run.id }); } catch { /* try again */ }
  if (grabRun !== run) return;
  if (st) {
    const p = st.progress;
    const set = (id, v) => { const el = $(id); if (el) el.textContent = num(v, 0); };
    set("#gp-pages", p.pages_visited); set("#gp-queued", p.pages_queued); set("#gp-files", p.files_found); set("#gp-errors", p.errors);
    const cur = $("#gp-current"); if (cur) cur.textContent = p.current || "";
    if (st.state !== "running") return grabFinished(st);
  }
  run.timer = setTimeout(grabPoll, 500);
}

async function grabFinished(st) {
  const run = grabRun;
  if (st.state === "failed") {
    $("#grab-body").innerHTML = `<h2 class="dlg-title">${icon("globe")} ${esc(t("grab_failed"))}</h2><p class="note">${esc(errText(st.error))}</p>
      ${dlgBtns(btn("gr-back", "ghost", t("grab_back")), btn("gr-close", "primary", t("close")))}`;
    $("#gr-back").onclick = () => openGrabber(run.options.start_url);
    $("#gr-close").onclick = () => closeDialog($("#dlg-grab"));
    return;
  }
  try { run.files = await invoke("grab_files", { id: run.id }); } catch { run.files = []; }
  run.summary = st.summary;
  grabRenderResults();
}

const grabKindCounts = (files) => { const c = {}; files.forEach((f) => { c[f.kind] = (c[f.kind] || 0) + 1; }); return c; };

function grabVisible(run) {
  const q = run.filter.trim().toLowerCase();
  const out = [];
  run.files.forEach((f, idx) => {
    if (run.kind !== "all" && f.kind !== run.kind) return;
    if (q && !f.name.toLowerCase().includes(q) && !f.url.toLowerCase().includes(q)) return;
    out.push(idx);
  });
  return out;
}

function grabNote(sum) {
  const parts = [t("grab_done", { files: num(sum.files, 0), pages: num(sum.pages_visited, 0) })];
  if (sum.blocked_by_robots) parts.push(t("grab_note_robots", { n: num(sum.blocked_by_robots, 0) }));
  if (sum.stop === "max_pages") parts.push(t("grab_note_max_pages"));
  if (sum.stop === "max_files") parts.push(t("grab_note_max_files"));
  if (sum.stop === "cancelled") parts.push(t("grab_note_cancelled"));
  return parts.join(" ");
}

function grabRenderResults() {
  const run = grabRun;
  if (!run) return;
  if (!run.files.length) {
    $("#grab-body").innerHTML = `<h2 class="dlg-title">${icon("globe")} ${esc(t("tb_grab"))}</h2><p class="note">${esc(t("grab_none"))} ${esc(run.summary ? grabNote(run.summary) : "")}</p>
      ${dlgBtns(btn("gr-back", "ghost", t("grab_back")), btn("gr-close", "primary", t("close")))}`;
    $("#gr-back").onclick = () => openGrabber(run.options.start_url);
    $("#gr-close").onclick = () => closeDialog($("#dlg-grab"));
    return;
  }
  const counts = grabKindCounts(run.files);
  const chips = [["all", t("grab_k_all"), run.files.length], ...GRAB_KINDS.filter((k) => counts[k]).map((k) => [k, t("grab_k_" + k), counts[k]])]
    .map(([k, label, n]) => `<button type="button" class="chip-btn ${run.kind === k ? "on" : ""}" data-rk="${k}" aria-pressed="${run.kind === k}">${esc(label)} (${esc(num(n, 0))})</button>`).join("");
  $("#grab-body").innerHTML = `<h2 class="dlg-title">${icon("globe")} ${esc(t("tb_grab"))}</h2>
    <p class="dlg-sub">${esc(grabNote(run.summary))}</p>
    <div style="display:flex;flex-wrap:wrap;gap:6px">${chips}</div>
    <div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap"><input id="gr-filter" type="search" dir="auto" spellcheck="false" placeholder="${esc(t("grab_filter_ph"))}" value="${esc(run.filter)}" style="flex:1 1 180px;min-inline-size:0">
      <button type="button" class="ghost" id="gr-selall">${esc(t("grab_select_all"))}</button><button type="button" class="ghost" id="gr-selnone">${esc(t("grab_select_none"))}</button></div>
    <div class="grab-list" id="gr-list" role="list"></div><p class="note" id="gr-more" hidden></p>
    ${toggleRow("gr-sub", t("grab_subfolder"), "", true)}
    ${dlgBtns(btn("gr-back", "ghost", t("grab_back")), btn("gr-add", "primary", t("grab_add", { n: num(run.selected.size, 0) }), "download"))}`;
  $$("[data-rk]").forEach((c) => { c.onclick = () => { run.kind = c.dataset.rk; grabRenderResults(); }; });
  $("#gr-filter").oninput = (e) => { run.filter = e.target.value; grabPaintList(); };
  $("#gr-selall").onclick = () => { grabVisible(run).forEach((i) => run.selected.add(i)); grabPaintList(); };
  $("#gr-selnone").onclick = () => { grabVisible(run).forEach((i) => run.selected.delete(i)); grabPaintList(); };
  $("#gr-back").onclick = () => openGrabber(run.options.start_url);
  $("#gr-add").onclick = grabAdd;
  grabPaintList();
}

function grabPaintList() {
  const run = grabRun;
  const list = $("#gr-list");
  if (!run || !list) return;
  const vis = grabVisible(run);
  list.innerHTML = vis.slice(0, GRAB_SHOW_MAX).map((idx) => {
    const f = run.files[idx];
    let host = "";
    try { host = new URL(f.url).host; } catch { /* keep empty */ }
    return `<label class="grab-row" role="listitem"><input type="checkbox" data-gi="${idx}" ${run.selected.has(idx) ? "checked" : ""}>
      <span class="ico" style="--fc:${kindColor(GRAB_COLOR[f.kind] || "other")};inline-size:24px;block-size:24px">${icon(GRAB_ICON[f.kind] || "file")}</span>
      <span class="grab-name ltr" title="${esc(f.url)}">${esc(f.name)}</span><span class="grab-host ltr">${esc(host)}</span></label>`;
  }).join("");
  $$("[data-gi]", list).forEach((c) => { c.onchange = () => { const i = Number(c.dataset.gi); if (c.checked) run.selected.add(i); else run.selected.delete(i); grabSyncAdd(); }; });
  const more = $("#gr-more");
  if (more) { more.hidden = vis.length <= GRAB_SHOW_MAX; more.textContent = t("grab_more", { shown: num(GRAB_SHOW_MAX, 0) }); }
  grabSyncAdd();
}

function grabSyncAdd() {
  const run = grabRun, b = $("#gr-add");
  if (!run || !b) return;
  b.disabled = run.selected.size === 0;
  b.querySelector("span").textContent = t("grab_add", { n: num(run.selected.size, 0) });
}

async function grabAdd() {
  const run = grabRun;
  if (!run || !run.selected.size) return;
  $("#gr-add").disabled = true;
  try {
    const ids = await invoke("grab_queue", { id: run.id, indexes: [...run.selected].sort((a, b) => a - b), subfolder: $("#gr-sub").checked });
    toast(t("grab_added", { n: num(ids.length, 0) }));
    closeDialog($("#dlg-grab"));
  } catch (e) { toast(errText(e), true); $("#gr-add").disabled = false; }
}

document.addEventListener("close", (e) => { if (e.target && e.target.id === "dlg-grab") grabDiscard(); }, true);
