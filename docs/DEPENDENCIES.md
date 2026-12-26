# Dependencies and security advisories

How NDM keeps its dependencies safe, what was changed and why, and the exceptions that remain. The audit policy is
`.cargo/audit.toml`; the audit runs in `.github/workflows/audit.yml` for both lockfiles (`Cargo.lock` and
`apps/desktop/src-tauri/Cargo.lock`) on every change to a manifest or lockfile and every Monday.

## Rules

* No `cargo update` without reading the lockfile diff. Changes are made per package (`cargo update -p <crate> --precise
  <version>`) and the before/after list of packages is reviewed.
* No blind major upgrades: a major bump is made only for a reason (here: `zip 2` to `9`, `quick-xml 0.38` to `0.41`), the
  code that uses the crate is read and adapted, and the tests are run.
* The Rust MSRV (`rust-version = "1.88"`) holds. Cargo's resolver picks MSRV-compatible versions (`zip 9.7.3`, not the
  newer `9.10.0` which needs 1.89).
* An advisory is ignored only in `.cargo/audit.toml`, with a written analysis below. `scripts/check_audit_exceptions.sh`
  fails CI if an ignored advisory is not documented here, or a documented exception is no longer ignored.
* A yanked version is never an exception.

## Changed in this round

Audit before: 12 vulnerabilities and 4 warnings in each lockfile. After: 1 vulnerability (the exception below) and
only the listed informational warnings.

| Crate | From to | Advisories | Notes |
|---|---|---|---|
| `serde_json` | 1.0.154 to 1.0.157 | RUSTSEC-2026-0649, -0650, -0659 | Patch release (needs 1.0.157). Parses untrusted JSON (server answers, browser messages, AI), so it matters. |
| `serde`, `serde_core`, `serde_derive` | 1.0.229 to 1.0.230 | yanked | Patch release. |
| `quick-xml` | 0.38.4 to 0.41.0 | RUSTSEC-2026-0194, -0195 | Direct dependency of `media-engine` (DASH manifests, which come from servers): the DoS fixes apply. The old 0.38 is gone from the graph; `librqbit-upnp` already used 0.41. The desktop lock also holds 0.42.0 (from `tauri`'s dependency tree), which is patched too. |
| `zip` | 2.6.1 to 9.7.3 | RUSTSEC-2026-0367, -0368, -0369, -0429, -0545, -0548 | Direct dependency of `app-core` (installing FFmpeg) and of the desktop app (unpacking the browser extension). Neither calls the flawed `extract()`/`ZipStreamReader`/AES paths: both unpack by hand, entry by entry. Upgraded anyway, because a vulnerable version in the graph is not acceptable. Only change needed: `ZipFile::name()` now returns a `Result`; an entry whose name cannot be read is skipped. |

Packages added or removed in the lockfile by this: `zip 9` brings `constant_time_eq 0.6.2`, `typed-path 0.13.0` and
`zeroize_derive 1.5.0`; `arbitrary` and `derive_arbitrary` left. Both lockfiles changed in exactly these packages.

Tests after the change: the whole workspace test suite, plus the zip unpacking code of the desktop app (which cannot
be built here) compiled and tested separately against `zip 9.7.3`, including entries with `..`, absolute and
backslash paths.

## Exceptions

<!-- exceptions:begin -->

### RUSTSEC-2026-0293: `ringbuf 0.4.8` (vulnerability; owner-approved exception)

* **Where.** `librqbit-utp 0.7.0` (the uTP transport of BitTorrent), through `librqbit 9.1.0`, in the optional `torrent`
  feature of `app-core`. Built into the Windows desktop app; not built for Android (`android-jni` does not turn
  `torrent` on).
* **Why it cannot be fixed now.** The patched line is `ringbuf >= 0.5.2` (a different minor series under 0.x semver).
  The newest `librqbit-utp` (0.7.0) requires `ringbuf ^0.4.7` and the newest `librqbit` (9.1.0) requires
  `librqbit-utp ^0.7`; the lockfile cannot move. A fork or `[patch]` of an unknown source is not allowed by the
  project rules.
* **The flaw.** `Consumer::skip` and `Consumer::clear` are not panic-safe: if the `Drop` of an element panics, an
  element is dropped twice later.
* **Why it is not reachable here.** The source of `librqbit-utp 0.7.0` uses `SharedRb<Heap<u8>>` (`stream_tx.rs`) and
  calls `Consumer::skip` once; the elements are `u8`, which has no `Drop`, so nothing can panic during the drop.
  `Consumer::clear` is not used. The data in the buffer comes from the network, but no element's `Drop` depends on it.
* **What ends the exception.** A `librqbit-utp` release on `ringbuf >= 0.5.2`, or turning the `torrent` feature off.
  Check on each Monday audit; when `cargo update -p librqbit` brings it, delete the entry.
* **Residual risk.** Low (no known trigger). This is an exception to the "no vulnerable version in the graph" rule and
  it is final only with the owner's approval. **Approved by the project owner on 2026-12-21** (given in the working
  conversation: full approval of this exception and of the remaining Phase 3 work). Review on each audit run.

### RUSTSEC-2026-0543: `chrono 0.4.45` (unmaintained, no flaw reported)

* **Where.** `m3u8-rs 6.0.1` (HLS playlists, in `media-engine`) and `librqbit-dht 9.1.0`, so removing one would not remove
  the crate. Both lockfiles.
* **Assessment.** An unmaintained notice, not a vulnerability. The suggested alternatives (`jiff`, `time`) cannot be
  swapped in without replacing `m3u8-rs` and `librqbit-dht`. A replacement HLS parser would be new code on untrusted input
  for no security gain today, so it is not done.
* **What ends it.** A maintained `chrono`, or `m3u8-rs`/`librqbit` moving to another date crate. Re-evaluated when either
  releases.

### RUSTSEC-2026-0717: `tao 0.35.3` (unsound; Linux/BSD-only scoped exception)

* **Where.** `tao 0.35.3` is pulled in by `tauri-runtime-wry 2.11.4` in the desktop app's lockfile.
* **The issue.** On X11, a failed `XOpenDisplay` can leave a null display pointer that the affected raw-display-handle functions dereference. The advisory marks Linux and BSD as affected; Windows is not affected.
* **Applicability.** NDM's desktop distribution target is Windows. Android uses the separate Android JNI runtime and does not link `tao`. The Linux CI job compiles and tests the desktop backend but does not ship a Linux binary. A locally built Linux desktop app remains within the advisory's scope, so this is not described as harmless.
* **What ends the exception.** Before publishing a Linux/BSD desktop build, upgrade the Tauri runtime stack to a release using `tao >=0.37.2` (the upstream `tauri-runtime-wry 2.12.3` line requires `tao ^0.37.0`) and rerun the Linux desktop build and tests. Re-evaluate the exception on each Tauri upgrade.
* **Residual risk.** A Linux developer who builds and runs the desktop app with an unavailable X11 server may hit the undefined-behavior path. The exception is limited to the currently shipped Windows desktop and Android targets; it must not be carried into a Linux release.

### `unic-*` 0.9.0 (unmaintained): RUSTSEC-2025-0075, RUSTSEC-2025-0080, RUSTSEC-2025-0081, RUSTSEC-2025-0098, RUSTSEC-2025-0100

* **Where.** `urlpattern` inside `tauri` (desktop lock only; in the Windows build).
* **Assessment.** Unicode data tables; no flaw reported; it follows tauri's own update. Re-check on each tauri update.

### Linux-only crates of the desktop lock: RUSTSEC-2024-0370, RUSTSEC-2024-0429, RUSTSEC-2026-0370, RUSTSEC-2026-0371, RUSTSEC-2026-0372

`proc-macro-error`, `glib 0.18.5` (unsound iterator in the gtk-rs 0.18 line), `zvariant`, `zbus_names`,
`zvariant_derive`. They are GTK/D-Bus support that `tauri` pulls in on Linux only. The shipped desktop build is Windows:
`cargo tree --target x86_64-pc-windows-msvc -e normal,build -i <crate>` finds none of them. They end with a tauri update
that moves off gtk-rs 0.18. Not a risk to the Windows or Android build.

<!-- exceptions:end -->

## Duplicate versions

`cargo tree --workspace --all-features -d` lists: `getrandom` (0.2, 0.3, 0.4), `hashbrown`, `rand`/`rand_core`, `syn`
(2, 3), `thiserror` (1, 2), `jni-sys` (0.3, 0.4), `untrusted` (0.7, 0.9), `libc`. They come from crates that moved to a
newer major at different times (for example `thiserror 1` from `keyring`-era and `librqbit` dependencies); none has an
advisory. They are watched, not forced.

## New or changed dependencies

| Crate | Version | Source | License | Why |
|---|---|---|---|---|
| `zip` | 9.7.3 | crates.io | MIT | extract FFmpeg; unpack the browser extension |
| `constant_time_eq` | 0.6.2 | crates.io | CC0-1.0 OR MIT-0 OR Apache-2.0 | dependency of `zip` |
| `typed-path` | 0.13.0 | crates.io | MIT OR Apache-2.0 | dependency of `zip` |
| `zeroize_derive` | 1.5.0 | crates.io | Apache-2.0 OR MIT | dependency of `zip` |
| `quick-xml` | 0.41.0 | crates.io | MIT | DASH manifests |
| `serde_json` | 1.0.157 | crates.io | MIT OR Apache-2.0 | JSON everywhere |
| `serde` family | 1.0.230 | crates.io | MIT OR Apache-2.0 | serialization |
| `percent-encoding` | 2.3.2 | crates.io | MIT OR Apache-2.0 | proxy credentials in addresses |
| `keyring` | 3.x | crates.io | MIT OR Apache-2.0 | Windows Credential Manager (opt-in feature) |

Android Keystore and `org.json` (test only: `org.json:json:20240303`, JSON license) are Android/test components, not Cargo
crates.

**Not yet integrated.** ArmanVPN, Aether, WireGuard and the other VPN/route components of the specification are not in
the code. When one is added, its version, source (URL and commit), license and the reason for it are recorded in this
table in the same change; code of unknown origin or license does not go in.
