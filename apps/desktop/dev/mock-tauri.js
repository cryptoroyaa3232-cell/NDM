// Browser-only stand-in for the Tauri backend, used by the UI smoke test.
(() => {
  // As in the real app: Tauri's dialog plugin replaces confirm() with an async function, so `if (confirm(...))` is
  // always true. The UI must never rely on it; the tests check this counter.
  window.__nativeConfirms = 0;
  window.confirm = () => { window.__nativeConfirms += 1; return Promise.resolve(false); };
  const listeners = {};
  const tasks = [];
  let settings = { language: "fa", theme: "system", download_dir: null, connections: 4, max_concurrent: 3, deep_check: true, allow_reencode: false, cookies_file: null, max_retries: 6, user_agent: "", proxy: "", category_dirs: {}, close_to_tray: false, mark_of_web: true, connect_timeout_secs: 15, read_timeout_secs: 30, chunk_kb: 0, dynamic_split: true, browser: { capture: true, ask_before_start: true, min_size_kb: 0, extensions: ["zip", "iso", "mp4"], excluded_hosts: [], detect_media: true }, speed_limit_kbps: 0, auto_install_tools: true, ui: {}, global_hotkeys: { enabled: false, keys: { show: "Ctrl+Alt+Shift+N", add: "Ctrl+Alt+Shift+A", pause_all: "Ctrl+Alt+Shift+P", resume_all: "Ctrl+Alt+Shift+R" } }, effective_download_dir: "C:\\Users\\me\\Downloads\\Nova" };
  const emit = (name, payload) => (listeners[name] || []).forEach((f) => f({ payload }));
  const plan = (streams, ext) => ({ title: "t", streams, output_ext: ext, expected_duration: 30, mux: { allow_reencode: false } });
  const stream = (role, v, a) => ({ role, source: { Progressive: { url: "https://cdn.test/x" } }, headers: [], ext: "mp4", expect_video: v, expect_audio: a, est_size: null });
  const opt = (id, label, h, kind, mux, size) => ({ id, kind, label, width: null, height: h, fps: null, video_codec: kind === "Video" ? "avc1" : null, audio_codec: "mp4a", container: kind === "Audio" ? "m4a" : "mp4", est_size: size, bitrate_kbps: 1000, needs_mux: mux, plan: plan(mux ? [stream("Video", true, false), stream("Audio", false, true)] : [stream("Muxed", kind === "Video", true)], kind === "Audio" ? "m4a" : "mp4") });
  const reel = { source_url: "https://www.instagram.com/reel/ABC/", adapter_id: "instagram", title: "Sunset timelapse", uploader: "someone", thumbnail: null, items: [{ id: "1", title: "Sunset timelapse", duration: 30, options: [opt("v1080", "1080p Full HD", 1080, "Video", true, 24_500_000), opt("v720", "720p HD", 720, "Video", true, 11_200_000), opt("v360", "360p", 360, "Video", false, 4_000_000), opt("a128", "Audio 128 kbps m4a", null, "Audio", false, 480_000)] }] };
  const album = { ...reel, source_url: "https://www.instagram.com/p/XYZ/", title: "Trip album", items: [1, 2, 3].map((n) => ({ id: String(n), title: "Trip photo " + n, duration: 12, options: [opt("v720", "720p HD", 720, "Video", false, 5_000_000), opt("v480", "480p", 480, "Video", false, 2_000_000)] })) };

  function addTask(title, job, ext) {
    const t = { id: "t" + (tasks.length + 1), title, source_url: "https://x", job, dest: "C:\\Downloads\\" + title + (job.type === "file" ? "" : "." + ext), status: "queued", progress: 0, downloaded: 0, total: job.type === "file" ? 120_000_000 : null, speed: 0, error: null, created_ms: Date.now() + tasks.length };
    tasks.push(t); emit("task-updated", { ...t });
    let p = 0, phase = 0;
    const timer = setInterval(() => {
      if (t.status === "paused") return;
      if (phase === 0) { t.status = "downloading"; p += 0.04; t.progress = p * (job.type === "media" ? 0.95 : 1); t.downloaded = Math.round((t.total || 20_000_000) * p); t.speed = 2_600_000; if (p >= 1) { phase = job.type === "media" ? 1 : 2; } }
      else if (phase === 1) { t.status = "muxing"; t.speed = 0; phase = 2; }
      else if (phase === 2 && job.type === "media" && t.status === "muxing") { t.status = "validating"; }
      else { t.status = "done"; t.progress = 1; t.speed = 0; t.total = t.total || 20_000_000; clearInterval(timer); }
      emit("task-updated", { ...t });
    }, 350);
    return t.id;
  }

  const handlers = {
    get_settings: () => settings,
    clear_proxy_credentials: () => (window.__settings = settings = { ...settings, proxy_credentials: "none" }),
    save_settings: ({ settings: s }) => (window.__settings = settings = { ...settings, ...s }),
    list_tasks: () => tasks.map((t) => ({ ...t })),
    find_duplicates: (q) => (window.__duplicates ? window.__duplicates(q) : []),
    analyze_link: async ({ url }) => {
      await new Promise((r) => setTimeout(r, 600));
      if (/^magnet:/i.test(url)) return { kind: "torrent", source: url, name: "Ubuntu 24.04", info_hash: "cab507494d02ebb1178b38f2e9d7be299c86b862", size: null, files: null };
      if (url.includes("fail")) throw { code: "private_or_restricted", message: "this content is private", message_fa: "این محتوا خصوصی است یا دسترسی آن محدود شده است" };
      if (url.includes("/p/")) return { kind: "media", info: album };
      if (url.includes("instagram")) return { kind: "media", info: reel };
      const nm = url.includes("zip") ? "project-archive.zip" : url.includes("pdf") ? "report-1405.pdf" : url.includes("mp3") ? "podcast-ep12.mp3" : "setup-2.4.1.exe"; return { kind: "file", url, name: nm, size: 120_000_000, resumable: true };
    },
    cancel_analyze: () => {},
    add_file: ({ name }) => addTask(name, { type: "file", url: "x" }, "exe"),
    add_media: ({ items }) => items.map((i) => addTask(i.title, { type: "media", plan: i.plan }, i.plan.output_ext)),
    pause_task: ({ id }) => { const t = tasks.find((x) => x.id === id); t.status = "paused"; t.speed = 0; emit("task-updated", { ...t }); },
    resume_task: ({ id }) => { const t = tasks.find((x) => x.id === id); t.status = "downloading"; emit("task-updated", { ...t }); },
    cancel_task: () => {}, remove_task: ({ id }) => { tasks.splice(tasks.findIndex((x) => x.id === id), 1); emit("task-removed", id); },
    reveal_task: () => {},
    open_task: ({ allowRisky }) => { if (window.__riskyOnce && !allowRisky) { window.__riskyOnce = false; throw { code: "risky_file", message: "risky" }; } if (allowRisky) window.__openedRisky = true; },
    tools_status: () => (window.__toolsMissing ? ({ ffmpeg: null, ffmpeg_error: "ffmpeg not found", ytdlp: null, ffmpeg_found: false, ytdlp_found: false, deno_found: false, can_install_ffmpeg: true, adapters: [] }) : ({ ffmpeg: "ffmpeg version 7.1 Copyright", ffmpeg_error: null, ytdlp: "2026.11.23", ffmpeg_found: true, ytdlp_found: true, deno_found: true, can_install_ffmpeg: true, adapters: [{ id: "tiktok", version: "1.0.0", status: "Active" }, { id: "instagram", version: "1.0.0", status: "Active" }] })),
    resume_interrupted: () => 0,
    browser_status: () => ({ supported: true, host_exe: "C:\\Nova\\nova-host.exe", chrome: true, edge: true, brave: false, firefox: false }),
    browser_register: () => ({ supported: true, host_exe: "C:\\Nova\\nova-host.exe", chrome: true, edge: true, brave: true, firefox: true }),
    browser_defaults: () => ({ extensions: ["3gp", "7z", "zip", "iso", "mp4"] }),
    browser_export_extension: ({ browser }) => { window.__exported = browser; return "C:\\data\\extension\\" + browser; },
    handoff_accept: ({ token, name }) => { if (token === "stale") throw { code: "expired", message: "expired", message_fa: "expired" }; window.__accepted = { token, name }; return addTask(name || "from-browser.zip", { type: "file", url: "x" }, "zip"); },
    handoff_dismiss: ({ token }) => { window.__dismissed = token; },
    power_action: async ({ action }) => { window.__power = action; },
    app_features: () => ({ torrent: true, grabber: true, global_hotkeys: true, progress_window: true }),
    add_torrent: ({ source }) => { window.__torrentAdded = source; return addTask("Ubuntu 24.04", { type: "torrent", magnet: source, file: null }, ""); },
    add_torrent_path: ({ path }) => { window.__torrentPath = path; return addTask("From file", { type: "torrent", magnet: null, file: path }, ""); },
    open_progress_window: ({ id }) => { window.__progressOpened = id; },
    hotkeys_status: () => ({ supported: true, items: Object.entries(settings.global_hotkeys.keys).map(([action, accelerator]) => ({ action, accelerator, ok: !window.__hkTaken || accelerator !== window.__hkTaken, error: window.__hkTaken === accelerator ? "already registered" : null })) }),
    grab_start: ({ options }) => { window.__grabOptions = options; window.__grabPolls = 0; return "g1"; },
    grab_status: () => {
      window.__grabPolls++;
      const done = window.__grabPolls > 2;
      return { id: "g1", state: done ? "done" : "running", progress: { pages_visited: window.__grabPolls * 3, pages_queued: 12, files_found: window.__grabPolls * 4, errors: 0, current: "https://site.test/page" + window.__grabPolls },
        error: null, summary: done ? { files: 4, pages_visited: 9, errors: 0, blocked_by_robots: 1, stop: "finished" } : null };
    },
    grab_files: () => [
      { url: "https://site.test/img/a.jpg", name: "a.jpg", ext: "jpg", kind: "image", page: "https://site.test/" },
      { url: "https://site.test/img/b.png", name: "b.png", ext: "png", kind: "image", page: "https://site.test/" },
      { url: "https://site.test/docs/manual.pdf", name: "manual.pdf", ext: "pdf", kind: "document", page: "https://site.test/docs" },
      { url: "https://cdn.test/setup.zip", name: "setup.zip", ext: "zip", kind: "archive", page: "https://site.test/dl" },
    ],
    grab_cancel: () => { window.__grabCancelled = true; },
    grab_forget: () => { window.__grabForgotten = true; },
    grab_queue: ({ indexes, subfolder }) => { window.__grabQueued = { indexes, subfolder }; return indexes.map((i) => addTask("grabbed" + i, { type: "file", url: "x" }, "bin")); },
    // Nova AI: a fake vault and a fake service
    ai_key_has: () => !!window.__aiKey,
    ai_key_save: ({ key }) => { window.__aiKey = key; window.__aiSaved = key; },
    ai_key_delete: () => { window.__aiKey = null; window.__aiDeleted = true; },
    ai_call: ({ cmd, args }) => {
      (window.__aiCalls ||= []).push([cmd, JSON.parse(JSON.stringify(args))]);
      if (cmd === "ai_verify") {
        const key = args.api_key || window.__aiKey;
        return key === "AIzaGOODKEY1234567" ? { ok: true, data: { status: "connected", message: "", models: [{ id: "gemini-3.5-flash", name: "Gemini 3.5 Flash" }], default_model: "gemini-3.5-flash" } } : { ok: true, data: { status: "invalid_key", message: "bad", models: [], default_model: null } };
      }
      if (cmd === "ai_chat") { const h = args.history; return { ok: true, data: { reply: "Answer to: " + h[h.length - 1].text, actions: [{ kind: "pause", id: args.context && args.context.downloads[0] ? args.context.downloads[0].id : "x", value: null, label: "Pause it" }] } }; }
      if (cmd === "ai_link") return { ok: true, data: { kind: "archive", suggested_name: "Clean Name.zip", category: "compressed", folder: "Zips", risk: "low", reasons: ["ok"], note: "fine", local_signals: [] } };
      if (cmd === "ai_task") return { ok: true, data: { explanation: "The server refused.", steps: ["Try later"], actions: [] } };
      if (cmd === "ai_categorize") return { ok: true, data: args.items.map((x) => ({ id: x.id, category: "documents", suggested_name: "Clean " + x.name, folder: "Docs" })) };
      if (cmd === "ai_duplicates") return { ok: true, data: args.items.length > 1 ? [{ reason: "same_link", ids: [args.items[0].id, args.items[1].id] }] : [] };
      if (cmd === "ai_link_signals") return { ok: true, data: /192\.168/.test(args.url) ? [{ code: "ip_host", level: "warn" }] : [] };
      return { ok: true, data: null };
    },
    get_autostart: () => false,
    set_autostart: () => {},
    install_tools: async () => { for (const tool of ["ytdlp", "ffmpeg", "deno"]) for (let i = 1; i <= 5; i++) { await new Promise((r) => setTimeout(r, 120)); emit("tools-progress", { tool, downloaded: i * 8_000_000, total: 40_000_000 }); } window.__toolsMissing = false; },
    update_ytdlp: async () => { await new Promise((r) => setTimeout(r, 400)); return "2026.12.01"; },
  };
  window.__mockTasks = tasks;
  window.__emit = emit;
  window.__TAURI__ = {
    window: { getCurrentWindow: () => ({ label: window.__windowLabel || "main", close: async () => { window.__windowClosed = true; } }) },
    core: { invoke: async (cmd, args) => { if (!handlers[cmd]) throw new Error("unknown command " + cmd); return handlers[cmd](args || {}); } },
    event: { listen: async (name, f) => { (listeners[name] = listeners[name] || []).push(f); return () => {}; } },
    dialog: { open: async () => "C:\\Videos" },
  };
})();
