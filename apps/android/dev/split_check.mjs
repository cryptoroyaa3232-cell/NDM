// The two apps are separate products: Windows is built like IDM, Android like ADM. Only the Rust core is shared.
// This fails when platform-specific code leaks across: node apps/android/dev/split_check.mjs
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
const apps = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const read = (d, exts) => fs.readdirSync(d, { recursive: true }).filter((f) => exts.some((e) => String(f).endsWith(e)) && !String(f).includes('node_modules')).map((f) => [String(f), fs.readFileSync(path.join(d, String(f)), 'utf8')]);
const bad = [];
const scan = (label, files, rules) => { for (const [f, text] of files) for (const [re, why] of rules) { const m = text.match(re); if (m) bad.push(`${label}/${f}: ${why} (${m[0]})`); } };

// Android screens: nothing from the Windows app (Tauri, tray, hotkeys, browser hand-off, desktop menus…).
scan('android/ui', read(path.join(apps, 'android', 'ui'), ['.js', '.html', '.css']), [
  [/__TAURI__|@tauri|tauri\./i, 'Tauri belongs to the Windows app'],
  [/handoff|hand-off|tray|hotkey|menubar|toolbar|taskbar|\bidm\b|windows/i, 'Windows-only feature or name'],
  [/\bdata-ui\b|applyLayout/, 'layout switching between the two apps'],
]);
// Windows screens: nothing from the Android app.
scan('desktop/src', read(path.join(apps, 'desktop', 'src'), ['.js', '.html', '.css']).filter(([f]) => !/i18n\.js$/.test(f)), [
  [/NovaHost|__nova\b|MediaStore|android_asset|data-platform|\bm-nav\b|\bm-head\b|\bm-fab\b|html\.android|\.android\b/i, 'Android-only code'],
  [/swipe|pointerType\s*===\s*["']touch/i, 'phone gesture code'],
]);
// Gradle must not pull anything from the Windows app into the APK.
const gradle = fs.readFileSync(path.join(apps, 'android', 'app', 'build.gradle.kts'), 'utf8');
if (/desktop/.test(gradle)) bad.push('android/app/build.gradle.kts mentions the desktop app');
if (!/from\(file\("\.\.\/ui"\)\)/.test(gradle)) bad.push('android/app/build.gradle.kts must copy only ../ui');
// The Windows build shows only its own folder.
const conf = fs.readFileSync(path.join(apps, 'desktop', 'src-tauri', 'tauri.conf.json'), 'utf8');
if (/android/i.test(conf)) bad.push('tauri.conf.json mentions android');
console.log(bad.length ? 'PLATFORM SPLIT VIOLATIONS:\n' + bad.join('\n') : 'platform split ok: Android and Windows UIs share no code');
process.exit(bad.length ? 1 : 0);
