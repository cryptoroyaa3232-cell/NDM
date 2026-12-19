# Releasing Nova

1. **Version** — bump `version` in `apps/desktop/src-tauri/tauri.conf.json` and every `Cargo.toml`.
2. **Checks** — `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, the same inside `apps/desktop/src-tauri`, and `python3 apps/desktop/dev/ui_smoke.py`. CI runs all of these.
3. **Supply chain** — `cargo audit` and `cargo deny check` (already in CI); build with `--locked` so only the committed `Cargo.lock` is used.
4. **Tag** — `git tag vX.Y.Z && git push --tags`. The `Release` workflow builds the installer.
5. **Sign the installer (you must do this)** — an unsigned installer is flagged by SmartScreen. Use an EV/OV code-signing certificate or Azure Trusted Signing, e.g. `signtool sign /fd SHA256 /tr <timestamp-url> /td SHA256 Nova_x64-setup.exe`. Keep the key in a hardware token or CI secret, never in the repository.
6. **Publish checksums** — upload `SHA256SUMS` next to the installer and put the same hash in the release notes.
7. **SBOM (optional)** — `cargo cyclonedx` for the list of dependencies.
8. **Auto-update (not included yet)** — when you add the Tauri updater, generate a key with `tauri signer generate`, embed only the *public* key in the app and keep the private key offline.

## Browser extension

* `node --test` and `node build.mjs` in `extensions/browser` run in CI and in the release workflow; the packages end up in the installer (so *Settings → Browser* can open them) and next to it in the release.
* Chrome Web Store / Edge Add-ons: upload `Nova-<version>-extension-chrome-edge.zip`, then add the store's extension ID to `CHROME_EXTENSION_IDS` (see `docs/BROWSER.md`).
* Firefox: upload `Nova-<version>-extension-firefox.zip` to addons.mozilla.org (unlisted is enough) to get a signed `.xpi`; users of release Firefox cannot install an unsigned one.
* Bump `version` in `extensions/browser/package.json` together with the app.

## Android

The phone layout (`data-ui="adm"`, below 720 px or *Settings → Layout*) is the same web UI. A real APK needs Tauri mobile: install Android Studio, the SDK and NDK, then `cargo tauri android init` and `cargo tauri android build`. The Rust side needs `#[cfg(desktop)]` around the tray, single-instance and autostart code first. This has **not** been done or tested.
