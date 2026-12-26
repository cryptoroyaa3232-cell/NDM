# Video and audio streams on Android

## The path

1. The add screen calls `analyze_link`. A stream or a site page comes back as `kind: "media"` with the items and, for
   each, the qualities the source really offers, each with its download **plan**.
2. The UI checks `tools_status`. Without FFmpeg and FFprobe it says so and stops: every finished file is validated with
   FFprobe and separate audio/video are merged with FFmpeg, so nothing could be delivered.
3. The person picks a quality (for a playlist or carousel: which items). Several links added at once take the first
   (best) quality without asking.
4. `add_media` sends `{ source_url, title, plan }` back. Audio and video that arrive separately are in the plan and
   are merged by the engine.
5. The task behaves like any other download: progress, pause, resume, cancel; FFprobe validation before the file is
   published into `Download/Nova download manager`.

The engine, the validation and the queue are the existing ones (`media-engine`, `app-core`); nothing was copied.

## What stops the page from writing its own plan

* `add_media` is on the native allowlist only with a strict schema (`guard.rs`, `BridgeGuard.kt`): http(s) addresses
  only, at most two streams and 50,000 segments, headers without line breaks, and a closed list of output types (no
  `.apk`, `.sh`, `.exe`). Its size limit is 4 MiB, because a long stream lists every segment.
* The core accepts only a plan **it issued** in this session (from `analyze_link`), or the plan of an existing media task
  (a retry). Anything else is `plan_not_issued`. After the app restarts, a link is analyzed again.
* Every request the plan causes still goes through the SSRF, DNS, redirect and proxy policy of `download-core`.

## FFmpeg on a phone

Android has no FFmpeg. The core looks for `libffmpeg.so` and `libffprobe.so` among the app's native libraries
(`applicationInfo.nativeLibraryDir`). **This repository does not ship them**, so in the APK as built today stream
downloads are **not available**, and the UI says so. To enable them:

1. Put Android builds of FFmpeg and FFprobe, renamed to `libffmpeg.so` and `libffprobe.so`, in
   `apps/android/app/src/main/jniLibs/<abi>/` (`arm64-v8a` first). Record their source, version and license in
   `docs/DEPENDENCIES.md`; use an LGPL build unless the project accepts GPL.
2. Extract native libraries to disk so they can be executed: `packaging { jniLibs { useLegacyPackaging = true } }` in
   `apps/android/app/build.gradle.kts`.
3. Test on a real device: analyze, choose, download, play. Nothing below has been run on a phone.

## Support matrix

| Source | With FFmpeg packaged | As built today |
|---|---|---|
| Direct file link (video, audio, any) | yes (plain download) | yes |
| HLS (`.m3u8`) and DASH (`.mpd`) links | yes (tested on Linux, not on a phone) | no: clear message |
| Sites with their own adapter (Instagram, TikTok) | code is present; **not verified on Android** | no |
| Sites that need yt-dlp (YouTube and most others) | **no**: there is no yt-dlp on a phone | no |

`tools_status` reports this per adapter (`usable`). No site is claimed as supported without it having been tested.

## Tests

`crates/android-jni/tests/media.rs` drives the bridge as the phone does, with real FFmpeg and a local server: HLS and
DASH analyze, choose, download, validate; a forged plan is refused; pause, resume, cancel; a phone without FFmpeg
fails clearly and publishes nothing. `apps/android/dev/shim_smoke.mjs` covers the chooser. Not covered: anything on a
real device or emulator, and the Kotlin start-up code (not compiled here).
