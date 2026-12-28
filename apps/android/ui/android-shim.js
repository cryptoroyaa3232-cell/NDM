"use strict";
/* The Android UI's only way out of the page. It forwards commands to the Rust backend through NovaHost (Kotlin),
   hands pushed events to the UI, and lets Kotlin call back in (window.__nova).

   Feature gating lives here as well as in the UI: a command that is not on the Android list is refused with a
   readable error, so a button that was hidden by mistake still cannot run something Android does not support. */
(() => {
  const host = window.NovaHost;
  const calls = new Map();
  const handlers = new Map();
  let seq = 0;

  const fail = (code, message, message_fa) => ({ code, message, message_fa: message_fa || message });

  /** Everything the Android screens may ask the backend for. Desktop-only commands are deliberately absent. */
  const ALLOWED = new Set([
    "list_tasks", "multi_status", "set_task_multi", "add_file", "find_duplicates", "pause_task", "resume_task", "cancel_task", "remove_task", "resume_interrupted",
    "get_settings", "save_settings", "clear_proxy_credentials", "tools_status", "analyze_link", "cancel_analyze", "add_media",
    "grab_start", "grab_status", "grab_files", "grab_cancel", "grab_forget", "grab_queue",
    // Nova AI (optional): the key is added by the phone side, never by the page after it was saved.
    "ai_verify", "ai_chat", "ai_link", "ai_task", "ai_categorize", "ai_cancel", "ai_duplicates", "ai_link_signals",
  ]);

  const safe = (fn, fallback) => {
    try { return host ? fn() : fallback; } catch { return fallback; }
  };

  function invoke(cmd, args) {
    if (!ALLOWED.has(cmd)) {
      return Promise.reject(fail("unsupported", `'${cmd}' is not available on Android`, "این قابلیت در اندروید در دسترس نیست"));
    }
    if (!host) return Promise.reject(fail("no_host", "The app bridge is missing", "پل برنامه در دسترس نیست"));
    return new Promise((resolve, reject) => {
      const id = String(++seq);
      const timeoutMs = cmd === "ai_verify" ? 45_000 : cmd === "ai_cancel" ? 8_000 : cmd.startsWith("ai_") ? 135_000 : 0;
      const call = { resolve, reject, cmd, timer: 0 };
      calls.set(id, call);
      if (timeoutMs) {
        call.timer = window.setTimeout(() => {
          if (!calls.has(id)) return;
          calls.delete(id);
          reject(fail("timeout", "The AI request exceeded its UI deadline", "پاسخ هوش مصنوعی در مهلت مقرر نرسید"));
        }, timeoutMs);
      }
      try {
        host.invoke(id, cmd, JSON.stringify(args ?? null));
      } catch (e) {
        calls.delete(id);
        if (call.timer) window.clearTimeout(call.timer);
        reject(fail("bridge", String(e)));
      }
    });
  }

  function on(name, cb) {
    if (!handlers.has(name)) handlers.set(name, []);
    handlers.get(name).push(cb);
    return () => handlers.set(name, handlers.get(name).filter((x) => x !== cb));
  }

  const emit = (name, payload) => (handlers.get(name) || []).forEach((cb) => { try { cb(payload); } catch (e) { console.error(e); } });

  /* What the phone itself does (not the download engine). Every call is guarded: a missing method is "no". */
  const phone = {
    openFile: (id, path) => safe(() => host.openFile(id, path || ""), false),
    toast: (t) => safe(() => host.toast(String(t)), undefined),
    clipboard: () => safe(() => host.clipboard() || "", ""),
    copy: (t) => safe(() => host.copyText(String(t)), false),
    notificationsAllowed: () => safe(() => host.notificationsAllowed(), true),
    requestNotifications: () => safe(() => host.requestNotifications(), undefined),
    openNotificationSettings: () => safe(() => host.openNotificationSettings(), undefined),
    exitApp: () => safe(() => host.exitApp(), undefined),
    share: (id, path) => safe(() => host.shareFile(id, path || ""), false),
    openDownloads: () => safe(() => host.openDownloads(), false),
    setWifiOnly: (on) => safe(() => host.setWifiOnly(!!on), undefined),
    setSchedule: (list) => safe(() => host.setSchedule(JSON.stringify(list)), undefined),
    isDark: () => safe(() => host.isDark(), null),
    setBars: (dark) => safe(() => host.setBars(!!dark), undefined),
    setSaveConfig: (mode, base) => safe(() => host.setSaveConfig(mode, base), undefined),
    setTaskFolder: (id, sub) => safe(() => host.setTaskFolder(id, sub || ""), undefined),
    aiSaveKey: (k) => safe(() => host.aiSaveKey(String(k)), false),
    aiHasKey: () => safe(() => host.aiHasKey(), false),
    aiKeyNeedsReentry: () => safe(() => host.aiKeyNeedsReentry(), false),
    aiDeleteKey: () => safe(() => host.aiDeleteKey(), undefined),
    setKeepOn: (on) => safe(() => host.setKeepScreenOn(!!on), undefined),
    setNotifyDone: (on) => safe(() => host.setNotifyDone(!!on), undefined),
    setMulti: (cfg) => safe(() => host.setMulti(JSON.stringify(cfg)), undefined),
    multiInfo: () => safe(() => JSON.parse(host.multiInfo()), {}),
    watchNetworks: (open) => safe(() => host.watchNetworks(!!open), undefined),
    continueWithoutVpn: () => safe(() => host.continueWithoutVpn(), undefined),
    setKeepAwake: (on) => safe(() => host.setKeepAwake(!!on), undefined),
    runSchedule: (id) => safe(() => host.runSchedule(String(id)), false),
    exactAlarms: () => safe(() => host.exactAlarms(), true),
    requestExactAlarms: () => safe(() => host.requestExactAlarms(), undefined),
    published: () => { try { return JSON.parse(host.published() || "{}"); } catch { return {}; } },
    checkForUpdates: (force) => safe(() => host.checkForUpdates(!!force), undefined),
    downloadLatestUpdate: () => safe(() => host.downloadLatestUpdate(), false),
    version: () => safe(() => host.version() || "", ""),
    publicFolder: () => safe(() => host.publicFolder() || "Download/Nova download manager", "Download/Nova download manager"),
  };

  /* Called by Kotlin. */
  window.__nova = {
    result(id, ok, json) {
      const c = calls.get(id);
      if (!c) return;
      calls.delete(id);
      if (c.timer) window.clearTimeout(c.timer);
      let v = null;
      try { v = json ? JSON.parse(json) : null; } catch { v = null; }
      if (!ok) return c.reject(v || fail("error", "The command failed"));
      c.resolve(v);
    },
    event(name, json) {
      let payload = null;
      try { payload = JSON.parse(json); } catch { return; }
      emit(name, payload);
    },
    openUrl(url) { emit("open-url", url); },
    back() {
      return typeof window.novaBack === "function" ? !!window.novaBack() : false;
    },
    /** Kotlin asks the page to show something (for example a notice after a failed save to Downloads). */
    notice(name, json) {
      let payload = null;
      try { payload = json ? JSON.parse(json) : null; } catch { payload = null; }
      emit("notice:" + name, payload);
    },
  };

  window.nova = { invoke, on, phone, ALLOWED };
})();
