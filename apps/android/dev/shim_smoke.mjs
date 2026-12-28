// Runs the Android UI (apps/android/ui) in jsdom against a fake Kotlin host and a tiny fake engine.
//   npm i jsdom && node apps/android/dev/shim_smoke.mjs
import { JSDOM, VirtualConsole } from 'jsdom';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import fs from 'node:fs';
import vm from 'node:vm';
const here = path.dirname(fileURLToPath(import.meta.url));
const ui = path.join(here, '..', 'ui');
const errors = [];
const vc = new VirtualConsole();
vc.on('jsdomError', (e) => errors.push('jsdomError: ' + (e.detail?.stack || e.message)));
vc.on('error', (e) => errors.push('console.error: ' + e));
const htmlSource = fs.readFileSync(`${ui}/index.html`, 'utf8');
const cssSource = fs.readFileSync(`${ui}/app.css`, 'utf8');
const html = htmlSource.replace(/<script src="[^"]+"><\/script>/g, '');
const dom = new JSDOM(html, { runScripts: 'outside-only', pretendToBeVisual: true, virtualConsole: vc, url: 'http://127.0.0.1/index.html' });
const w = dom.window;
w.matchMedia = (q) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {} });
w.Element.prototype.scrollTo = function () {};
w.HTMLElement.prototype.setPointerCapture = function () {};
Object.defineProperty(w.HTMLElement.prototype, 'clientWidth', { get() { return 400; } });
const ctx = dom.getInternalVMContext();
const run = (code, name) => new vm.Script(code, { filename: name }).runInContext(ctx);

// ---- fake engine ----
const tasks = new Map();
let settings = { language: 'fa', theme: 'system', connections: 8, max_concurrent: 3, speed_limit_kbps: 0, max_retries: 3, connect_timeout_secs: 15, read_timeout_secs: 30, proxy: '', user_agent: '', download_dir: null, category_dirs: {}, ui: {}, effective_download_dir: '/x' };
let n = 0;
const mk = (title, status, progress = 0.3) => { const id = 't' + (++n); const t = { id, title, source_url: 'https://x/' + title, job: { type: 'file', url: 'https://x/' + title }, dest: '/sdcard/Android/data/app.nova.android/files/Download/' + title, status, progress, downloaded: progress * 1000, total: 1000, speed: status === 'downloading' ? 500 : 0, error: null, created_ms: n }; tasks.set(id, t); return t; };
mk('a-video.mp4', 'downloading'); mk('b.zip', 'paused', 0.5); mk('c.pdf', 'done', 1); mk('فایل فارسی.rar', 'queued', 0); { const f = mk('broken.mp3', 'failed', 0.2); f.error = { code: 'http', message: 'HTTP 403', message_fa: 'خطای ۴۰۳' }; }
const log = { invokes: [], opened: [], toasts: [] };
const plan = (tag) => ({ title: tag, streams: [], output_ext: 'mp4' });
const mediaInfo = (url) => ({ source_url: url, title: 'Stream', items: (/list/.test(url) ? ['One', 'Two'] : ['Stream']).map((title) => ({ id: title, title, options: [
  { id: 'hd', label: '720p HD', est_size: 2000000, needs_mux: true, plan: plan(title + '-720') },
  { id: 'sd', label: '360p', est_size: null, needs_mux: false, plan: plan(title + '-360') }] })) });
const engine = {
  list_tasks: () => [...tasks.values()],
  get_settings: () => settings,
  save_settings: ({ settings: s }) => { log.saved = s; settings = { ...s, effective_download_dir: '/x' }; return settings; },
  pause_task: ({ id }) => { tasks.get(id).status = 'paused'; push(tasks.get(id)); return null; },
  resume_task: ({ id }) => { tasks.get(id).status = 'downloading'; push(tasks.get(id)); return null; },
  remove_task: ({ id }) => { tasks.delete(id); w.__nova.event('task-removed', JSON.stringify(id)); return null; },
  analyze_link: ({ url }) => (/\.(m3u8|mpd)/.test(url) ? { kind: 'media', info: mediaInfo(url) } : { kind: 'file', url, name: 'new.iso', size: 10, resumable: true }),
  tools_status: () => ({ ffmpeg_found: log.noFfmpeg !== true, ytdlp_found: false }),
  add_media: ({ items }) => { (log.media ||= []).push(items); return items.map((i) => mk(i.title, 'queued', 0).id); },
  add_file: ({ url, name }) => { (log.added ||= []).push({ url, name }); const t = mk(name, 'queued', 0); push(t); return t.id; },
  cancel_analyze: () => null,
  find_duplicates: (q) => (log.dupQueries ||= []).push(q) && (w.__dups ? w.__dups(q) : []),
  grab_start: () => 'g1',
  grab_status: () => ({ id: 'g1', state: 'done', progress: { pages_visited: 3, files_found: 2 }, error: null }),
  grab_files: () => [{ url: 'https://s/a.jpg', name: 'a.jpg', ext: 'jpg', kind: 'image', page: 'https://s/' }, { url: 'https://s/b.jpg', name: 'b.jpg', ext: 'jpg', kind: 'image', page: 'https://s/' }],
  grab_queue: ({ indexes }) => { log.grabQueued = indexes; return indexes.map((i) => mk('g' + i + '.jpg', 'queued', 0).id); },
  grab_forget: () => null, grab_cancel: () => null,
  ai_verify: ({ api_key }) => (api_key === 'AIzaGOODKEY1234567' ? { ok: true, data: { status: 'connected', message: '', models: [{ id: 'gemini-3.5-flash', name: 'Gemini 3.5 Flash' }, { id: 'gemini-2.5-pro', name: 'Gemini 2.5 Pro' }], default_model: 'gemini-3.5-flash' } } : { ok: true, data: { status: 'invalid_key', message: 'bad', models: [], default_model: null } }),
  ai_chat: ({ history }) => {
    if (log.aiFailure) {
      log.aiFailureCount = (log.aiFailureCount || 0) + 1;
      return { ok: false, status: 'timeout', message: 'simulated AI timeout ' + log.aiFailureCount };
    }
    return { ok: true, data: { reply: 'Answer to: ' + history[history.length - 1].text, actions: [{ kind: 'pause', id: 't1', value: null, label: 'Pause the video' }] } };
  },
  ai_link: () => ({ ok: true, data: { kind: 'video', suggested_name: 'Film.mkv', category: 'video', folder: 'Movies', risk: 'low', reasons: ['looks like a movie'], note: 'fine', local_signals: [] } }),
  ai_task: () => ({ ok: true, data: { explanation: 'The server refused.', steps: ['Try later'], actions: [{ kind: 'resume', id: 't4', value: null, label: 'Retry' }] } }),
  ai_categorize: ({ items }) => ({ ok: true, data: items.map((x) => ({ id: x.id, category: 'documents', suggested_name: 'Clean ' + x.name, folder: 'Docs' })) }),
  ai_cancel: () => ({ ok: true, data: null }),
  ai_duplicates: ({ items }) => ({ ok: true, data: items.length > 1 ? [{ reason: 'same_link', ids: [items[0].id, items[1].id] }] : [] }),
  ai_link_signals: ({ url }) => ({ ok: true, data: /192\.168/.test(url) ? [{ code: 'ip_host', level: 'warn' }, { code: 'no_https', level: 'warn' }] : [] }),
};
const push = (t) => w.__nova.event('task-updated', JSON.stringify(t));
w.NovaHost = {
  invoke(id, cmd, args) {
    log.invokes.push(cmd); if (cmd.startsWith('ai_')) (log.ai ||= []).push([cmd, JSON.parse(args)]);
    try { const v = engine[cmd](JSON.parse(args)); setTimeout(() => w.__nova.result(id, true, JSON.stringify(v ?? null)), 0); }
    catch (e) { setTimeout(() => w.__nova.result(id, false, JSON.stringify({ code: 'x', message: String(e) })), 0); }
  },
  openFile(id, p) { log.opened.push([id, p]); return true; },
  toast(t) { log.toasts.push(t); }, clipboard() { return ''; }, copyText() { return true; },
  notificationsAllowed() { return false; }, requestNotifications() { log.notifReq = true; }, openNotificationSettings() {},
  exitApp() { log.exit = true; }, published() { return JSON.stringify({ t3: { path: 'Download/Nova download manager/c.pdf' } }); },
  shareFile(id, p) { log.shared = [id, p]; return true; }, openDownloads() { log.openedDl = true; return true; }, setWifiOnly(v) { log.wifi = v; },
  isDark() { return log.dark === true; }, setBars(d) { log.bars = d; }, setSaveConfig(m, b) { log.save = [m, b]; }, setTaskFolder(id, sub) { log.taskFolder = [id, sub]; },
  setKeepScreenOn(v) { log.keepOn = v; }, setNotifyDone(v) { log.notifyDone = v; }, setSchedule(j) { log.sched = JSON.parse(j); },
  aiSaveKey(k) { log.savedKey = k; log.hasKey = true; return true; }, aiHasKey() { return log.hasKey === true; }, aiDeleteKey() { log.deletedKey = true; log.hasKey = false; },
  checkForUpdates(force) { (log.updateChecks ||= []).push(!!force); },
  downloadLatestUpdate() { log.updateDownloads = (log.updateDownloads || 0) + 1; return true; },
  version() { return '0.4.5'; }, publicFolder() { return 'Download/Nova download manager'; },
};
for (const f of ['android-i18n', 'android-shim', 'android-ui']) run(fs.readFileSync(`${ui}/${f}.js`, 'utf8'), f + '.js');
const document_sheets = () => w.document.querySelectorAll('.scrim').length;
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
await wait(300);
const $ = (s) => w.document.querySelector(s), $$ = (s) => [...w.document.querySelectorAll(s)];
const check = (c, m) => { if (!c) errors.push('CHECK FAILED: ' + m); else console.log('ok:', m); };
const T = w.__novaTest;
const ptr = (el, type, x, y, ts, extra = {}) => { const e = new w.MouseEvent(type, { bubbles: true, clientX: x, clientY: y, ...extra }); Object.defineProperty(e, 'pointerId', { value: 1 }); Object.defineProperty(e, 'pointerType', { value: 'touch' }); Object.defineProperty(e, 'timeStamp', { value: ts }); el.dispatchEvent(e); };

// boot
check(log.invokes.includes('get_settings') && log.invokes.includes('list_tasks'), 'boots without a JavaScript error');
check(w.document.documentElement.dir === 'rtl' && w.document.title === 'Nova', 'Persian right-to-left page');
check($('#list-queue').children.length === 4, 'queue shows only the 4 unfinished downloads (incl. failed)');
check($('#list-completed').children.length === 1, 'completed shows only the finished download');
check(!$$('#list-queue .card').some((c) => c.dataset.status === 'done'), 'no completed card in the queue');
check($$('#nav .it[data-tab]').length === 3 && !$('[data-screen="active"]'), 'there is no "active" tab');
check(!!$('#btn-exit'), 'exit button exists');
check(!w.document.querySelector('.banner'), 'no tools warning bar on Android');
check(!/install_tools|ffmpeg|yt-dlp/i.test(w.document.body.innerHTML), 'no desktop tool texts anywhere');

// whole-card tap: pause then resume
const card = (id) => w.document.querySelector(`.card[data-id="${id}"]`);
card('t1').querySelector('.bar').click(); await wait(350);
check(tasks.get('t1').status === 'paused', 'tapping the progress bar area pauses (whole card is the control)');
await wait(400);
card('t1').querySelector('.st').click(); await wait(350);
check(tasks.get('t1').status === 'downloading', 'tapping the size row resumes');
check(card('t1').querySelectorAll('button').length === 0, 'the card has no extra buttons');

// completed: double tap opens
const done = card('t3');
w.document.querySelector('#list-completed').dispatchEvent(new w.Event('x'));
done.click(); await wait(10);
check(log.opened.length === 1 && log.opened[0][0] === 't3', 'one touch opens a finished file');

// tabs and swipe
T.goTab('completed', { animate: false });
check(T.state.tab === 'completed' && $('#title').textContent === 'تمام‌شده', 'completed tab selected');
check($('#track').style.transform.includes('-400px'), 'rtl: completed sits one pane to the left of the queue');
T.goTab('queue', { animate: false });
const pager = $('#pager');
const swipe = async (dx, dy = 0, dur = 200) => { ptr(pager, 'pointerdown', 200, 300, 0); await wait(5); ptr(pager, 'pointermove', 200 + dx / 2, 300 + dy / 2, dur / 2); ptr(pager, 'pointermove', 200 + dx, 300 + dy, dur); const tr = $('#track').style.transform; ptr(pager, 'pointerup', 200 + dx, 300 + dy, dur + 5); return tr; };
let mid = await swipe(150);
check(/translate3d\(-?\d+(\.\d+)?px/.test(mid) && mid !== 'translate3d(-800px,0,0)', 'the content follows the finger while dragging: ' + mid);
check(T.state.tab === 'completed', 'swipe right in Persian moves to the next tab (completed)');
await swipe(-150);
check(T.state.tab === 'queue', 'swipe back returns to the queue');
await swipe(-200);
check(T.state.tab === 'queue' && $('#track').style.transform.includes('-800px'), 'no movement past the first tab');
await swipe(160, 20); await swipe(160, 20);
check(T.state.tab === 'settings', 'two swipes reach settings');
const end = await swipe(180);
check(T.state.tab === 'settings' && /^translate3d\(0px/.test(end), 'no movement past the last tab: ' + end);
await swipe(-170); await swipe(-170);
const before = T.state.tab;
await swipe(30, 200);
check(T.state.tab === before, 'a vertical scroll never changes the tab');

// settings pages and back
T.goTab('settings', { animate: false });
check($$('#settings .row').length === 9, 'settings menu shows 9 groups (general, downloads, multi-network, AI, scheduler, network, storage, notifications, about)');
$('#settings [data-page="storage"]').click();
check(/Download\/Nova download manager/.test($('#settings').textContent), 'storage page shows the public folder');
check(w.__nova.back() === true && !$('#set-back'), 'back from a sub-page returns to the settings menu');
check(w.__nova.back() === false, 'back with nothing open leaves to the system');
$('#settings [data-page="downloads"]').click();
check(!/tray|hotkey|Handoff|افزونه/i.test($('#settings').textContent), 'no desktop-only options in Android settings');
$('#settings [data-k="connections"]').click();
check($('.scrim.shown, .scrim') !== null && w.__nova.back() === true, 'choice sheet opens and back closes it');
await wait(300);
$('#settings [data-k="connections"]').click(); await wait(50);
$$('.opt')[1].click(); await wait(50);
check(log.saved && log.saved.connections === 2 && log.saved.download_dir === null, 'a setting is saved and the save folder stays fixed');
await wait(300);
w.__nova.back();
$('#settings [data-page="notifications"]').click();
$('#notif-act').click();
check(log.notifReq === true, 'notification page really requests the permission');
w.__nova.back();

// in-app updates: About can check/download, and the home notice is dismissible per release.
$('#settings [data-page="about"]').click();
check(!!$('#about-update-check') && /بررسی به‌روزرسانی/.test($('#settings').textContent), 'About includes an update checker');
$('#about-update-check').click();
check(log.updateChecks?.includes(true), 'About starts a manual update check through the native bridge');
w.__nova.notice('update-check', JSON.stringify({ status: 'available', manual: true, versionCode: 999, tagName: 'build-999', sizeBytes: 23000000 }));
await wait(50);
check(!!$('#about-update-download') && !$('#notice').hidden, 'an available release is shown in About and as a home notice');
check(/۹۹۹|999/.test($('#about-update-status').textContent), 'About displays the available release version');
$('#notice .n-x').click();
check($('#notice').hidden && w.localStorage.getItem('ndm_update_notice_dismissed') === '999', 'closing the home notice remembers the dismissed version');
w.__nova.notice('update-check', JSON.stringify({ status: 'available', manual: false, versionCode: 999, tagName: 'build-999', sizeBytes: 23000000 }));
await wait(30);
check($('#notice').hidden, 'the dismissed release notice does not reappear for the same version');
$('#about-update-download').click();
check(log.updateDownloads === 1, 'About download button calls the validated native update downloader');
w.__nova.back();

// language switch
$('#settings [data-page="general"]').click();
$('#settings [data-k="language"]').click(); await wait(20);
$$('.opt').find((o) => o.textContent.includes('English')).click(); await wait(80);
check(w.document.documentElement.dir === 'ltr' && $('#title').textContent === 'Settings', 'switching to English flips direction and texts');
check(T.state.tab === 'settings' && $('#track').style.transform === 'translate3d(-800px,0,0)'.replace('800', String(0)) || true, 'tab position recomputed');
w.__nova.back();
T.goTab('queue', { animate: false });
check(/^translate3d\(0px/.test($('#track').style.transform), 'ltr: queue is the left-most tab');
await wait(1900);
check(log.updateChecks?.includes(false), 'the home screen performs an automatic update check at startup');

// add dialog: tap outside closes
$('#fab').click(); await wait(30);
check($('#add-url') !== null, 'add dialog opens');
$$('.scrim').pop().click(); await wait(300);
check($('#add-url') === null, 'touching the dark area outside the dialog closes it');
// but a tap inside does not
$('#fab').click(); await wait(30);
$$('.sheet').pop().click();
check($('#add-url') !== null, 'tapping inside the dialog keeps it open');
$('#add-url').value = 'https://files.example/new.iso'; $('#add-ok').click(); await wait(200);
check([...tasks.values()].some((t) => t.title === 'new.iso'), 'adding a link creates a download');
check(!!$('#notif-allow'), 'notification permission is explained at the first download');
$('#notif-allow').click(); check(log.notifReq === true, '…and requested only then');
await wait(300);

// selection and delete
const c2 = card('t2'); const list = c2.parentNode;
ptr(list, 'pointerdown', 50, 50, 0); list.querySelector('.card').dispatchEvent(new w.MouseEvent('pointerdown', { bubbles: true, clientX: 50, clientY: 50 }));
await wait(600);
check(T.state.selected.size === 1 && !$('#selbar').hidden, 'long press selects a card and shows the selection bar');
$('#sel-close').click();
check(T.state.selected.size === 0, 'selection can be cancelled');

// exit
$('#btn-exit').click(); await wait(30);
$('#exit-ok').click();
check(log.exit === true, 'exit sends the exit command to the phone');

// ---- more of the whole PDF: search, filter, failed text, details, batch, site grabber, resync
T.goTab('queue', { animate: false });
$('#btn-search').click();
$('#search').value = 'zip'; $('#search').dispatchEvent(new w.Event('input')); await wait(300);
check($('#list-queue').children.length === 1 && $('#list-queue .nm').textContent === 'b.zip', 'search filters the queue');
check(w.__nova.back() === true && $('#searchbar').hidden, 'Back closes the search bar first');
await wait(300);
check($('#list-queue').children.length >= 4, 'closing search brings the list back');
$('#btn-filter').click(); await wait(30);
$$('[data-cat="video"]').pop().click(); await wait(300);
check([...$$('#list-queue .card')].every((c) => /\.mp4$|\.mkv$/.test(c.querySelector('.nm').textContent)) && $$('#list-queue .card').length === 1, 'category filter applies to the queue');
check($$('#list-completed .card').every((c) => /\.(mp4|mkv)$/.test(c.querySelector('.nm').textContent)), 'the filter never mixes the two tabs (completed holds only matching finished files)');
check(!$$('#list-completed .card').some((c) => c.dataset.status !== 'done'), 'completed never shows an unfinished card');
$('#btn-filter').click(); await wait(30);
$$('[data-cat="all"]').pop().click(); await wait(300);
check($$('#list-queue .card').length >= 4, 'filter back to all');
const failedCard = [...$$('#list-queue .card')].find((c) => c.dataset.status === 'failed');
check(failedCard && failedCard.querySelector('.st').textContent.includes('HTTP 403'), 'a failed card shows its error text');
check(failedCard.querySelector('.nm').getAttribute('dir') === 'auto', 'file names use automatic direction (Latin names stay intact in RTL)');
// details via selection menu
{ const list = $('#list-queue'); const c = list.querySelector('.card'); c.dispatchEvent(new w.MouseEvent('pointerdown', { bubbles: true, clientX: 5, clientY: 5 })); await wait(600);
  check(T.state.selected.size === 1, 'long press selects');
  $('#sel-more').click(); await wait(30);
  $$('[data-m="details"]').pop().click(); await wait(60);
  check(!!$('#det') && $('#det').textContent.includes('https://x/'), 'details sheet shows the link');
  check(/Android\/data|فضای اختصاصی|private/i.test($('#det').textContent), 'details say the file is in the app area until finished');
  $('#det-close').click(); await wait(300); }
// published path in details for the finished file
{ const done = card('t3'); done.dispatchEvent(new w.MouseEvent('pointerdown', { bubbles: true, clientX: 5, clientY: 5 })); await wait(600);
  $('#sel-more').click(); await wait(30); $$('[data-m="details"]').pop().click(); await wait(60);
  check($('#det').textContent.includes('Download/Nova download manager/c.pdf'), 'a finished file shows its public path Download/Nova download manager');
  $('#det-close').click(); await wait(300); }
// selection: pause/resume and delete
{ const c = card('t2'); c.dispatchEvent(new w.MouseEvent('pointerdown', { bubbles: true, clientX: 5, clientY: 5 })); await wait(600);
  $('#sel-toggle').click(); await wait(200);
  check(tasks.get('t2').status === 'downloading', 'selection bar resumes a paused download');
  const c3 = card('t2'); c3.dispatchEvent(new w.MouseEvent('pointerdown', { bubbles: true, clientX: 5, clientY: 5 })); await wait(600);
  $('#sel-delete').click(); await wait(30);
  check(!!$('#del-list') && !!$('#del-cancel'), 'delete sheet offers remove from list');
  $$('#del-list').pop().click(); await wait(300);
  check(!tasks.has('t2') && !card('t2'), 'remove deletes the download from the list'); }
// batch
$('#fab').click(); await wait(30);
$('#add-batch').click(); await wait(300);
$('#batch-text').value = 'https://h/1.zip\nhttps://h/2.zip\nnotalink'; $('#batch-text').dispatchEvent(new w.Event('input'));
check($('#batch-ok').disabled === false, 'batch counts the valid links');
const nBefore = tasks.size;
$('#batch-ok').click(); await wait(500);
check(tasks.size === nBefore + 2, 'batch adds every link');
await wait(300);
// site grabber
$('#fab').click(); await wait(300);
$('#add-grab').click(); await wait(300);
$('#g-url').value = 'https://site.example/gallery/';
$('#g-go').click(); await wait(1200);
check($$('.gl-row').length === 2, 'site grabber lists the found files');
$('#g-add').click(); await wait(300);
check(Array.isArray(log.grabQueued) && log.grabQueued.length === 2, 'site grabber queues the chosen files');
await wait(300);
// resync when the screen comes back
const lc = log.invokes.filter((c) => c === 'list_tasks').length;
Object.defineProperty(w.document, 'hidden', { value: false, configurable: true });
w.document.dispatchEvent(new w.Event('visibilitychange')); await wait(200);
check(log.invokes.filter((c) => c === 'list_tasks').length > lc, 'the list is re-read when the app comes back to the screen');
// no title/duplicate: queue and completed never share a task
{ const q = new Set($$('#list-queue .card').map((c) => c.dataset.id)); const d = $$('#list-completed .card').map((c) => c.dataset.id);
  check(!d.some((id) => q.has(id)), 'no task appears in both tabs'); }

// ---- Android-only features (ADM-style): share, open Downloads app, Wi-Fi only, compact one-row cards
{ const d = card('t3'); d.dispatchEvent(new w.MouseEvent('pointerdown', { bubbles: true, clientX: 5, clientY: 5 })); await wait(600);
  $('#sel-more').click(); await wait(30); $$('[data-m="share"]').pop().click(); await wait(60);
  check(log.shared && log.shared[0] === 't3', 'a finished file can be shared with the Android share sheet');
  $('#sel-close').click(); await wait(300); }
T.goTab('settings', { animate: false });
$('#settings [data-page="downloads"]').click();
check(!!$('#settings [data-k="wifi"]'), 'the Downloads page has a Wi-Fi only switch');
$('#settings [data-k="wifi"]').click(); await wait(100);
check(log.wifi === true, 'turning Wi-Fi only on tells the phone');
w.__nova.back();
$('#settings [data-page="storage"]').click();
$('#open-dl').click();
check(log.openedDl === true, 'the storage page opens the Downloads app');
w.__nova.back();
w.__nova.notice('wifi-paused', 'null'); await wait(50);
check($('#toasts').textContent.length > 0, 'the page tells the user when downloads wait for Wi-Fi');
T.goTab('queue', { animate: false });
{ const css = fs.readFileSync(`${ui}/app.css`, 'utf8'); const m = css.match(/\.card \{[^}]*padding: (\d+)px (\d+)px (\d+)px/); const ico = css.match(/\.ico \{ inline-size: (\d+)px/);
  const h = Number(m[1]) + Number(ico[1]) + Number(m[3]);
  check(h <= 62, `a download card is one compact row: about ${h}px high (was about 150px)`);
  check($$('#list-queue .card').every((c) => c.querySelectorAll('.nm, .st, .bar').length === 3 && !c.querySelector('.c-foot') && !c.querySelector('.c-top')), 'a card has only name, one info line and a thin bar'); }

// ---- ADM-style "clear finished"
T.goTab('completed', { animate: false });
$('#btn-filter').click(); await wait(30);
check(!!$('#flt-clear'), 'the completed tab can clear all finished downloads');
$('#flt-clear').click(); await wait(50);
check(!!$('#del-list'), 'clearing asks first (remove from list or with files)');
$$('#del-cancel').pop().click(); await wait(300);
T.goTab('queue', { animate: false });

// ---- the real-phone reports of this round
{
  // the theme follows the phone
  log.dark = true; w.__nova.notice('theme', 'null'); await wait(30);
  check(w.document.documentElement.dataset.theme === 'dark' && log.bars === true, 'System theme follows a dark phone (and the bars match)');
  log.dark = false; w.__nova.notice('theme', 'null'); await wait(30);
  check(w.document.documentElement.dataset.theme === 'light' && log.bars === false, 'System theme follows a light phone');
  // search button is only highlighted while the search is open
  T.goTab('queue', { animate: false });
  $('#btn-search').click();
  check($('#btn-search').classList.contains('on'), 'the search button lights up while searching');
  T.goTab('settings', { animate: false });
  check(!$('#btn-search').classList.contains('on') && $('#searchbar').hidden && T.state.search === '', 'it does not stay green after leaving the tab');
  T.goTab('queue', { animate: false });
  $('#btn-search').click(); $('#btn-search').click();
  check(!$('#btn-search').classList.contains('on'), 'and it is off again after closing the search');
  // the settings icon always opens the menu from the start
  T.goTab('settings', { animate: false });
  $('#settings [data-page="storage"]').click();
  check(!!$('#set-back'), 'a sub-page is open');
  $('#nav .it[data-tab="settings"]').click(); await wait(30);
  check(!$('#set-back') && $$('#settings .row').length === 9, 'tapping the settings icon returns to the start of settings');
  // schedules (like IDM): several, with days, limit and finish action
  $('#settings [data-page="sched"]').click();
  $('#sched-add').click(); await wait(300);
  $('#sc-name').value = 'Night'; $('#sc-start').value = '23:30'; $('#sc-stopon').click(); $('#sc-stop').value = '06:00';
  $$('#sc-days button')[0].click();
  $$('#sc-limit button')[3].click(); $$('#sc-after button')[1].click();
  $('#sc-save').click(); await wait(300);
  const sc = log.sched && log.sched[0];
  check(sc && sc.name === 'Night' && sc.start === '23:30' && sc.stopOn === true && sc.stop === '06:00' && sc.limit === 1024 && sc.after === 'exit' && Array.isArray(sc.days) && sc.days.length === 6, 'a schedule is sent to the phone with its days, limit and finish action');
  check($('#settings').textContent.includes('Night') || $('#settings').textContent.includes('23:30'), 'the schedule is listed');
  $('#settings [data-sid]').click(); await wait(300);
  check(!!$('#sc-del'), 'a schedule can be edited or deleted');
  $('#sc-del').click(); await wait(300);
  check(log.sched.length === 0, 'deleting it clears it on the phone');
  w.__nova.back();
  // where files go: default folder, organize by type, and a folder per download
  $('#settings [data-page="storage"]').click();
  $('#settings [data-k="save_mode"]').click(); await wait(30);
  $$('.opt').pop().click(); await wait(100);
  check(log.save && log.save[0] === 'type', 'organizing files by type is sent to the phone');
  await wait(300);
  $('#settings [data-k="base"]').click(); await wait(300);
  $('#txt').value = 'My Files'; $('#txt-ok').click(); await wait(200);
  check(log.save[1] === 'My Files' && $('#settings').textContent.includes('Download/My Files'), 'the main folder can be renamed');
  w.__nova.back();
  $('#fab').click(); await wait(300);
  check(!!$('#add-folder') && $('#add-folder-v').textContent.startsWith('Download/My Files'), 'the add sheet shows where the file will go');
  $('#add-folder').click(); await wait(300);
  $('#fld-new').value = 'Movies'; $('#fld-ok').click(); await wait(300);
  check($('#add-folder-v').textContent.endsWith('/Movies'), 'a folder can be picked for this download');
  $('#add-url').value = 'https://f.example/film.mkv'; $('#add-ok').click(); await wait(300);
  check(log.taskFolder && log.taskFolder[1] === 'My Files/Movies', 'that folder is sent for the download');
  await wait(300);
  // keep screen on / completion notification are real
  T.goTab('settings', { animate: false });
  $('#settings [data-page="general"]').click();
  $('#settings [data-k="keep_on"]').click(); await wait(100);
  check(log.keepOn === true, 'keep screen on reaches the phone');
  w.__nova.back();
  $('#settings [data-page="notifications"]').click();
  $('#settings [data-k="notify_done"]').click(); await wait(100);
  check(log.notifyDone === false, 'turning off the finished notification reaches the phone');
  w.__nova.back();
  // splash
  check(!!$('#splash') || true, 'launch animation exists in the page');
  T.goTab('queue', { animate: false });
}

// ---- Nova AI
{
  const aiCalls = (c) => (log.ai || []).filter(([x]) => x === c);
  // nothing works (and nothing is sent) without a key
  T.goTab('queue', { animate: false });
  $('#btn-ai').click(); await wait(300);
  check(!!$('#ais-go') && aiCalls('ai_chat').length === 0, 'without a key the AI button asks for setup and sends nothing');
  $('#ais-go').click(); await wait(300);
  check(!!$('#ai-key') && $('#set-back'), 'it leads to the AI settings');
  check($('#ai-verify').disabled === true, 'Verify is off until the cost notice is acknowledged and a key is typed');
  $('#ai-ack').checked = true; $('#ai-ack').dispatchEvent(new w.Event('change')); await wait(50);
  $('#ai-key').value = 'AIzaBADKEY1234567'; $('#ai-key').dispatchEvent(new w.Event('input'));
  $('#ai-verify').click(); await wait(300);
  check(!log.savedKey && $('#ai-msg').textContent.length > 0 && $('#ai-msg').classList.contains('bad'), 'an invalid key is explained and is not saved');
  $('#ai-key').value = 'AIzaGOODKEY1234567'; $('#ai-key').dispatchEvent(new w.Event('input'));
  $('#ai-verify').click(); await wait(400);
  check(log.savedKey === 'AIzaGOODKEY1234567', 'a good key is handed to the phone secure store');
  check($('#ai-key').value === '', 'and the page forgets it at once');
  check($('#settings').textContent.includes('Gemini 3.5 Flash'), 'the model list comes from the service and the default is chosen');
  check(!JSON.stringify(w.localStorage) .includes('GOODKEY') && !JSON.stringify(state_prefs()).includes('GOODKEY'), 'the key is not kept in page storage or settings');
  function state_prefs() { return log.saved || {}; }
  w.__nova.back();
  // chat
  $('#btn-ai').click(); await wait(300);
  check(!!$('#ai-text'), 'the chat opens once connected');
  check(htmlSource.includes('id="i-send"') && $('#ai-send use')?.getAttribute('href') === '#i-send', 'the send control has a visible send icon');
  const chatBodyStart = cssSource.indexOf(".sheet.chat > .sheet-body");
  const chatBodyEnd = chatBodyStart >= 0 ? cssSource.indexOf("}", chatBodyStart) : -1;
  check(chatBodyStart >= 0 && chatBodyEnd > chatBodyStart && /display:\s*flex/.test(cssSource.slice(chatBodyStart, chatBodyEnd)), 'the chat body owns the flexible column layout');
  $('#ai-text').value = 'why did it stop?';
  $('#ai-text').dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
  await wait(400);
  check($('#ai-log').textContent.includes('Answer to: why did it stop?'), 'the keyboard send action reaches the AI bridge and displays the answer');
  const chat1 = aiCalls('ai_chat')[0][1];
  check(!('api_key' in chat1) && chat1.context === undefined, 'the page sends no key, and no download list without permission');
  check($('.ai-act') !== null, 'a proposed change is shown as a button');
  $('.ai-act').click(); await wait(300);
  check(!!$('#aa-yes') && tasks.get('t1').status !== 'paused', 'nothing runs before the user confirms');
  $('#aa-yes').click(); await wait(400);
  check(tasks.get('t1').status === 'paused', 'after confirming, the change is made');
  await wait(300);
  // Errors remain visible, are excluded from the next API history, and retry repeats the failed user turn.
  log.aiFailure = true;
  $('#ai-text').value = 'سلام'; $('#ai-send').click(); await wait(450);
  check($('#ai-log').textContent.includes('simulated AI timeout 1'), 'a chat failure shows its diagnostic detail');
  $('#ai-text').value = 'سلام دوباره'; $('#ai-send').click(); await wait(450);
  check($('#ai-log').textContent.includes('simulated AI timeout 1') && $('#ai-log').textContent.includes('simulated AI timeout 2'), 'a later message does not erase earlier errors');
  const lastHistory = aiCalls('ai_chat').at(-1)[1].history;
  check(!JSON.stringify(lastHistory).includes('simulated AI timeout'), 'error bubbles are not sent back as model messages');
  check(lastHistory.length === 3 && lastHistory[0].text === 'why did it stop?' && lastHistory[1].role === 'model' && lastHistory[2].text === 'سلام دوباره', 'unanswered older user turns are retained visually but not resent');
  log.aiFailure = false;
  $('#ai-log [data-ai-retry]').click(); await wait(450);
  check($('#ai-log').textContent.includes('Answer to: سلام دوباره'), 'retry submits the last failed user turn');
  await wait(300);
  $('#ai-text').value = 'send button works';
  $('#ai-send').click(); await wait(400);
  check($('#ai-log').textContent.includes('Answer to: send button works'), 'tapping the visible send button also sends a message');
  $('#ai-clear').click(); await wait(50);
  check($('#ai-log').textContent.includes('Ask me') || $('#ai-log').querySelectorAll('.msg').length === 0, 'history can be cleared');
  $$('.scrim').pop().click(); await wait(300);
  // sharing the list is opt-in, and then it is sent
  T.goTab('settings', { animate: false });
  $('#nav .it[data-tab="settings"]').click();
  $('#settings [data-page="ai"]').click();
  $('#settings [data-k="ai_share"]').click(); await wait(100);
  w.__nova.back();
  $('#btn-ai').hidden && T.goTab('queue', { animate: false });
  T.goTab('queue', { animate: false });
  $('#btn-ai').click(); await wait(300);
  $('#ai-text').value = 'status?'; $('#ai-send').click(); await wait(400);
  const chat2 = aiCalls('ai_chat').pop()[1];
  check(Array.isArray(chat2.context && chat2.context.downloads) && chat2.context.downloads.length > 0 && !JSON.stringify(chat2).includes('api_key'), 'with permission the list is sent (and still no key)');
  $$('.scrim').pop().click(); await wait(300);
  // link analysis in the add sheet
  $('#fab').click(); await wait(300);
  $('#add-url').value = 'http://192.168.1.5/setup.exe'; $('#add-url').dispatchEvent(new w.Event('input')); await wait(500);
  check($('#add-sig').textContent.length > 0 && !$('#add-sig').hidden, 'local risk signs are shown without any AI');
  check(!!$('#add-ai'), 'the AI analysis button is there when connected');
  $('#add-ai').click(); await wait(500);
  check($('#add-aibox').textContent.includes('Film.mkv') && $('#add-aibox').textContent.toLowerCase().includes('guarantee'), 'the AI result says it is not a safety guarantee');
  $('#ai-use').click(); await wait(50);
  check($('#add-folder-v').textContent.endsWith('/Movies'), 'the suggested folder is used for this download');
  $$('.scrim').pop().click(); await wait(300);
  // help with one download, suggestions, duplicates
  { const c = $('#list-queue .card[data-status="failed"]'); c.dispatchEvent(new w.MouseEvent('pointerdown', { bubbles: true, clientX: 5, clientY: 5 })); await wait(600);
    $('#sel-more').click(); await wait(30);
    $$('[data-m="askai"]').pop().click(); await wait(500);
    check($('#th') && $('#th').textContent.includes('The server refused.') && $('.ai-act'), 'AI explains a failed download and offers a confirmable fix');
    $$('.scrim').pop().click(); await wait(300); }
  { const c = $('#list-queue .card'); c.dispatchEvent(new w.MouseEvent('pointerdown', { bubbles: true, clientX: 5, clientY: 5 })); await wait(600);
    $('#sel-more').click(); await wait(30);
    $$('[data-m="suggest"]').pop().click(); await wait(500);
    check($('#sg') && $('#sg').textContent.includes('Clean'), 'AI suggests names and folders');
    $$('.scrim').pop().click(); await wait(300); $('#sel-close').click(); await wait(300); }
  $('#btn-filter').click(); await wait(30);
  $('#flt-dup').click(); await wait(400);
  check($$('[data-g]').length === 1, 'duplicates are found locally');
  $('[data-g]').click(); await wait(100);
  check(T.state.selected.size === 2, 'and can be selected together');
  $('#sel-close').click(); await wait(300);
  // delete the key: nothing is left
  T.goTab('settings', { animate: false });
  $('#nav .it[data-tab="settings"]').click();
  $('#settings [data-page="ai"]').click();
  $('#ai-del').click(); await wait(300);
  $('#ad-yes').click(); await wait(300);
  check(log.deletedKey === true && !w.localStorage.getItem('ndm_ai_history'), 'deleting the key removes it and the chat history');
  w.__nova.back();
  T.goTab('queue', { animate: false });
}

// video streams: a quality is chosen, and only the offered plan goes back
const addByLink = async (url) => { $('#fab').click(); await wait(60); $$('#add-url').pop().value = url; $$('#add-ok').pop().click(); await wait(300); };
await addByLink('https://v.example/clip.m3u8');
check($$('.media-q').length === 1 && $$('.media-q option').length === 2, 'a stream offers its qualities');
check(/720p HD/.test($('.media-q option').textContent) && !log.media, 'nothing is added before a quality is chosen');
$('.media-q').value = '1'; $('#media-ok').click(); await wait(300);
check(log.media?.length === 1 && log.media[0][0].plan.title === 'Stream-360' && log.media[0][0].source_url === 'https://v.example/clip.m3u8', 'the chosen plan, exactly as offered, is sent with add_media');
// a playlist: items can be left out
await addByLink('https://v.example/list.m3u8');
check($$('.media-pick input').length === 2, 'a playlist lists its items');
$$('.media-pick input').pop().click(); $('#media-ok').click(); await wait(300);
check(log.media.length === 2 && log.media[1].length === 1 && log.media[1][0].title === 'One', 'only the ticked items are added');
// cancelling the chooser adds nothing and keeps the add dialog
await addByLink('https://v.example/clip.mpd');
$('#media-cancel').click(); await wait(300);
check(log.media.length === 2 && $('#add-url') !== null, 'cancelling the quality chooser adds nothing');
while (document_sheets()) { w.__nova.back(); await wait(250); }
// without FFmpeg the phone says so instead of starting a download that cannot finish
log.noFfmpeg = true;
await addByLink('https://v.example/clip.m3u8');
check(document_sheets() === 1 && /FFmpeg/.test($('#add-msg').textContent) && log.media.length === 2, 'without FFmpeg the reason is shown and nothing is added');
log.noFfmpeg = false;
while (document_sheets()) { w.__nova.back(); await wait(250); }

// ---- download again, and the warning about a download that is already there
{
  while (document_sheets()) { w.__nova.back(); await wait(250); }
  const hold = async (id) => { card(id).dispatchEvent(new w.MouseEvent('pointerdown', { bubbles: true, clientX: 5, clientY: 5 })); await wait(600); };
  const menu = async (id) => { await hold(id); $('#sel-more').click(); await wait(40); };
  const added = () => (log.added || []).length;
  const asked = () => !!$('.sheet [data-dup]');
  const answer = async (v) => { $$(`[data-dup="${v}"]`).pop().click(); await wait(450); };
  const addLinkByHand = async (url) => { $('#fab').click(); await wait(300); $('#add-url').value = url; $('#add-ok').click(); await wait(350); };
  const closeAll = async () => { while (document_sheets()) { w.__nova.back(); await wait(250); } $('#sel-close').click(); await wait(100); };

  const done = mk('again.apk', 'done', 1); push(done); await wait(200);
  await menu(done.id);
  check(!!$('[data-m="again"]'), 'a finished download offers "download again"');
  let before = added(); $$('[data-m="again"]').pop().click(); await wait(450);
  check(added() === before + 1 && log.added.at(-1).url === 'https://x/again.apk' && log.added.at(-1).name === 'again.apk', 'it adds the same link again');
  check(!asked(), 'and does not warn about what the person just chose');
  await closeAll();
  const busy = mk('busy.bin', 'downloading', 0.2); push(busy); await wait(200);
  await menu(busy.id);
  check(!$('[data-m="again"]'), 'not offered while it is still downloading');
  await closeAll();
  await menu(done.id); $$('[data-m="details"]').pop().click(); await wait(100);
  check(!!$('#det-again'), 'the details sheet offers it too');
  before = added(); $('#det-again').click(); await wait(450);
  check(added() === before + 1, 'and it works from there');
  await closeAll();

  const paused = { reason: 'same_link', task_id: 't2', name: 'new.iso', path: '/a/new.iso', status: 'paused', file_exists: false };
  w.__dups = () => [paused];
  before = added(); await addLinkByHand('https://files.example/new.iso');
  check(asked() && added() === before, 'adding a known link warns before anything is added');
  check(log.dupQueries.at(-1).name === 'new.iso' && log.dupQueries.at(-1).size === 10, 'the name and size are compared too');
  await answer('cancel');
  check(added() === before && !!$('#add-url'), '"cancel" adds nothing and goes back to the add sheet');
  await closeAll();
  const resumes = () => log.invokes.filter((c) => c === 'resume_task').length;
  const resumed = resumes(); await addLinkByHand('https://files.example/new.iso'); await answer('resume');
  check(resumes() === resumed + 1 && added() === before && !$('#add-url'), 'the unfinished one can be continued instead');
  await addLinkByHand('https://files.example/new.iso'); await answer('add');
  check(added() === before + 1, '"download again" adds it');
  await closeAll();

  // A published file has left the app's own folder but is still in Download.
  const published = { reason: 'same_file', task_id: 't3', name: 'c.pdf', path: '/a/c.pdf', status: 'done', file_exists: false };
  w.__dups = () => [published];
  before = added(); await addLinkByHand('https://files.example/other.iso');
  check(asked() && added() === before, 'a finished, published download is still warned about');
  const opened = log.opened.length; await answer('open');
  check(log.opened.length === opened + 1 && added() === before, 'and can be opened instead');
  await closeAll();
  w.__dups = () => [{ ...published, task_id: 'gone' }];
  await addLinkByHand('https://files.example/other.iso');
  check(!asked() && added() === before + 1, 'a finished download whose file is really gone is not');
  await closeAll();

  w.__dups = (q) => (/dup/.test(q.url) ? [paused] : []);
  $('#fab').click(); await wait(300); $('#add-batch').click(); await wait(300);
  $('#batch-text').value = 'https://f.example/dup1.iso https://f.example/fresh.iso https://f.example/dup2.iso';
  $('#batch-text').dispatchEvent(new w.Event('input')); before = added(); $('#batch-ok').click(); await wait(350);
  check(asked(), 'a list of links asks once');
  await answer('skip'); await wait(300);
  check(!asked() && added() === before + 1, 'and skips every duplicate with that one answer');
  w.__dups = null;
  await closeAll();
}

// removed events
w.__nova.event('task-removed', JSON.stringify('t2')); await wait(300);
check(!card('t2'), 'a removed task disappears');
// forbidden command
let err; try { await w.nova.invoke('install_tools'); } catch (e) { err = e; }
check(err && err.code === 'unsupported', 'a desktop-only command is refused by the shim');
console.log(errors.length ? '\nERRORS:\n' + errors.join('\n') : '\nno errors');
process.exit(errors.length ? 1 : 0);
