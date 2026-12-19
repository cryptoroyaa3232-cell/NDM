# Security of Nova

No program is "unhackable". This page says what Nova does to make attacks hard, what it does **not** do, and what you must do yourself before publishing a build.

## What the app does

| Risk | Protection | Where |
|---|---|---|
| A downloaded program starts by mistake | Opening an `.exe`, `.msi`, `.bat`, `.ps1`, `.lnk`, `.js`, … needs an explicit confirmation; the check is in the backend, so the UI cannot skip it | `settings::is_risky_extension`, `open_task` |
| Windows does not know the file came from the internet | `Zone.Identifier` is written next to every finished file (SmartScreen / "Unblock"), credentials in the address are removed first | `manager::zone_identifier` |
| A server makes Nova call your router or a local service (SSRF) | Loopback, private and link-local addresses are refused, also on every redirect | `download-core/url_policy` |
| A corrupted or swapped file | Size and range bookkeeping, `If-Range`/ETag change detection, optional SHA-256, atomic rename only after all checks pass; an incomplete file never replaces a complete one | `download-core`, `integrity` |
| A tampered helper tool | FFmpeg, yt-dlp and Deno are only installed when their SHA-256 matches the value published beside the release | `tools.rs` |
| A web page reaching the command bridge | Strict CSP (`default-src 'none'`, scripts only from the app), no remote content, navigation outside the bundled files is refused, no `eval` | `tauri.conf.json`, `navigation_guard` |
| Two copies fighting over `tasks.json` | Single-instance lock | `tauri-plugin-single-instance` |
| Hostile settings files | Every field is clamped / validated on load (User-Agent control characters, proxy scheme, category folders must be absolute) | `settings::sanitized` |
| Shell injection through power actions | Only fixed commands (`shutdown`, `systemctl`) with fixed arguments; nothing from the UI reaches a shell | `power_command` |
| A web page or another extension talking to Nova | No network port at all. Browser integration uses native messaging; the host manifest names the exact extension IDs, the host validates (size, type, `http(s)` only, no header injection) and the app validates again | `crates/native-host`, `docs/BROWSER.md` |
| Cookies leaking to another site | Browser cookies live in memory only (never in `tasks.json`) and are dropped when a redirect leaves the original origin | `manager::FileExtras`, `download-core::scope_headers` |
| Broken or half-written files | Range bookkeeping, `sync_data` before state is saved, dynamic splitting hands out every byte exactly once (`Slot::reserve`), an unexpected extra byte aborts the download, atomic rename only after verification | `download-core::engine`, `writer`, `integrity` |
| Cross-site scripting in the list | Every dynamic value is HTML-escaped or set with `textContent` | `esc()` in `util.js` |

## What it does not do

* It does not sign itself. Windows will show "unknown publisher" until you sign the installer (see `RELEASE.md`).
* It does not scan files for malware. Windows Defender / SmartScreen do that because of the Zone marker.
* Proxy passwords typed into the proxy address are stored in `settings.json` in plain text. Use a proxy that does not need a password, or accept that risk.
* No remote control and no auto-update channel are included, so neither can be attacked. The browser extension is the one extra entry point; see `docs/BROWSER.md` for exactly what it may do.
* The extension needs access to all sites (cookies, stream detection). Install it only from your own build or from a store listing you published.

## Reporting a problem

Open a private security advisory on the repository. Please do not post exploits in public issues.
