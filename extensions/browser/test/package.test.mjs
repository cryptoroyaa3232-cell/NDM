import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
execFileSync(process.execPath, [join(root, 'build.mjs')], { stdio: 'pipe' });
const read = (p) => JSON.parse(readFileSync(join(root, 'dist', p), 'utf8'));

test('both packages are built and reference files that exist', () => {
  for (const t of ['chrome', 'firefox']) {
    const m = read(`${t}/manifest.json`);
    assert.equal(m.manifest_version, 3);
    assert.match(m.version, /^\d+\.\d+\.\d+$/);
    assert.ok(existsSync(join(root, 'dist', `nova-extension-${t}.zip`)));
    for (const f of [m.action.default_popup, ...Object.values(m.icons), m.background.service_worker || m.background.scripts[0]]) {
      assert.ok(existsSync(join(root, 'dist', t, f)), `${t}: ${f}`);
    }
    for (const lang of ['en', 'fa']) assert.ok(existsSync(join(root, 'dist', t, '_locales', lang, 'messages.json')));
  }
});

test('permissions are exactly what the code uses, nothing broader', () => {
  const allowed = ['downloads', 'nativeMessaging', 'contextMenus', 'cookies', 'storage', 'webRequest', 'scripting'];
  for (const t of ['chrome', 'firefox']) {
    assert.deepEqual([...read(`${t}/manifest.json`).permissions].sort(), [...allowed].sort());
    assert.ok(!('optional_permissions' in read(`${t}/manifest.json`)));
  }
});

test('the Chrome ID is stable and matches the host manifest, Firefox uses the same add-on ID as the host', () => {
  const chrome = read('chrome/manifest.json');
  assert.ok(chrome.key, 'a fixed key keeps the extension ID the native host allows');
  const der = Buffer.from(chrome.key, 'base64');
  const hash = execFileSync('node', ['-e', `process.stdout.write(require('crypto').createHash('sha256').update(Buffer.from('${chrome.key}','base64')).digest('hex').slice(0,32))`]).toString();
  const id = [...hash].map((c) => String.fromCharCode(97 + parseInt(c, 16))).join('');
  assert.ok(der.length > 200);
  const rust = readFileSync(join(root, '..', '..', 'crates/native-host/src/manifest.rs'), 'utf8');
  assert.ok(rust.includes(`"${id}"`), `host manifest must allow ${id}`);
  assert.ok(rust.includes(`"${read('firefox/manifest.json').browser_specific_settings.gecko.id}"`));
});

test('no remote code and no eval anywhere in the extension', () => {
  for (const f of ['background.js', 'core.js', 'popup.js', 'rules.js']) {
    const code = readFileSync(join(root, 'src', f), 'utf8');
    assert.ok(!/\beval\s*\(|new Function\(|innerHTML|document\.write|https?:\/\/(?!www\.w3)/.test(code.replace(/\/\/.*$/gm, '')), f);
  }
});
