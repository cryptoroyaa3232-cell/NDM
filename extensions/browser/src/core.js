// Shared by the background worker and the popup: talking to the Nova app.
import { DEFAULT_CONFIG, cookieHeader } from './rules.js';

export const api = globalThis.browser ?? globalThis.chrome;
export const HOST = 'app.nova.host';
const CONFIG_TTL_MS = 5 * 60 * 1000;

export async function callHost(message) {
  return api.runtime.sendNativeMessage(HOST, message);
}

/** Capture rules from the app (cached), or the last known/default ones when the app is not reachable. */
export async function loadConfig(force = false) {
  const saved = await api.storage.local.get(['cfg', 'cfgAt']);
  if (!force && saved.cfg && Date.now() - (saved.cfgAt || 0) < CONFIG_TTL_MS) return { cfg: saved.cfg, hostOk: true };
  try {
    const r = await callHost({ type: 'ping' });
    if (r && r.ok && r.config) {
      await api.storage.local.set({ cfg: r.config, cfgAt: Date.now(), hostOk: true, appRunning: !!r.app_running });
      return { cfg: r.config, hostOk: true, appRunning: !!r.app_running };
    }
  } catch {
    /* host missing or not registered */
  }
  await api.storage.local.set({ hostOk: false });
  return { cfg: saved.cfg || { ...DEFAULT_CONFIG }, hostOk: false };
}

export async function isEnabled() {
  const { enabled } = await api.storage.local.get('enabled');
  return enabled !== false;
}

async function cookiesFor(url) {
  try {
    return cookieHeader(await api.cookies.getAll({ url }));
  } catch {
    return ''; // no permission, or a container we cannot see: continue without cookies
  }
}

/**
 * Sends one link to Nova. `kind` is `download` (a file) or `media` (a page or
 * stream address for the media engine). Returns true when Nova accepted it.
 */
export async function sendToNova(kind, { url, referrer, filename, size, mime }) {
  const message = {
    type: kind,
    url,
    referrer: referrer || undefined,
    filename: filename || undefined,
    size: size > 0 ? size : undefined,
    mime: mime || undefined,
    user_agent: navigator.userAgent,
    browser: api === globalThis.browser ? 'firefox' : 'chrome',
  };
  if (kind === 'download') {
    const cookie = await cookiesFor(url);
    if (cookie) message.cookie = cookie;
  }
  try {
    const r = await callHost(message);
    return !!(r && r.ok);
  } catch {
    return false;
  }
}
