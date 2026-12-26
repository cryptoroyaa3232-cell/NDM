# CI: what runs, and what each failure means

Every check below must pass. None is allowed to fail quietly: there is no `continue-on-error` on a test, no skipped
test and no lowered lint level. The one `continue-on-error` that remains in `ci.yml` is `android-native` (it
duplicates the blocking APK build in `android.yml`), and the one in `release.yml` is the experimental Windows ARM64
build.

| Requirement | Where |
|---|---|
| `cargo fmt --all --check` (and the desktop crate, which is outside the workspace) | `ci.yml` / `lint` |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | `ci.yml` / `lint` |
| `cargo test --workspace --locked` on Linux and Windows | `ci.yml` / `test` |
| Android JNI tests, native bridge guard | `ci.yml` / `test` and `security-tests`; `android.yml` |
| SSRF, DNS, redirect, proxy, proxy credentials, bridge guard | `ci.yml` / `security-tests` (also in `test`) |
| Android UI smoke, lint, platform split | `ci.yml` / `android-ui`; `android.yml` |
| Desktop UI logic (jsdom) and Chromium UI smoke | `desktop.yml` / `ui-logic`, `ui-smoke` |
| Desktop backend clippy and tests | `desktop.yml` / `backend` |
| Browser extension tests and packages | `ci.yml` / `extension` |
| Kotlin unit tests (`BridgeGuardTest`) | `android.yml` (Gradle `testDebugUnitTest`) |
| `cargo audit` on both lockfiles, with documented exceptions | `audit.yml`, called from `ci.yml` / `audit` |
| Minimum Rust version | `ci.yml` / `msrv` |
| ArmanVPN adapter contract (stand-in core) | `ci.yml` / `test` and `security-tests` |
| ArmanVPN adapter on the real, pinned Windows core | `ci.yml` / `arman-core` |

## FFmpeg in the tests

The media tests build real HLS, DASH and MP4 fixtures and check them with FFprobe. `NDM_REQUIRE_FFMPEG=1` is set in
`ci.yml` and `desktop.yml`: with it, `nova_testkit::have_ffmpeg()` panics with the reason (which tool, what error, the
`PATH`) instead of returning `false`, so a runner without FFmpeg fails instead of skipping the tests. Without the
variable (a developer machine) the tests skip as before.

The versions are pinned: runner images are `ubuntu-24.04` (FFmpeg 6.1.x from the distribution) and `windows-2022`
(Chocolatey `ffmpeg --version=9.0.1`); a step compares `ffmpeg -version` with the pin and fails on a mismatch.

## The Windows DASH failure (`dash_stream_is_detected_downloaded_and_muxed`, `MediaError::Unavailable`)

**Cause.** `MediaError::Unavailable` is what the engine reports for an HTTP 404 or 410. The test builds its DASH fixture
with `ffmpeg -f dash <absolute path>/manifest.mpd`. FFmpeg's DASH muxer finds the folder of the output by searching the
output path for `/` (`libavformat/dashenc.c`: `strrchr(c->dirname, '/')`, and the folder is empty if there is none). On
Windows the path is `C:\Users\...\manifest.mpd`, which has no `/`, so the manifest was written where the path said but the
segments and the init file went to the process's working directory. The test server then had no segment files to
serve and answered 404, which the engine reported as `Unavailable`. FFmpeg and FFprobe were present and working; that
is why the failure looked like a missing tool.

**Fix.** The test runs FFmpeg inside the fixture folder with relative names (`nova_testkit::ffmpeg_in`), which is
correct on every platform, and asserts that the manifest and at least two segments exist before the engine runs, so a
broken fixture is reported as a fixture problem. The test was not skipped or weakened.

**Evidence and limit.** The FFmpeg source behaviour was read directly; the failure itself could not be reproduced here
because there is no Windows machine in this environment. The first Windows run of `ci.yml` is the confirmation.

## The UI smoke test (`data-ui="idm"`)

`apps/desktop/dev/ui_smoke.py` expected `<html data-ui="idm">`. The Windows UI no longer has that attribute on purpose:
the Android and Windows screens were split, there is no layout switch, and two other checks assert that `data-ui` is
gone (`apps/desktop/dev/jsdom_smoke.mjs`, `apps/android/dev/split_check.mjs`). The smoke test was out of date, not the
page. It now asserts the real structure (`dir="rtl"`, no `data-ui`, and the menu bar, toolbar and category tree visible).
The Chromium run itself needs a Playwright browser download that this environment cannot do, so it runs in CI.

## Formatting and lint

`cargo fmt --all` was applied to the files that failed the check (the AI crate and a few `app-core` files; formatting
only). The two `collapsible_if` findings in the AI crate (`risk.rs`, `lib.rs`) were fixed by collapsing them with `let`
chains; no `allow` was added.
