# Security of Nova

No program is "unhackable". This page says what Nova does to make attacks hard, what it does **not** do, and what you must do yourself before publishing a build.

## What the app does

| Risk | Protection | Where |
|---|---|---|
| A downloaded program starts by mistake | Opening an `.exe`, `.msi`, `.bat`, `.ps1`, `.lnk`, `.js`, … needs an explicit confirmation; the check is in the backend, so the UI cannot skip it | `settings::is_risky_extension`, `open_task` |
| Windows does not know the file came from the internet | `Zone.Identifier` is written next to every finished file (SmartScreen / "Unblock"), credentials in the address are removed first | `manager::zone_identifier` |
| A server makes Nova call your router or a local service (SSRF) | Loopback, private, link-local, CGNAT, reserved, documentation, metadata and tunnel (NAT64, 6to4, Teredo) addresses are refused; DNS answers are checked when the connection is made, on every redirect hop; see "Network destination policy" below | `download-core/url_policy` |
| A corrupted or swapped file | Size and range bookkeeping, `If-Range`/ETag change detection, optional SHA-256, atomic rename only after all checks pass; an incomplete file never replaces a complete one | `download-core`, `integrity` |
| A tampered helper tool | FFmpeg, yt-dlp and Deno are only installed when their SHA-256 matches the value published beside the release | `tools.rs` |
| A web page reaching the command bridge | Strict CSP (`default-src 'none'`, scripts only from the app), no remote content, navigation outside the bundled files is refused, no `eval` | `tauri.conf.json`, `navigation_guard` |
| Two copies fighting over `tasks.json` | Single-instance lock | `tauri-plugin-single-instance` |
| Hostile settings files | Every field is clamped / validated on load (User-Agent control characters, proxy scheme, category folders must be absolute) | `settings::sanitized` |
| Shell injection through power actions | Only fixed commands (`shutdown`, `systemctl`) with fixed arguments; nothing from the UI reaches a shell | `power_command` |
| A web page or another extension talking to Nova | No network port at all. Browser integration uses native messaging; the host manifest names the exact extension IDs, the host validates (size, type, `http(s)` only, no header injection) and the app validates again | `crates/native-host`, `docs/BROWSER.md` |
| A web page (or script injected into it) driving the phone through the bridge | Native allowlist and per-command schemas in Kotlin and Rust, a private native entry, no page-chosen paths or commands, files only inside the download folder, a closed-in WebView with CSP; see "Android bridge" below | `BridgeGuard.kt`, `android-jni/guard.rs` |
| A proxy password lying in a file | The settings hold the proxy **address** only. A password typed as `user:pass@host` goes to Windows Credential Manager (Windows) or an AES-GCM key in the Android Keystore (alias `ndm_proxy_cred`, separate from the AI key), is loaded only when the HTTP client is built, and is never returned by `get_settings`/`save_settings`, never logged, never in `tasks.json`. If no secure store works, nothing is saved (no fallback to a file) | `app-core/proxy_secret`, `ProxyStore.kt` |
| Cookies leaking to another site | Browser cookies live in memory only (never in `tasks.json`) and are dropped when a redirect leaves the original origin | `manager::FileExtras`, `download-core::scope_headers` |
| Broken or half-written files | Range bookkeeping, `sync_data` before state is saved, dynamic splitting hands out every byte exactly once (`Slot::reserve`), an unexpected extra byte aborts the download, atomic rename only after verification | `download-core::engine`, `writer`, `integrity` |
| Cross-site scripting in the list | Every dynamic value is HTML-escaped or set with `textContent` | `esc()` in `util.js` |

### Continuing a download

The partial file is continued when size, ETag and Last-Modified still match. It is discarded when the size or a
strong ETag changed. When the validators cannot tell (none at all, or only the date differs, as between mirrors),
NDM fetches up to eight 64 KiB samples of what it already has (all of it when that is less than 512 KiB) and
continues only if they are identical. This is weaker than a validator: a file of the same size that changed only
between the samples would be mixed. An expected SHA-256, where there is one, still catches that. A server that
answers without ranges while a partial file exists gets an error, and the partial file is kept.

## Network destination policy (SSRF, DNS rebinding, redirects, proxies)

All requests made by `nova-download-core` (probe, download, ranged and streamed segments, `fetch_page`, and everything built on them: media manifests and segments, the site grabber, browser-extension downloads, the AI client) use one HTTP client. That client has three controls:

1. **Guarded resolver.** The client's DNS resolver is replaced by `GuardedResolver`. reqwest asks it for every new connection and connects to exactly the addresses it returns, so the address that was checked is the address that is used (no second, unchecked lookup, no rebinding window). If *any* returned address is forbidden, the whole lookup fails. TLS still sends SNI for, and verifies the certificate of, the original host name. An early lookup in `check_resolved` only gives a readable error sooner; it is not what protects the connection.
2. **Redirect policy.** Every hop is judged by `check_redirect`: `http`/`https` only, at most 10 hops, no HTTPS to HTTP downgrade, the same address rules as the first request, and the proxy rule below. The new host's DNS is checked again by the resolver when the hop connects. Cookies and `Authorization` are dropped when a hop leaves the original origin (`scope_headers`).
3. **Static rules.** Scheme, address literals (decimal, hex, octal and short spellings are normalised by the URL parser before the check), `localhost`, `*.local`, `*.internal`.

Forbidden addresses: `0.0.0.0/8`, `10/8`, `100.64/10`, `127/8`, `169.254/16`, `172.16/12`, `192.0.0/24`, `192.0.2/24`, `192.168/16`, `198.18/15`, `198.51.100/24`, `203.0.113/24`, multicast, `240/4`, `168.63.129.16`; `::`, `::1`, IPv4-mapped and IPv4-compatible addresses (judged by the embedded IPv4), NAT64 `64:ff9b::/96` and 6to4 `2002::/16` (judged by the embedded IPv4), Teredo `2001::/32`, `2001:db8::/32`, `fc00::/7`, `fe80::/10`, `fec0::/10`, `100::/64`, multicast.

### DNS behaviour per route

| Route | Who resolves the destination | Pinned to the checked address? |
|---|---|---|
| Direct | NDM (`GuardedResolver`) | Yes |
| `socks5://` | NDM resolves, then sends the IP to the proxy | Yes |
| `http://`, `https://` proxy | The proxy (`CONNECT host:port`) | **No** |
| `socks5h://` | The proxy | **No** |

For the last two NDM cannot prove where the proxy will connect, and a proxy can reach its own network. `DownloaderConfig::proxy_dns` decides what happens:

* `ProxyDnsPolicy::FailClosed` (**default**): a *domain* destination through such a proxy is refused with `ProxyUnverifiable`; nothing is sent to the proxy. IP-literal destinations are checked and allowed.
* `ProxyDnsPolicy::TrustProxy`: the user explicitly trusts the proxy to refuse internal destinations. Local DNS is still checked as a best effort, but the connection is not pinned. This must be a visible, per-user choice in the UI.

The host of the user's own proxy is exempt from the address rules (a proxy on `localhost` or on the LAN is normal). A dead proxy is an error; the request is never retried directly.

### Connection reuse and DNS lifetime

A connection is checked when it is made. Idle connections stay in the pool (up to 64 per host) and are reused only for the same scheme, host and port, until reqwest's idle timeout (90 s by default) closes them. A DNS change during that time does not affect an already established connection, but no new connection is made without a fresh, checked lookup. `set_network` (proxy or User-Agent change) rebuilds the client and drops the pool.

### Known limits

* With no explicit proxy NDM uses the system proxy (`system-proxy` feature). Whether that proxy resolves names remotely is not visible to NDM, so `proxy_dns` does not apply to it. Treat a system proxy as trusted, or set an explicit proxy.
* `allow_private_hosts` switches the address rules off (it exists for local tests and for a user who deliberately downloads from their own LAN). Scheme, redirect-hop limit and downgrade rules still apply. It must never be set from a URL, a web page, a download's data or a browser message.
* yt-dlp (the `ytdlp-bridge` crate) runs as a separate process and makes its own network requests. NDM only validates the URL it is given (scheme); the destination policy above does **not** cover yt-dlp's own traffic. The files yt-dlp finds are downloaded through the guarded client.

## Proxy credentials

* **Where they are.** Settings file: scheme, host and port only. Secret: Windows Credential Manager entry `Nova download manager / proxy-credentials`, or on Android the Keystore-encrypted copy (`ProxyStore`: ciphertext and IV in the app's private storage, key alias `ndm_proxy_cred`). The Android core keeps a session copy in memory only, handed over by Kotlin at start; the page cannot call that command.
* **What the page sees.** `proxy_credentials`: `saved`, `none`, `needs_reentry` or `unavailable`. The value is never read back to the UI.
* **Entering and changing.** The user types `scheme://user:password@host:port` (percent-encode special characters in the password). The address is split by a URL parser; the secret goes to the store first, the address to the file only after the store confirmed. Same address saved again without a password keeps the stored one. Clearing the proxy, or pointing it at another scheme/host/port without new credentials, deletes the stored one (it was meant for a different server). "Remove password" deletes it and keeps the address.
* **Atomic.** Credential, network client and settings file change together: if any step fails, the previous credential and network are restored and nothing is written. Saves and deletes are serialised, so an old credential can neither survive a delete nor replace a newer one.
* **Older settings files.** A `user:password@` address found at start is moved to the store, read back to confirm, and removed from the file with all other options kept. If the store fails the password is removed from the file anyway and the UI asks for it again (`needs_reentry`); the file is never left holding it. The result is reported as an outcome code, never with the secret.
* **No secure store, no saving.** On a system without one, saving credentials fails with `credential_store_failed`; it never falls back to the settings file.
* **Memory.** The engine asks the store for the credential only while it builds a client and keeps no copy of its own; the HTTP client holds the authorization header for its lifetime. Rust does not zero freed memory here: a crash dump of a running process could still contain it.
* **Logs and errors.** `Debug` of a credential prints `ProxyAuth(<redacted>)`; no command, setting or error path logs arguments, and error messages never include the address you typed.

## Android bridge: what the web page can and cannot do

The Android screens are a web page in a WebView, and that page reaches the phone through the `NovaHost` object. A page (or anything that gets code into it) can call `NovaHost` directly with any text, so **nothing in JavaScript is a security control**; `android-shim.js` only keeps the UI honest.

* **Native allowlist, twice.** `BridgeGuard.kt` (before JNI) and `crates/android-jni/src/guard.rs` (before the engine) each hold the full list: exact command name, who may call it, argument shape, type, length and range per field, and global limits (256 KiB, nesting 12, 20,000 values). Unknown commands, malformed or non-strict JSON, oversize or too-deep input, unexpected fields and wrong types are refused with a coded error that never echoes the input. `Bridge.invoke` (the native entry) is private; the only way to it is `Bridge.send`, which takes a `Vetted` value that only `BridgeGuard.vet` can make, and Kotlin's own calls pass the same checks. The validated JSON is written out again, so the core sees what was checked.
* **Who is calling.** Page call ids are plain numbers. Kotlin's are `k:<command>:<n>`, made in Kotlin; a page id of that shape is refused. `proxy_credentials_restore` can only be called with a Kotlin id.
* **Media plans.** `add_media` has a strict schema and the core accepts only plans it issued itself (see `docs/ANDROID_MEDIA.md`).
* **No paths or commands from the page.** `add_file.dir`, and the settings `download_dir`, `cookies_file`, `category_dirs` and `after_download_command` must be empty on the phone. File names may not contain path separators, control characters or `..`. URLs are `http(s)` only.
* **Other `NovaHost` doors.** `openFile`/`shareFile` act only on a valid task id and only on a file that really lies (symbolic links and `..` resolved) inside the app's download folder; `setSchedule` stores only a list of at most 8 schedules with known fields of the right types; `setSaveConfig`/`setTaskFolder`/`aiSaveKey`/`toast`/`copyText` check mode, id, length and characters. `FileProvider` now shares only the download folder, not the whole app area.
* **WebView.** No file or content access (the app's assets still load), no mixed content, no pop-up windows, no geolocation. `shouldInterceptRequest` answers every request except the app's own `file:///android_asset/ui/…` with an empty 403, and navigation is only followed to the browser after a user tap. `index.html` carries a Content-Security-Policy: `default-src 'none'`, scripts, styles, fonts and images only from the app's files, no frames, objects, forms or network connections.
* **Browser pages and the bridge.** Web content is never loaded into this WebView, so a visited page cannot reach `NovaHost`. Browser features must use their own WebView without the bridge (spec section 12).
* **Tests.** `BridgeGuardTest.kt` (16 tests, run on a JVM against Android's own `org.json`) and `guard/tests.rs` plus `tests/bridge.rs` (Rust). Contract tests keep the JavaScript list, the Kotlin list, the Rust list and the settings fields in step: a command or setting added in one place and not the others fails the build.

**Limits that remain.** `addJavascriptInterface` exposes `NovaHost` to every frame of the WebView and cannot tell which frame is calling. The closing-in above (no other page, no frames, CSP) keeps untrusted content out, but the stronger design is `WebViewAssetLoader` (an `https://` origin) with `WebMessageListener` and origin rules, which needs the synchronous `NovaHost` calls (`published()`, `aiHasKey()`, `clipboard()`, …) to become asynchronous; that is not done here. The page's `localStorage` (AI chat history) stays on the `file://` origin.

## What it does not do

* It does not sign itself. Windows will show "unknown publisher" until you sign the installer (see `RELEASE.md`).
* It does not scan files for malware. Windows Defender / SmartScreen do that because of the Zone marker.
* No remote control and no auto-update channel are included, so neither can be attacked. The browser extension is the one extra entry point; see `docs/BROWSER.md` for exactly what it may do.
* The extension needs access to all sites (cookies, stream detection). Install it only from your own build or from a store listing you published.

## Reporting a problem

Open a private security advisory on the repository. Please do not post exploits in public issues.
