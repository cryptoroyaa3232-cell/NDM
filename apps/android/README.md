# Nova for Android

The Android app has **its own screens**; nothing of the Windows UI is shipped in the APK or reachable from it.

* **Screens**: `ui/` (`index.html`, `app.css`, `android-ui.js`, `android-i18n.js`, `android-shim.js`, fonts) is copied
  into the APK by Gradle (`copyUi`) and shown in a `WebView`. Three tabs you can swipe between (Queue, Completed,
  Settings), one card per download, sheets for everything else.
* **Engine**: `crates/app-core` (queue, settings, link analysis) through `crates/android-jni` – the only part shared
  with Windows. `ui/android-shim.js` is the single door out of the page and refuses commands that are not on the
  Android list; `Bridge.kt` carries the rest to Rust over JNI.
* **Phone side (Kotlin)**: `MainActivity` (WebView, Back, opening files, notification permission), `Backend`
  (starts the engine from the Activity, the service or a notification button), `Tracker` (follows every task so
  the panel works without the screen), `Publisher` (MediaStore), `DownloadService` + `Notices` + `Control` +
  `ControlReceiver` (the notification panel).

## Two products, one engine

Windows is built like **IDM** (menu bar, toolbar, category tree, table rows, tray, scheduler, site grabber, browser
hand-off, hot-keys). Android is built like **ADM** (compact one-row download items, swipe tabs, notification panel
with Start all / Stop all / Exit, Wi-Fi only, share-to-Nova, share a finished file, clipboard link capture). Only the
Rust core is shared; `node apps/android/dev/split_check.mjs` (run in CI) fails if platform code leaks across.

## Storage and permissions

* A running download is written to `getExternalFilesDir(DIRECTORY_DOWNLOADS)` (no permission).
* When it is complete, `Publisher` copies it into **`Download/Nova download manager`** through
  `MediaStore.Downloads` and removes the private copy. A failed or short copy removes the half-written entry,
  keeps the private file, tells the user and retries on the next start. A name that exists is never overwritten.
* The manifest has **no** `MANAGE_EXTERNAL_STORAGE`, no storage permission and no "all files access" screen.
  `ACCESS_NETWORK_STATE` is used only for "Wi-Fi only". `POST_NOTIFICATIONS` (Android 13+) is requested only after the first download is added, with an explanation.

## Notification panel

`Queue N • Finished M`, `Service is started / idle`, and three real actions – **Start all** (paused, failed and
waiting items; never a finished one), **Stop all** (pauses the running ones, partial files kept) and **Exit**
(pauses, waits briefly, stops the service, closes the screen; nothing is deleted). Counts come from the engine's own
list (`Tracker`), updates are limited to one per second, the service is foreground only while something downloads.

```
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 -o apps/android/app/src/main/jniLibs build --release -p nova-android-jni
cd apps/android && gradle assembleRelease
```

Checks that run without a phone: `cargo test -p nova-android-jni` and `node apps/android/dev/shim_smoke.mjs`
(the real Android UI on a fake engine; needs `npm i jsdom`). A compiled APK still has to be tried on a real phone.
