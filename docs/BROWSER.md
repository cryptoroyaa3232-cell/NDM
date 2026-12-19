# Browser integration (Chrome, Edge, Brave, Firefox)

The extension sends downloads and videos from the browser to the Nova app. It has no server and opens no port.

```
Browser page ──▶ extension ──▶ native messaging ──▶ nova-host.exe ──▶ <app data>\inbox\*.json ──▶ Nova app
                 (rules from Nova)   (only our extension IDs)   (validates, then exits)         (validates again)
```

## What it does

* **Captures downloads**: when the browser starts a download of a listed file type (or a binary/video/audio content type), the browser's copy is paused, Nova gets the link with the page address (Referer), the browser's User-Agent and the cookies for that link, and the browser's copy is cancelled only after Nova confirmed. If Nova cannot be reached the browser continues by itself.
* **Context menu**: *Download with Nova* (links, video, audio), *Send this page to Nova* (YouTube, Instagram, TikTok, … go to the media engine), *Download all links on this page*.
* **Detects streams** (HLS `.m3u8`, DASH `.mpd`, video/audio files) per tab; the toolbar badge shows the count and the popup lists them.
* **Popup**: on/off switch, connection status, detected media, *Send this page*.
* All rules (file types, minimum size, excluded sites, ask-before-start, media detection) are set in **Nova → Settings → Browser**; the extension reads them from the app, so there is one source of truth.

## Install

1. Install Nova. At every start it registers the native-messaging host for the current Windows user (no admin rights) and publishes the rules. *Settings → Browser → Repair connection* does it again.
2. Load the extension:
   * **Chrome / Edge / Brave**: open the extensions page, switch on *Developer mode*, *Load unpacked*, pick the folder that *Settings → Browser → Chrome / Edge extension folder* opens. (Or use the Chrome Web Store / Edge Add-ons listing once published.)
   * **Firefox**: release Firefox only runs **signed** add-ons. Submit `Nova-<version>-extension-firefox.zip` to addons.mozilla.org as *unlisted* (free, signed within minutes) and install the signed `.xpi`. For testing use `about:debugging` → *This Firefox* → *Load Temporary Add-on* → `manifest.json`.
3. Firefox asks for site access separately: open the popup and press *Allow access to websites* (needed for cookies and stream detection).

## Permissions, and why

| Permission | Used for |
|---|---|
| `downloads` | see, pause and cancel the browser's own download once Nova took it |
| `nativeMessaging` | talk to `nova-host` (nothing else is contacted) |
| `contextMenus` | the right-click entries |
| `cookies` | send the session cookie of the link to Nova (sites that need a login) |
| `webRequest` (observe only) | notice video/audio streams in a tab |
| `scripting` | *Download all links*: reads `a[href]` of the current page when you click it |
| `storage` | the on/off switch, cached rules, detected media of a tab |
| `<all_urls>` host access | needed for cookies and stream detection on any site |

No remote code, no `eval`, no analytics, extension pages run with `script-src 'self'`. A test in `extensions/browser/test` fails if any of this changes unnoticed.

## Safety of the bridge

* The host manifest lists the exact extension IDs allowed to start `nova-host` (`allowed_origins` / `allowed_extensions`, no wildcards). The Chrome ID is fixed by the `key` in `manifest.chrome.json`; a test checks that it equals the ID in `crates/native-host/src/manifest.rs`.
* `nova-host` accepts one message of at most 256 KiB, only `ping`, `download`, `media`; only `http`/`https` URLs; header values with control characters are dropped. It never runs anything from the message.
* Requests wait as small files in `<app data>\inbox` (max 200). The app validates them again, deletes them as it reads them, and never opens a downloaded file by itself.
* The cookie is kept in memory only; it is **not** written to `tasks.json`. After a restart a download that needed the cookie must be started again from the browser.
* On a redirect to another site (a CDN) cookies and `Authorization` are not forwarded.
* Local and private addresses are refused (same rule as everywhere in Nova).

## Chrome Web Store / Edge Add-ons

The store assigns its own extension ID when you upload without a `key`. After publishing, add that ID to `CHROME_EXTENSION_IDS` in `crates/native-host/src/manifest.rs`, update the test expectation if needed, and release a new Nova version; otherwise the store build cannot reach the host. Keep the old ID in the list while both builds are in use.

## Not included

Linux/macOS registration (the host and manifests exist, only the registry part is Windows), Safari, a download progress overlay inside the browser, FTP, "download panel" on video pages.
