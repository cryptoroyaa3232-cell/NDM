# Nova — download manager core

Rust core for a Nova download manager: segmented, resumable downloads, a media
engine (direct files, HLS, MPEG-DASH, separate audio/video, Instagram and TikTok
through yt-dlp), and a validation step that decides whether a file may be
published. Spec: `docs/Master_Spec_FA_v1.1.md`.

## Status

| Part | State |
|---|---|
| `nova-integrity`, `nova-download-core` | Done and tested (ranges, resume, retries, source-change detection, SSRF policy) |
| `nova-media-engine` | Done and tested with real FFmpeg (HLS, DASH, mux, validation) |
| `nova-ytdlp-bridge`, `nova-site-adapters` | Done; tested with a fake binary and once with the real yt-dlp on a local page |
| `nova` CLI | Done |
| `nova-ffi` (C ABI v2) | Download, cancel, media inspect (JSON) and media download with progress callback; header in `crates/ffi-api/include/nova.h` |
| Windows desktop app (Tauri, `apps/desktop`) | **Beta**: IDM-style window (menu bar, large toolbar, category tree, sortable table, download-status window) in the same soft green design as the phone layout; true-black dark theme with an animated day/night switch; up to 32 connections per file over separate HTTP/1.1 connections with IDM-style dynamic segmentation (an idle connection takes over half of the slowest chunk), connection/idle timeouts and segment size in Settings; live speed limit, proxy and User-Agent; queue, scheduler, batch, clipboard capture, per-category folders, after-finish action, tray, start-with-Windows; customizable keyboard shortcuts; every animation group can be switched off separately (like Telegram); YouTube / Instagram / TikTok / HLS / DASH; installs FFmpeg, yt-dlp and Deno itself (checksum-verified). Not yet run on a real Windows machine |
| Phone layout | Large-title list, soft cards, floating bottom bar (Queue / Active / + / Completed / Settings), settings as pages. Same web UI; a real APK is **not built or tested** (see `docs/RELEASE.md`) |
| Browser extension (Chrome, Edge, Brave, Firefox) + `nova-host` native-messaging bridge, *Settings → Browser* | **Beta**: built and unit-tested (rules, host protocol, inbox, manifests, packages); **not yet run in a real browser or on Windows**. See `docs/BROWSER.md` |
| Android app (Kotlin/Compose + `crates/android-jni`, APK built by CI) | **Early beta**: engine bridge and helpers unit-tested; the app itself has **not yet run on a device**. See `apps/android/README.md` |
| Not yet supported | AES-128 encrypted HLS, live streams, multi-period DASH, SegmentList DASH, SQLite queue, Instagram/TikTok live testing |

## Changes after 0.4.5 (this build)

* **Site grabber (spider):** *Tasks → Site grabber* (also a toolbar button and a button in the add dialog). Give it a
  page; it follows the links breadth-first (depth 0-5, at most N pages, one folder / one host / host + sub-domains /
  any site), lists the files it finds (filter by type or extension, search, tick the ones you want) and queues them
  with the page they were found on as the Referer. Files can be saved into a folder named after the site. It pauses
  between requests (250 ms by default), honours `robots.txt` (including `Crawl-delay`) unless you switch that off, and
  uses the same downloader as everything else (proxy, user agent, private-address protection). New crate
  `crates/site-grabber`, 25 tests against a local web server. Works on Android too.
* **Torrents (desktop):** paste a `magnet:` link or the address of a `.torrent` file in the add dialog, or pick a
  `.torrent` file from disk. Built on `librqbit` (no TLS backend of its own; `.torrent` addresses are fetched by Nova's
  downloader). A torrent is a task like any other: pause, resume, cancel, speed limit, and the real name appears once a
  magnet link has found its metadata. When it finishes Nova **stops sharing it**; the files stay in their folder.
  The `torrent` Cargo feature is on in the desktop app and **off in the Android build** (not tested there yet): the
  UI hides the button and a magnet link gives a clear "not supported in this version" message.
  Tests: `cargo test -p nova-app-core --features torrent --test torrent_local` seeds a file from one session and
  downloads it with Nova's engine (from a `.torrent` and from a magnet link) on this machine, and checks the bytes.
* **System-wide hotkeys (desktop):** *Options → Global hotkeys*. Off by default. Four actions (show Nova, add a link
  from the clipboard, pause all, resume paused) with keys you record yourself; defaults are `Ctrl+Alt+Shift+N/A/P/R`.
  A shortcut needs two modifier keys, or one modifier plus an F-key, so `Ctrl+C` and friends can never be taken over;
  `Alt+F4`, `Ctrl+Alt+Del`, `Ctrl+Shift+Esc` are refused. If another program already owns a key, the page says so.
* **Progress window apart from the app (desktop):** each download's progress (percentage, speed, time left, pause,
  cancel, open / show in folder, "close when finished") opens in a window of its own, so it can sit beside other work.
  *Options → Separate progress window* switches back to the in-app dialog (Android always uses the dialog).

## Changes after 0.4.4

* **Fixed: the Windows app closed by itself when a download was started.** Plain Tauri commands run on the main
  thread, outside Tokio, and the queue called `tokio::spawn` there (panic: "there is no reactor running"). The
  manager now owns a runtime handle (`Manager::with_handle`); a regression test runs it from a thread without a runtime.
* **Progress window like IDM:** when a download starts (from the add dialog or from the browser extension) a window
  with percentage, speed, time left and status opens by itself. *Options → Download progress window* turns it off.
* **Lighter UI:** progress ticks are merged into one repaint every 250 ms (they used to rebuild the whole list for
  every tick), nothing is painted while the window is hidden, tree counters are computed in one pass, and the
  blurred, endlessly animated background is off in the default "auto" effects mode (switch it on in Options).
* **Lighter engine:** progress callbacks at most every 100 ms; `fsync` of the resume state every 4 s instead of every 1 s
  (the writer thread no longer stalls every connection once a second).
* **One engine, one UI on both platforms.** The queue, settings and link analysis moved to `crates/app-core`
  (no GUI dependency); `Core::invoke` is the command layer the UI talks to. The Android app now runs the Windows
  app's own web UI in a WebView on top of that engine, so features no longer have to be written twice.
* **Phone screens match the reference design:** short sizes (`3.69g / 3.89g`), elapsed time next to the percentage
  (`02:08:54 / 58%`), "1 Download" and a "No other downloads" panel under the running download.
* **Password-protected servers:** a `401` now opens a sign-in form (user name, password) and the download goes on with
  them, on Windows and Android alike. Credentials are sent only to the server they were typed for and are hidden in the UI.
* **Run a program after each download** (Windows): Options → Downloads. Use it for a virus scanner, for example
  `"C:\Program Files\Windows Defender\MpCmdRun.exe" -Scan -ScanType 3 -File "%FILE%"`. The file name is passed as one
  argument, never through a shell.
* Android workflow prints the NDK/toolchain it uses and keeps the Gradle reports when a build fails.

## Getting the installer

* Every push to `main` (and *Actions → Desktop → Run workflow*) builds the Windows installer: open the finished run and download the artifact **nova-desktop-windows** (the `…-setup.exe` and the two extension `.zip` files). The artifact **ui-screenshots** only holds pictures of the UI test.
* The same runs also build the Android APK (artifact **nova-android-apk**).
* Pushing a tag such as `v0.4.1` runs *Release*, which builds everything (Windows, Linux, Android) and publishes a GitHub release with checksums.

## Security and releasing

See `docs/SECURITY.md` for what is protected and what is not, and `docs/RELEASE.md` for signing and publishing (the installer must be code-signed by you).

## Tools (FFmpeg, yt-dlp, Deno)

The app looks for each tool in this order: the folder where it installs tools itself (`%APPDATA%\app.nova.downloader\tools`), the files shipped with the installer (`<install dir>\resources`), then `PATH`.
If something is missing, a banner offers a one-click install; on Windows it is also done automatically on first start (*Settings → Tools* turns that off).
Downloads come from the official yt-dlp, BtbN FFmpeg and Deno release pages and are rejected if their SHA-256 does not match the published checksum.
YouTube needs a JavaScript runtime for yt-dlp; Nova installs Deno for that and puts it on yt-dlp's `PATH` only.
On Linux/macOS install FFmpeg with your package manager.

## Windows beta (installer)

Tag a release (`git tag v0.1.0 && git push origin v0.1.0`) and download
`Nova-<version>-windows-x64-setup.exe` from the draft GitHub release. The installer is per-user,
bundles a hash-checked yt-dlp and an LGPL FFmpeg build, and is **unsigned**, so Windows SmartScreen
will warn on first run ("More info" → "Run anyway").

## Use

```text
nova get <url> -o <dir-or-file> [-c 4] [--sha256 HEX]
nova media inspect <url> [--ytdlp PATH] [--json]
nova media get <url> [--quality best|smallest|audio] [--height 720] [--all] --ytdlp PATH
nova media doctor --ytdlp PATH
```

Environment: `NOVA_YTDLP`, `NOVA_YTDLP_SHA256`, `NOVA_FFMPEG`, `NOVA_FFPROBE`.
Cookies are used only when you pass `--cookies <file>` and only for content your own account may access.

Exit codes: `0` ok, `1` error, `2` partial playlist failure, `3` validation failed, `4` login/private/DRM, `130` cancelled.

## Build and test

```text
cargo test --workspace      # needs ffmpeg + ffprobe on PATH for the media tests
cargo clippy --workspace --all-targets -- -D warnings
```

## GitHub

* `ci.yml` — fmt, clippy, tests on Linux and Windows (installs FFmpeg), MSRV 1.88, Android native build (non-blocking until first green).
* `release.yml` — on tag `v*`: Windows x64/ARM64 zip (nova.exe, nova_ffi.dll, header, pinned yt-dlp.exe), Linux tarball, Windows installer, browser extension packages, signed Android APK, SHA256SUMS, draft GitHub release.
* `desktop.yml` — backend clippy/tests (with Tauri system libs) and a Chromium UI smoke test with screenshots.
* `audit.yml` — weekly `cargo audit`.

Release: `git tag v0.1.0 && git push origin v0.1.0`.

## Limits you should know

* Downloading from Instagram/TikTok may be restricted by their terms of use. Nova only handles public content or content your own authorised session can access; it does not bypass DRM, payment, CAPTCHA or private accounts.
* TLS uses `ring` (no post-quantum key exchange). The Android app avoids the system verifier (which needs Java-side set-up) and trusts the bundled Mozilla root list (`bundled-roots` feature of `nova-download-core`).
* Not in this build: sign-in dialog for password-protected servers, virus-scanner hook, torrents on Android, seeding after a torrent finishes.
* Torrents were verified with a local seed on one machine; they have not been tried against public swarms yet. `librqbit` needs an IPv6-capable network stack to start (Windows and Android have one); on a machine with IPv6 disabled at the OS level a torrent may fail to start.
* YouTube extraction depends on yt-dlp keeping up with YouTube; it was not tested against live YouTube from the build machine.
* The SSRF check resolves hostnames before the first request and checks IP literals on redirects; it does not pin the resolved address.
