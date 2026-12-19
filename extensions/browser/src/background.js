// Background worker: takes over browser downloads, adds the context-menu entries and
// notices video/audio streams. Everything is handed to the Nova app through the native host;
// nothing is sent anywhere else.
import { api, isEnabled, loadConfig, sendToNova } from './core.js';
import { baseName, classifyMedia, decideCapture, pickLinks } from './rules.js';

const msg = (key) => api.i18n.getMessage(key) || key;
const MAX_MEDIA_PER_TAB = 30;

/* ---------- downloads ---------- */

api.downloads.onCreated.addListener(async (item) => {
  try {
    if (item.byExtensionId) return; // started by another extension: leave it alone
    const [{ cfg }, enabled] = await Promise.all([loadConfig(), isEnabled()]);
    const decision = decideCapture(item, cfg, enabled);
    if (!decision.capture) return;
    // Hold the browser's copy until Nova has confirmed; if Nova is unreachable the browser carries on.
    await api.downloads.pause(item.id).catch(() => {});
    const ok = await sendToNova('download', {
      url: item.finalUrl || item.url,
      referrer: item.referrer,
      filename: baseName(item.filename),
      size: item.fileSize > 0 ? item.fileSize : item.totalBytes,
      mime: item.mime,
    });
    if (ok) {
      await api.downloads.cancel(item.id).catch(() => {});
      await api.downloads.erase({ id: item.id }).catch(() => {});
    } else {
      await api.downloads.resume(item.id).catch(() => {});
    }
  } catch {
    /* never break the browser's own download */
  }
});

/* ---------- context menu ---------- */

async function buildMenus() {
  // `browser.*` (Firefox) and `chrome.*` (Chrome) both return a promise here.
  await Promise.resolve(api.contextMenus.removeAll()).catch(() => {});
  const make = (id, key, contexts) => {
    try {
      api.contextMenus.create({ id, title: msg(key), contexts });
    } catch {
      /* already exists */
    }
  };
  make('nova-link', 'menuLink', ['link']);
  make('nova-media', 'menuMedia', ['video', 'audio']);
  make('nova-page', 'menuPage', ['page']);
  make('nova-all', 'menuAll', ['page']);
}
api.runtime.onInstalled.addListener(buildMenus);
api.runtime.onStartup.addListener(buildMenus);

function collectLinks() {
  return Array.from(document.querySelectorAll('a[href]'), (a) => a.href);
}

api.contextMenus.onClicked.addListener(async (info, tab) => {
  const referrer = tab && tab.url;
  if (info.menuItemId === 'nova-link' && info.linkUrl) {
    await sendToNova('download', { url: info.linkUrl, referrer });
  } else if (info.menuItemId === 'nova-media' && info.srcUrl) {
    await sendToNova('download', { url: info.srcUrl, referrer });
  } else if (info.menuItemId === 'nova-page' && info.pageUrl) {
    await sendToNova('media', { url: info.pageUrl });
  } else if (info.menuItemId === 'nova-all' && tab && tab.id != null) {
    try {
      const [{ cfg }, results] = await Promise.all([
        loadConfig(),
        api.scripting.executeScript({ target: { tabId: tab.id }, func: collectLinks }),
      ]);
      for (const url of pickLinks(results[0] && results[0].result, cfg)) {
        await sendToNova('download', { url, referrer });
      }
    } catch {
      /* page not scriptable (browser pages, store pages) */
    }
  }
});

/* ---------- detected media (per tab, kept in session storage: the worker may be stopped at any time) ---------- */

const mediaKey = (tabId) => `media:${tabId}`;

async function remember(tabId, entry) {
  const store = api.storage.session || api.storage.local;
  const key = mediaKey(tabId);
  const list = (await store.get(key))[key] || [];
  if (list.some((m) => m.url === entry.url)) return;
  list.push(entry);
  await store.set({ [key]: list.slice(-MAX_MEDIA_PER_TAB) });
  const text = String(Math.min(list.length, 99));
  api.action.setBadgeText({ tabId, text }).catch?.(() => {});
  api.action.setBadgeBackgroundColor({ tabId, color: '#2e9e6b' }).catch?.(() => {});
}

api.webRequest.onResponseStarted.addListener(
  async (d) => {
    if (d.tabId < 0 || d.statusCode >= 400) return;
    try {
      const { cfg } = await loadConfig();
      if (!cfg.detect_media || !(await isEnabled())) return;
      const header = (name) => (d.responseHeaders || []).find((h) => h.name.toLowerCase() === name);
      const kind = classifyMedia(d.url, header('content-type')?.value, header('content-length')?.value);
      if (kind) await remember(d.tabId, { url: d.url, kind, at: Date.now() });
    } catch {
      /* ignore */
    }
  },
  { urls: ['<all_urls>'], types: ['media', 'xmlhttprequest', 'other'] },
  ['responseHeaders'],
);

async function forget(tabId) {
  const store = api.storage.session || api.storage.local;
  await store.remove(mediaKey(tabId));
  api.action.setBadgeText({ tabId, text: '' }).catch?.(() => {});
}

api.tabs.onRemoved.addListener((tabId) => forget(tabId));
api.tabs.onUpdated.addListener((tabId, change) => {
  // A new page in the same tab starts a fresh list.
  if (change.status === 'loading' && change.url) forget(tabId);
});
