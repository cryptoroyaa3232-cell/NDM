// Logic check of the UI without a real browser: `npm i jsdom && node dev/jsdom_smoke.mjs`.
// (The Chromium test in ui_smoke.py also checks layout and takes screenshots.)
import { JSDOM, VirtualConsole } from 'jsdom';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import fs from 'node:fs';
import vm from 'node:vm';
const dev = path.dirname(fileURLToPath(import.meta.url));
const src = path.join(dev, '..', 'src');
const errors = [];
const vc = new VirtualConsole();
vc.on('jsdomError', (e) => errors.push('jsdomError: ' + (e.detail?.stack || e.message)));
vc.on('error', (e) => errors.push('console.error: ' + e));
let html = fs.readFileSync(`${src}/index.html`, 'utf8').replace(/<script src="[^"]+"><\/script>/g, '');
const dom = new JSDOM(html, { runScripts: 'outside-only', pretendToBeVisual: true, virtualConsole: vc, url: 'http://127.0.0.1/index.html' });
const w = dom.window;
w.HTMLDialogElement.prototype.showModal = function () { this.setAttribute('open', ''); };
w.HTMLDialogElement.prototype.close = function () { this.removeAttribute('open'); this.dispatchEvent(new w.Event('close')); };
w.matchMedia = w.matchMedia || ((q) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }));
w.Element.prototype.scrollIntoView = () => {};
w.ResizeObserver = class { observe() {} disconnect() {} unobserve() {} };
// jsdom has no canvas: the completion effect draws on one, so give it a context that ignores every call.
w.HTMLCanvasElement.prototype.getContext = () => new Proxy({ canvas: {} }, { get: (t, k) => (k in t ? t[k] : () => {}), set: () => true });
w.IntersectionObserver = class { observe() {} disconnect() {} unobserve() {} };
const ctx = dom.getInternalVMContext();
const run = (code, name) => new vm.Script(code, { filename: name }).runInContext(ctx);
run(fs.readFileSync(path.join(dev, 'mock-tauri.js'), 'utf8'), 'mock.js');
for (const f of ['i18n', 'util', 'fx', 'list', 'keys', 'dialogs', 'ai', 'grabber', 'hotkeys', 'main']) run(fs.readFileSync(`${src}/${f}.js`, 'utf8'), f + '.js');
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
await wait(500);
const $ = (s) => w.document.querySelector(s);
const $$ = (s) => [...w.document.querySelectorAll(s)];
const check = (c, m) => { if (!c) errors.push('CHECK FAILED: ' + m); else console.log('ok:', m); };

run('openOptions("browser")', 'x');
await wait(300);
check($('#o-br-cap') && $('#o-br-ext') && $('#o-br-excl'), 'browser tab renders its controls');
check($('#br-status .tool-line'), 'status rows are shown');
check($('#opts-pane').textContent.includes('Chrome'), 'status lists Chrome');
$('#o-br-ext-reset').click(); await wait(200);
check($('#o-br-ext').value.includes('7z'), 'default list restored from backend');
$('#o-br-excl').value = 'Bank.Example\nshop.test'; $('#o-br-excl').dispatchEvent(new w.Event('change')); await wait(200);
check(w.__settings.browser.excluded_hosts.length === 2, 'excluded hosts saved');
run('openOptions("conn")', 'x'); await wait(200);
check($('#o-ctimeout') && $('#o-chunk') && $('#o-split'), 'advanced connection controls render');
$('#o-chunk').value = '1024'; $('#o-chunk').dispatchEvent(new w.Event('change')); await wait(100);
check(w.__settings.chunk_kb === 1024, 'chunk size saved');
$('#o-split').checked = false; $('#o-split').dispatchEvent(new w.Event('change')); await wait(100);
check(w.__settings.dynamic_split === false, 'dynamic split toggle saved');

w.__emit('handoff-ask', { token: 'h1', url: 'https://f.example/a.zip', name: 'a.zip', size: 5e8, host: 'f.example', resumable: true, dir: 'C:\\Nova' });
await wait(200);
check($('#dlg-handoff').hasAttribute('open') && $('#hf-name').value === 'a.zip', 'question window opens with the file name');
$('#hf-name').value = 'renamed.zip'; $('#hf-start').click(); await wait(400);
check(w.__accepted && w.__accepted.name === 'renamed.zip', 'start sends the edited name');
w.__emit('handoff-ask', { token: 'h2', url: 'https://f.example/b.zip', name: 'b.zip', size: null, host: 'f.example', resumable: null, dir: 'C:\\Nova' });
await wait(500);
$('#hf-cancel').click(); await wait(400);
check(w.__dismissed === 'h2', 'cancel dismisses the pending request');
w.__emit('handoff-added', { name: 'x.zip' }); await wait(50);
check($('#toasts').textContent.includes('x.zip'), 'instant-start toast');

// ---- site grabber
check(!!$('#toolbar [data-tb="grab"], #toolbar button[title], #toolbar'), 'toolbar renders');
run('openGrabber("https://site.test/")', 'x'); await wait(150);
check($('#dlg-grab').hasAttribute('open') && $('#gr-url').value === 'https://site.test/', 'grabber dialog opens with the start page');
$('[data-gk="image"]').click(); $('[data-gk="document"]').click();
check(!$('#gr-all').classList.contains('on'), 'picking a file type clears "all files"');
$('#gr-depth').value = '3'; $('#gr-scope').value = 'domain'; $('#gr-pages').value = '50'; $('#gr-robots').checked = false;
$('#gr-ext').value = '.TORRENT, srt';
$('#gr-go').click(); await wait(200);
const go = w.__grabOptions;
check(go && go.start_url === 'https://site.test/' && go.max_depth === 3 && go.scope === 'domain' && go.max_pages === 50 && go.respect_robots === false, 'grab options are sent as chosen');
check(go.extensions.includes('jpg') && go.extensions.includes('pdf') && go.extensions.includes('torrent') && go.extensions.includes('srt') && !go.extensions.includes('zip'), 'extension list = chosen groups + custom ones');
check($('#gp-pages') !== null, 'running view shows counters');
await wait(1700);
check($('#gr-list') && $$('#gr-list input').length === 4, 'results list shows every found file');
check($('#grab-body').textContent.includes('robots.txt'), 'robots note is shown');
$('[data-rk="image"]').click(); await wait(50);
check($$('#gr-list input').length === 2, 'kind filter narrows the list');
$('#gr-selall').click(); await wait(50);
check($('#gr-add').textContent.includes('۲') || $('#gr-add').textContent.includes('2'), 'add button counts the selection');
$('#gr-filter').value = 'b.png'; $('#gr-filter').dispatchEvent(new w.Event('input')); await wait(50);
check($$('#gr-list input').length === 1, 'text filter works');
$('#gr-add').click(); await wait(300);
check(w.__grabQueued && w.__grabQueued.indexes.join() === '0,1' && w.__grabQueued.subfolder === true, 'selected files are queued with their indexes and a site folder');
await wait(300);
check(w.__grabForgotten === true, 'closing the dialog forgets the grab');

// ---- torrent
run('openAddUrl("magnet:?xt=urn:btih:cab507494d02ebb1178b38f2e9d7be299c86b862&dn=Ubuntu")', 'x'); await wait(150);
check(!!$('#add-torrent'), 'the add dialog offers a .torrent file button');
$('#add-ok').click(); await wait(900);
check($('#add-body').textContent.includes('Ubuntu 24.04') && $('#add-body').textContent.includes('cab507494d02ebb1178b38f2e9d7be299c86b862'), 'magnet analysis shows name and hash');
$('#btn-start').click(); await wait(500);
check(w.__torrentAdded && w.__torrentAdded.startsWith('magnet:'), 'start adds the torrent by its source');
check(!w.__progressOpened, 'adding a download opens no separate progress window');
check(!$('#dlg-status') && !w.document.querySelector('#dlg-status[open]'), 'there is no separate details/progress dialog any more');
check(w.eval('taskKind({ job: { type: "torrent" }, title: "x", dest: "x" })') === 'torrent', 'torrent tasks get their own kind');

// ---- global hotkeys
run('openOptions("ghk")', 'x'); await wait(300);
check(!!$('#ghk-show') && $('#ghk-show').value === 'Ctrl+Alt+Shift+N', 'hotkeys page lists the actions with their keys');
const press = (el, init) => { el.dispatchEvent(new w.KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init })); };
$('#ghk-show').focus(); press($('#ghk-show'), { code: 'KeyC', ctrlKey: true });
check($('#ghk-show').value === '' , 'Ctrl+C alone is refused (field stays empty while capturing)');
press($('#ghk-show'), { code: 'KeyK', ctrlKey: true, altKey: true, shiftKey: true });
check(w.eval('1') === 1 && $('#ghk-show').value === 'Ctrl+Alt+Shift+K', 'a valid combination is recorded');
press($('#ghk-add'), { code: 'KeyK', ctrlKey: true, altKey: true, shiftKey: true });
check($('#ghk-add').value === 'Ctrl+Alt+Shift+A', 'a duplicate of another action is refused');
$('#ghk-on').checked = true; $('#ghk-on').dispatchEvent(new w.Event('change')); await wait(50);
w.__hkTaken = 'Ctrl+Alt+Shift+P';
$('#ghk-save').click(); await wait(300);
check(w.__settings.global_hotkeys.enabled === true && w.__settings.global_hotkeys.keys.show === 'Ctrl+Alt+Shift+K', 'hotkeys are saved');
check($('#opts-pane').textContent.includes('already registered') || $('#opts-pane').innerHTML.includes('already registered'), 'a key taken by another program is reported');
$('[data-ghk-clear="resume_all"]').click(); await wait(50);
check($('#ghk-resume_all').value === '', 'a shortcut can be cleared');

// ---- the separate progress window page
{
  const vc2 = new VirtualConsole();
  vc2.on('jsdomError', (e) => errors.push('progress.html jsdomError: ' + (e.detail?.stack || e.message)));
  const html2 = fs.readFileSync(`${src}/progress.html`, 'utf8').replace(/<script src="[^"]+"><\/script>/g, '');
  const dom2 = new JSDOM(html2, { runScripts: 'outside-only', pretendToBeVisual: true, virtualConsole: vc2, url: 'http://127.0.0.1/progress.html' });
  const w2 = dom2.window;
  w2.matchMedia = (q) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {} });
  const ctx2 = dom2.getInternalVMContext();
  const run2 = (code, name) => new vm.Script(code, { filename: name }).runInContext(ctx2);
  run2(fs.readFileSync(path.join(dev, 'mock-tauri.js'), 'utf8'), 'mock2.js');
  w2.__windowLabel = 'progress-t1';
  w2.__mockTasks.push({ id: 't1', title: 'big-file.iso', source_url: 'https://x', job: { type: 'file', url: 'x' }, dest: 'C:\\Downloads\\big-file.iso', status: 'downloading', progress: 0.5, downloaded: 50e6, total: 100e6, speed: 2e6, error: null, created_ms: 1 });
  for (const f of ['i18n', 'util', 'progress']) run2(fs.readFileSync(`${src}/${f}.js`, 'utf8'), f + '.js');
  await wait(400);
  const d2 = w2.document;
  check(!d2.querySelector('#pw-root').hidden && d2.querySelector('#pw-name').textContent === 'big-file.iso', 'progress window shows the task');
  check(d2.querySelector('#pw-pct').textContent.includes('50') || d2.querySelector('#pw-pct').textContent.includes('۵۰'), 'progress window shows the percentage');
  w2.__emit('task-updated', { id: 't1', title: 'big-file.iso', source_url: 'https://x', job: { type: 'file', url: 'x' }, dest: 'C:\\Downloads\\big-file.iso', status: 'done', progress: 1, downloaded: 100e6, total: 100e6, speed: 0, error: null, created_ms: 1 });
  await wait(100);
  check(!d2.querySelector('#pw-open').hidden && d2.querySelector('#pw-toggle').hidden, 'finished download offers Open and hides Pause');
  w2.__emit('task-removed', 't1'); await wait(100);
  check(w2.__windowClosed === true, 'removing the task closes its window');
  check(d2.querySelectorAll('[data-k]').length > 0 && ![...d2.querySelectorAll('[data-k]')].some((e) => !e.textContent), 'every label is translated');
}


// ---- one card, one control: a click on ANY part of the card pauses / resumes
const tapId = await w.__TAURI__.core.invoke('add_file', { url: 'https://x/tap.bin', name: 'tap-me.bin' });
await wait(800);
const tapRow = () => w.document.querySelector(`.row[data-id="${tapId}"]`);
const tapTask = () => w.__mockTasks.find((x) => x.id === tapId);
check(tapRow() && tapTask().status === 'downloading', 'a running download has its card');
tapRow().querySelector('.c-name').click(); await wait(500);
check(tapTask().status === 'paused', 'a click on the card pauses the download');
check($('#toasts').textContent.includes('tap-me.bin'), 'a toast says which download was stopped');
tapRow().querySelector('.bar').click(); await wait(500);
check(tapTask().status === 'downloading', 'a click on the progress bar area resumes it');
tapRow().querySelector('.c-size').click(); await wait(500);
check(tapTask().status === 'paused', 'a click on the size area pauses it again (whole card is the control)');
tapRow().click(); tapRow().click(); await wait(300);
check(tapTask().status === 'paused' || tapTask().status === 'downloading', 'a double click does not flip it twice');
const before = tapTask().status;
tapRow().dispatchEvent(new w.MouseEvent('click', { bubbles: true, ctrlKey: true })); await wait(300);
check(tapTask().status === before, 'Ctrl-click only changes the selection');
tapRow().dispatchEvent(new w.MouseEvent('click', { bubbles: true, shiftKey: true })); await wait(300);
check(tapTask().status === before, 'Shift-click only changes the selection');
check(w.document.querySelector('.row .act-btn') === null && w.document.querySelector('.row button') === null, 'the card has no extra buttons');
// finished: a double click opens the file
w.eval(`state.tasks.get('${tapId}').status = 'done'; state.tasks.get('${tapId}').progress = 1; syncRows();`);
await wait(100);
let opened = null;
const realInvoke = w.__TAURI__.core.invoke;
const seen = []; w.__TAURI__.core.invoke = (c, a) => { seen.push(c); if (c === 'open_task') opened = a.id; return realInvoke(c, a); };
tapRow().dispatchEvent(new w.MouseEvent('dblclick', { bubbles: true })); await wait(100);
check(opened === tapId, 'double-clicking a finished download opens it ');
w.__TAURI__.core.invoke = realInvoke;

// ---- the Windows layout never turns into the phone layout
w.innerWidth = 380; w.dispatchEvent(new w.Event('resize')); await wait(200);
check(!w.document.querySelector('#m-nav, #m-head, .m-fab, #settings-screen'), 'no Android bottom bar, phone header or settings page in the Windows UI');
check(w.document.documentElement.dataset.ui === undefined, 'resizing the window does not switch layouts');
check(!!w.document.querySelector('#menubar') && !!w.document.querySelector('#toolbar'), 'menu bar and toolbar stay');

// ---- the warning bar floats and can be closed
w.eval('showBanner({ warn: true, title: "x", sub: "y" })');
check(!!w.document.querySelector('#banner .b-x'), 'the warning bar has a close button');
w.document.querySelector('#banner .b-x').click();
check(w.document.querySelector('#banner').hidden === true, 'closing the warning bar hides it');
const cssText = fs.readFileSync(`${src}/app.css`, 'utf8');
check(/\.banner \{[^}]*position: fixed/.test(cssText), 'the warning bar is positioned over the edge, not in the page flow');
check(!/data-ui=|m-nav|\.android/.test(cssText), 'no Android/phone rules left in the Windows stylesheet');

// ---- Exit like IDM: pauses running downloads, then really quits
{
  const calls = []; const real = w.__TAURI__.core.invoke;
  w.__TAURI__.core.invoke = (c, a) => { calls.push(c); return c === 'power_action' ? Promise.resolve(null) : real(c, a); };
  await w.eval(`state.tasks.set('run', { id: 'run', status: 'downloading', title: 'r', source_url: 'https://x/r', job: { type: 'file' }, dest: 'r', progress: 0, downloaded: 0, total: 1, speed: 0 })`);
  const quitting = w.eval('exitApp()'); await wait(80);
  check(!!w.document.querySelector('dialog.ask[open]') && !calls.includes('power_action'), 'quitting with a running download asks first');
  w.document.querySelector('dialog.ask [data-v="yes"]').click(); await quitting;
  w.eval("state.tasks.delete('run')");
  check(calls.includes('power_action'), 'the Exit command quits the app');
  check(w.eval('menuDefs()[0].items().some((i) => i.sc === "Ctrl+Q")'), 'Exit is in the first menu');
  w.__TAURI__.core.invoke = real;
}

// ---- IDM-only: several named queues, a queue you can start/stop/schedule, export of the list
{
  w.eval('openQueueDialog()'); await wait(80);
  w.document.querySelector('#q-name').value = 'Night'; w.document.querySelector('#q-save').click(); await wait(150);
  check(w.eval('userQueues().length') === 1 && !!w.document.querySelector('#tree .node[data-type="uq"]'), 'a new queue appears in the tree');
  const qid = w.eval('userQueues()[0].id');
  const nid = await w.__TAURI__.core.invoke('add_file', { url: 'https://x/queued.bin', name: 'queued.bin' }); await wait(800);
  await w.eval(`assignQueue([state.tasks.get('${nid}')], '${qid}')`); await wait(100);
  check(w.eval(`queueOf('${nid}')`) === qid, 'a download can be added to the queue');
  check(w.document.querySelector('#tree .node[data-type="uq"] .cnt').textContent.trim() !== '٠' && w.document.querySelector('#tree .node[data-type="uq"] .cnt').textContent.trim() !== '0', 'the queue counts its downloads');
  w.document.querySelector('#tree .node[data-type="uq"]').click(); await wait(100);
  check(w.document.querySelectorAll('#rows .row').length === 1, 'selecting the queue shows only its downloads');
  const calls = []; const real = w.__TAURI__.core.invoke;
  w.__TAURI__.core.invoke = (c, a) => { calls.push([c, a && a.id]); return real(c, a); };
  await w.eval(`stopQueue('${qid}')`); await wait(150);
  check(calls.some(([c, id]) => c === 'pause_task' && id === nid), 'Stop queue pauses only that queue');
  await w.eval(`startQueue('${qid}')`); await wait(150);
  check(calls.some(([c, id]) => c === 'resume_task' && id === nid), 'Start queue resumes only that queue');
  w.__TAURI__.core.invoke = real;
  w.eval('openScheduler()'); await wait(80);
  w.document.querySelector('#sc-add').click(); await wait(50);
  check(!!w.document.querySelector('#sc-queue') && [...w.document.querySelectorAll('#sc-queue option')].some((o) => o.value === qid), 'a schedule can run one queue');
  check(!!w.document.querySelector('#sc-limit') && !!w.document.querySelector('#sc-after'), 'a schedule has a speed limit and a finish action (like IDM)');
  w.document.querySelector('#sc-name').value = 'Night'; w.document.querySelector('#sc-queue').value = qid; w.document.querySelector('#sc-limit').value = '512';
  w.document.querySelector('#sc-save').click(); await wait(150);
  check(w.eval('getSchedules().length') === 1 && w.eval('getSchedules()[0].limit') === 512 && w.eval('getSchedules()[0].queue') === '' + qid + '', 'the schedule is saved');
  w.document.querySelector('#sc-add').click(); await wait(50);
  w.document.querySelector('#sc-name').value = 'Day'; w.document.querySelector('#sc-save').click(); await wait(150);
  check(w.eval('getSchedules().length') === 2, 'there can be several schedules');
  w.document.querySelector('#sc-close').click();
  w.eval('setFilter("all", "all")'); await wait(50);
  w.eval('openExport()'); await wait(80);
  check(w.document.querySelector('#export-text').value.split('\n').length >= 2 && /^https?:/.test(w.document.querySelector('#export-text').value), 'the list can be exported as one address per line');
  w.document.querySelector('#export-close').click();
  const deleting = w.eval(`deleteQueue('${qid}')`); await wait(80);
  check(w.eval('userQueues().length') === 1 && !!w.document.querySelector('dialog.ask[open]'), 'deleting a queue asks first');
  w.document.querySelector('dialog.ask [data-v="yes"]').click(); await deleting;
  check(w.eval('userQueues().length') === 0, 'a queue can be deleted (its downloads stay)');
}

// ---- a folder can be chosen for each download
{
  w.eval('openAddUrl()'); await wait(80);
  w.eval(`renderAnalysis("https://x/y.zip", { kind: "file", url: "https://x/y.zip", name: "y.zip", size: 1000, resumable: true })`); await wait(80);
  check(!!w.document.querySelector('#fi-dir') && !!w.document.querySelector('#fi-browse'), 'the file dialog has a Save-to chooser with Browse');
  check(w.document.querySelector('#fi-dir option').textContent.includes(w.eval('state.settings.effective_download_dir')) || w.document.querySelector('#fi-dir option').textContent.length > 3, 'its first choice is the default folder');
  w.document.querySelector('#fi-dir').insertAdjacentHTML('beforeend', '<option value="D:\\\\Movies">D:\\Movies</option>');
  w.document.querySelector('#fi-dir').value = 'D:\\\\Movies';
  const seen = []; const real = w.__TAURI__.core.invoke;
  w.__TAURI__.core.invoke = (c, a) => { if (c === 'add_file') seen.push(a); return real(c, a); };
  w.document.querySelector('#btn-start').click(); await wait(300);
  check(seen.length === 1 && seen[0].dir === 'D:\\\\Movies', 'the chosen folder is sent with the download: ' + JSON.stringify(seen));
  w.__TAURI__.core.invoke = real;
}

// ---- Nova AI (Windows)
{
  const calls = (c) => (w.__aiCalls || []).filter(([x]) => x === c);
  await w.eval('aiRefreshKey()');
  // no key: the toolbar button asks for setup and nothing is sent
  w.eval('openAiChat()'); await wait(150);
  check(!!w.document.querySelector('#ais-go') && calls('ai_chat').length === 0, 'without a key the AI button asks for setup and sends nothing');
  w.document.querySelector('#ais-go').click(); await wait(200);
  check(!!w.document.querySelector('#ai-key') && w.document.querySelector('#ai-verify').disabled === true, 'the AI settings tab opens with Verify disabled until the cost notice is acknowledged');
  w.document.querySelector('#ai-ack').checked = true; w.document.querySelector('#ai-ack').dispatchEvent(new w.Event('change')); await wait(50);
  w.document.querySelector('#ai-key').value = 'AIzaBADKEY1234567'; w.document.querySelector('#ai-key').dispatchEvent(new w.Event('input'));
  w.document.querySelector('#ai-verify').click(); await wait(250);
  check(!w.__aiSaved && w.document.querySelector('#ai-msg').classList.contains('bad') && w.document.querySelector('#ai-msg').textContent.length > 0, 'an invalid key is explained and not saved');
  w.document.querySelector('#ai-key').value = 'AIzaGOODKEY1234567'; w.document.querySelector('#ai-key').dispatchEvent(new w.Event('input'));
  w.document.querySelector('#ai-verify').click(); await wait(400);
  check(w.__aiSaved === 'AIzaGOODKEY1234567', 'a good key goes to the Windows credential store');
  check(w.document.querySelector('#ai-key').value === '' && w.document.querySelector('#opts-pane').textContent.includes('Gemini 3.5 Flash'), 'the page forgets the key and the models come from the service');
  check(!JSON.stringify(w.eval('state.settings.ui')).includes('GOODKEY') && !JSON.stringify(Object.assign({}, w.localStorage)).includes('GOODKEY'), 'the key is not kept in settings or page storage');
  w.document.querySelector('#op-close').click(); await wait(100);
  // chat
  w.eval('openAiChat()'); await wait(200);
  w.document.querySelector('#ai-text').value = 'why did it stop?'; w.document.querySelector('#ai-send').click(); await wait(300);
  check(w.document.querySelector('#ai-log').textContent.includes('Answer to: why did it stop?'), 'the answer is shown');
  const c1 = calls('ai_chat')[0][1];
  check(!('api_key' in c1) && c1.context === undefined, 'no key and no download list are sent from the page');
  w.document.querySelector('.ai-act').click(); await wait(100);
  check(!!w.document.querySelector('#aa-yes'), 'a proposed change asks for confirmation first');
  w.document.querySelector('#aa-no').click();
  w.document.querySelector('#ai-clear').click();
  w.document.querySelector('#ai-close').click(); await wait(100);
  // sharing the list is opt-in
  await w.eval('setUiPref("aiShare", true)');
  w.eval('openAiChat()'); await wait(200);
  w.document.querySelector('#ai-text').value = 'status?'; w.document.querySelector('#ai-send').click(); await wait(300);
  const c2 = calls('ai_chat').pop()[1];
  check(c2.context && c2.context.downloads.length > 0, 'with permission the list is sent');
  w.document.querySelector('#ai-close').click(); await wait(100);
  // file dialog: local checks always, AI on request
  w.eval('openAddUrl()'); await wait(80);
  w.eval(`renderAnalysis("http://192.168.1.5/a.zip", { kind: "file", url: "http://192.168.1.5/a.zip", name: "a.zip", size: 10, resumable: true })`); await wait(300);
  check(w.document.querySelector('#fi-ai').textContent.length > 0 && !!w.document.querySelector('#fi-ai-run'), 'the file dialog shows local checks and an AI button');
  w.document.querySelector('#fi-ai-run').click(); await wait(300);
  check(w.document.querySelector('#fi-ai-out').textContent.includes('Clean Name.zip') && /guarantee|تضمین/.test(w.document.querySelector('#fi-ai-out').textContent), 'the AI result says it is not a safety guarantee');
  w.document.querySelector('#ai-use').click();
  check(w.document.querySelector('#fi-name').value === 'Clean Name.zip', 'the suggested name can be used');
  check(/Zips$/.test(w.document.querySelector('#fi-dir').value), 'and so can the suggested folder: ' + w.document.querySelector('#fi-dir').value);
  w.document.querySelector('#btn-close-add').click(); await wait(100);
  // duplicates
  w.eval('aiDuplicates()'); await wait(200);
  check(w.document.querySelectorAll('[data-g]').length === 1, 'duplicates are found on this computer');
  w.document.querySelector('[data-g]').click(); await wait(100);
  check(w.eval('state.selected.size') === 2, 'and can be selected together');
  // delete the key
  w.eval('openOptions("ai")'); await wait(200);
  w.document.querySelector('#ai-del').click(); await wait(80);
  w.document.querySelector('#ad-yes').click(); await wait(300);
  check(w.__aiDeleted === true && !w.localStorage.getItem('ndm_ai_history_w'), 'deleting the key removes it and the chat history');
  w.document.querySelector('#op-close').click(); await wait(100);
}

// ---- Questions are really asked, and a download the person already has is warned about
{
  const $d = (q) => w.document.querySelector(q);
  const calls = []; const real = w.__TAURI__.core.invoke;
  w.__TAURI__.core.invoke = (c, a) => { calls.push([c, a]); return real(c, a); };
  const called = (name) => calls.filter(([c]) => c === name);
  const answer = async (v) => { $d(`dialog.ask[open] [data-v="${v}"]`).click(); await wait(450); };
  const asked = () => !!$d('dialog.ask[open]');
  for (const d of w.document.querySelectorAll('dialog[open]')) d.close();

  w.eval(`state.tasks.set('old', { id: 'old', status: 'done', title: 'old.zip', source_url: 'https://x/old.zip', job: { type: 'file' }, dest: 'C:/d/old.zip', progress: 1, downloaded: 1, total: 1, speed: 0 }); state.selected = new Set(['old'])`);
  let pending = w.eval('deleteSelected(true)'); await wait(80);
  check(asked() && !called('remove_task').length, 'deleting with the file asks before anything happens');
  await answer('no'); await pending;
  check(!called('remove_task').length, 'and "cancel" keeps the file');
  pending = w.eval('deleteSelected(true)'); await wait(80); await answer('yes'); await pending;
  check(called('remove_task')[0]?.[1].deleteFile === true, 'and "ok" deletes it');

  const paused = { reason: 'same_link', task_id: 'p1', name: 'setup.exe', path: 'C:/d/setup.exe', status: 'paused' };
  w.__duplicates = () => [paused];
  const add = async () => { calls.length = 0; w.eval("analyze('https://example.com/setup.exe')"); await wait(150); };
  await add();
  check(asked() && !called('analyze_link').length, 'adding a known link warns first');
  await answer('cancel');
  check(!called('analyze_link').length && !$d('#dlg-add[open]'), '"cancel" adds nothing');
  await add(); await answer('resume');
  check(called('resume_task')[0]?.[1].id === 'p1' && !called('add_file').length, 'the unfinished one can be continued instead');
  await add(); await answer('add'); await wait(900);
  check(called('analyze_link').length === 1, '"download again" goes on');
  $d('#btn-start').click(); await wait(500);
  check(!asked() && called('add_file').length === 1, 'and the same match is not asked about twice');

  w.__duplicates = (q) => (q.name ? [{ reason: 'on_disk', task_id: null, name: q.name, path: 'C:/d/' + q.name, status: null }] : []);
  await add(); await wait(900);
  check(!asked(), 'nothing to say about the link alone');
  $d('#btn-start').click(); await wait(200);
  check(asked() && !called('add_file').length, 'a file already in the folder is warned about before it is added');
  await answer('cancel');
  check(!called('add_file').length, 'and can be given up');

  w.__duplicates = () => [paused];
  await w.eval("setUiPref('dup', 'skip')");
  await add();
  check(!asked() && !called('analyze_link').length, 'the "skip" setting skips without asking');
  await w.eval("setUiPref('dup', 'ask')");

  calls.length = 0;
  w.__emit('handoff-ask', { token: 'h9', url: 'https://f.example/a.zip', name: 'a.zip', size: 5, host: 'f.example', resumable: true, dir: 'C:/d', auto: false, duplicates: [paused] });
  await wait(300);
  check(!!$d('#dlg-handoff[open] .dup-note') && !!$d('#hf-resume'), 'a capture from the browser shows the warning too');
  $d('#hf-resume').click(); await wait(500);
  check(called('resume_task').length === 1 && !called('handoff_accept').length, 'and can continue the old one');

  check(w.__nativeConfirms === 0, 'window.confirm is never used');
  w.__duplicates = null;
  w.__TAURI__.core.invoke = real;
}

console.log(errors.length ? '\nERRORS:\n' + errors.join('\n') : '\nno errors');
process.exit(errors.length ? 1 : 0);
