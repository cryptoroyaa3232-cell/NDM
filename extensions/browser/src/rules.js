// Pure decision logic (no browser APIs), so it can be unit-tested with plain Node.

export const DEFAULT_CONFIG = Object.freeze({
  capture: true,
  ask_before_start: true,
  min_size_kb: 0,
  extensions: ['zip', '7z', 'rar', 'iso', 'exe', 'msi', 'mp4', 'mkv', 'mp3', 'pdf'],
  excluded_hosts: [],
  detect_media: true,
});

/** Content types that mean "this is a file to save" even when the name has no known extension. */
const SAVE_MIME = new Set([
  'application/octet-stream',
  'application/x-msdownload',
  'application/x-msdos-program',
  'application/zip',
  'application/x-zip-compressed',
  'application/x-7z-compressed',
  'application/x-rar-compressed',
  'application/vnd.rar',
  'application/x-iso9660-image',
  'application/x-bittorrent',
]);

export function parseUrl(value) {
  try {
    const u = new URL(value);
    return u.protocol === 'http:' || u.protocol === 'https:' ? u : null;
  } catch {
    return null;
  }
}

/** `a.b.example.com` matches an exclusion of `example.com`, `badexample.com` does not. */
export function hostExcluded(host, excluded) {
  const h = String(host || '').toLowerCase();
  return (excluded || []).some((e) => h === e || h.endsWith('.' + e));
}

export function extensionOf(name) {
  const base = String(name || '').split(/[?#]/)[0].split(/[\\/]/).pop();
  const i = base.lastIndexOf('.');
  return i > 0 && i < base.length - 1 ? base.slice(i + 1).toLowerCase() : '';
}

export function baseName(path) {
  return String(path || '').split(/[\\/]/).pop() || '';
}

/**
 * Should Nova take over this browser download?
 * `item` is a downloads.DownloadItem; `enabled` is the user's toggle in the popup.
 */
export function decideCapture(item, cfg, enabled = true) {
  if (!enabled || !cfg.capture) return { capture: false, reason: 'off' };
  const url = parseUrl(item.finalUrl || item.url);
  if (!url) return { capture: false, reason: 'scheme' }; // blob:, data:, file:, ftp: stay with the browser
  const referrer = parseUrl(item.referrer);
  if (hostExcluded(url.hostname, cfg.excluded_hosts) || (referrer && hostExcluded(referrer.hostname, cfg.excluded_hosts))) {
    return { capture: false, reason: 'excluded' };
  }
  const size = Number(item.fileSize) > 0 ? Number(item.fileSize) : Number(item.totalBytes) > 0 ? Number(item.totalBytes) : 0;
  if (cfg.min_size_kb > 0 && size > 0 && size < cfg.min_size_kb * 1024) return { capture: false, reason: 'small' };
  const ext = extensionOf(item.filename) || extensionOf(url.pathname);
  const mime = String(item.mime || '').split(';')[0].trim().toLowerCase();
  const listed = ext !== '' && cfg.extensions.includes(ext);
  const byMime = SAVE_MIME.has(mime) || mime.startsWith('video/') || mime.startsWith('audio/');
  return listed || byMime ? { capture: true, reason: listed ? 'extension' : 'mime' } : { capture: false, reason: 'type' };
}

/** `name=value; name2=value2`, skipping anything that could break out of a header. */
export function cookieHeader(cookies) {
  const bad = /[\u0000-\u001f\u007f;]/;
  return (cookies || [])
    .filter((c) => c && typeof c.name === 'string' && typeof c.value === 'string' && c.name !== '')
    .filter((c) => !bad.test(c.name) && !bad.test(c.value))
    .map((c) => `${c.name}=${c.value}`)
    .join('; ');
}

const SEGMENT = /\.(ts|m4s|aac|cmfv|cmfa)(\?|#|$)/i;

/** `hls`, `dash`, `file` for something worth offering as a video/audio download, otherwise null. */
export function classifyMedia(url, contentType, length) {
  const u = parseUrl(url);
  if (!u) return null;
  const ct = String(contentType || '').split(';')[0].trim().toLowerCase();
  const path = u.pathname.toLowerCase();
  if (path.endsWith('.m3u8') || ct === 'application/vnd.apple.mpegurl' || ct === 'application/x-mpegurl') return 'hls';
  if (path.endsWith('.mpd') || ct === 'application/dash+xml') return 'dash';
  if (SEGMENT.test(u.pathname)) return null; // pieces of a stream, not something to offer
  if (ct.startsWith('video/') || ct.startsWith('audio/')) {
    // Tiny responses are ads, thumbnails and range probes.
    return Number(length) > 0 && Number(length) < 200 * 1024 ? null : 'file';
  }
  return null;
}

/** Links from a page that Nova would capture (by extension), deduplicated and capped. */
export function pickLinks(hrefs, cfg, limit = 50) {
  const seen = new Set();
  const out = [];
  for (const href of hrefs || []) {
    const u = parseUrl(href);
    if (!u || hostExcluded(u.hostname, cfg.excluded_hosts)) continue;
    if (!cfg.extensions.includes(extensionOf(u.pathname))) continue;
    if (seen.has(u.href)) continue;
    seen.add(u.href);
    out.push(u.href);
    if (out.length >= limit) break;
  }
  return out;
}

export function shortUrl(url, max = 60) {
  const u = parseUrl(url);
  if (!u) return String(url).slice(0, max);
  const s = u.host + u.pathname;
  return s.length > max ? s.slice(0, max - 1) + '…' : s;
}
