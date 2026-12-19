# Third-party components

| Component | Use | License | Bundled |
|---|---|---|---|
| yt-dlp | Site extraction (sidecar process) | The Unlicense | Yes, pinned in `third_party/yt-dlp.pins` |
| FFmpeg / FFprobe | Mux and validation (separate process) | LGPL-2.1+ or GPL-2+ depending on the build | **No.** Install it yourself or point `NOVA_FFMPEG` / `NOVA_FFPROBE` at it |
| Rust crates | See `Cargo.lock` | MIT / Apache-2.0 and similar | Statically linked |

FFmpeg is deliberately not redistributed by this repository. If you ship a build
of FFmpeg with your product you must follow its license (LGPL builds without
GPL components are the usual choice) and publish the corresponding notices.
