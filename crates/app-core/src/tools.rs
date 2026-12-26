//! Locating FFmpeg/yt-dlp, building the media engine, and updating yt-dlp.

use crate::error::AppError;
use nova_download_core::{CancellationToken, DownloadOptions, Downloader};
use nova_media_engine::{FfmpegConfig, MediaEngine, Tools};
use nova_ytdlp_bridge::{BridgeConfig, YtDlp};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub struct ToolPaths {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub ytdlp: Option<PathBuf>,
    /// JavaScript runtime that yt-dlp needs for YouTube.
    pub deno: Option<PathBuf>,
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")
        .and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(exe(name))).find(|p| p.is_file()))
}

/// Folders where a shipped tool may live.
///
/// Tauri puts files listed as `resources/*` under `<resource dir>/resources/`
/// (not directly in the resource dir), and a portable copy keeps them next to
/// the executable, so every plausible place is searched.
fn bundled_dirs(resource_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(r) = resource_dir {
        dirs.push(r.to_path_buf());
        dirs.push(r.join("resources"));
    }
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        dirs.push(exe_dir.clone());
        dirs.push(exe_dir.join("resources"));
    }
    dirs
}

/// Folder where the app installs tools it downloads itself.
pub fn installed_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("tools")
}

/// Preference: copy installed or updated by the app in the data dir, then the
/// copy shipped with the app, then whatever is on PATH.
pub fn resolve(resource_dir: Option<&Path>, data_dir: &Path) -> ToolPaths {
    let installed = installed_dir(data_dir);
    let dirs = bundled_dirs(resource_dir);
    let find = |name: &str| -> Option<PathBuf> {
        std::iter::once(installed.join(exe(name)))
            .chain(dirs.iter().map(|d| d.join(exe(name))))
            .find(|p| p.is_file())
            .or_else(|| on_path(name))
    };
    ToolPaths {
        ffmpeg: find("ffmpeg").unwrap_or_else(|| exe("ffmpeg").into()),
        ffprobe: find("ffprobe").unwrap_or_else(|| exe("ffprobe").into()),
        ytdlp: find("yt-dlp"),
        deno: find("deno"),
    }
}

impl ToolPaths {
    /// True when the path points at a real file (not just the bare command name).
    pub fn has_ffmpeg(&self) -> bool {
        self.ffmpeg.is_file() && self.ffprobe.is_file()
    }
    pub fn has_deno(&self) -> bool {
        self.deno.as_ref().is_some_and(|p| p.is_file())
    }
    pub fn has_ytdlp(&self) -> bool {
        self.ytdlp.as_ref().is_some_and(|p| p.is_file())
    }
}

/// yt-dlp settings: the Deno folder is put on its PATH so YouTube works.
pub fn bridge_config(binary: &Path, paths: &ToolPaths) -> BridgeConfig {
    let mut cfg = BridgeConfig::new(binary);
    if let Some(dir) = paths.deno.as_ref().and_then(|d| d.parent()) {
        cfg.extra_path.push(dir.to_path_buf());
    }
    cfg
}

pub fn build_engine(downloader: Arc<Downloader>, paths: &ToolPaths) -> MediaEngine {
    let tools = Arc::new(Tools::new(FfmpegConfig {
        ffmpeg: paths.ffmpeg.clone(),
        ffprobe: paths.ffprobe.clone(),
        ..Default::default()
    }));
    let ytdlp = paths.ytdlp.as_ref().and_then(|p| YtDlp::new(bridge_config(p, paths)).ok()).map(Arc::new);
    let mut engine = MediaEngine::new(downloader, tools, ytdlp);
    for a in nova_site_adapters::default_adapters() {
        engine.register_adapter(a);
    }
    engine
}

fn hash_for(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hash, name) = l.split_once(char::is_whitespace)?;
        (name.trim().trim_start_matches('*') == asset && hash.len() == 64).then(|| hash.to_ascii_lowercase())
    })
}

/// Downloads the newest yt-dlp release into the data dir after checking its
/// SHA-256 against the release's published checksums. The previous copy is
/// kept as `.bak` so a bad update can be rolled back.
pub async fn update_ytdlp(
    downloader: &Downloader,
    data_dir: &Path,
    base: &str,
    cancel: &CancellationToken,
) -> Result<PathBuf, AppError> {
    update_ytdlp_with(downloader, data_dir, base, cancel, None).await
}

pub async fn update_ytdlp_with(
    downloader: &Downloader,
    data_dir: &Path,
    base: &str,
    cancel: &CancellationToken,
    progress: Option<nova_download_core::ProgressFn>,
) -> Result<PathBuf, AppError> {
    let asset = if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp_linux" };
    let sums = downloader.fetch_bytes(&format!("{base}/SHA2-256SUMS"), &[], 1024 * 1024).await?;
    let sums = String::from_utf8_lossy(&sums);
    let want = hash_for(&sums, asset)
        .ok_or_else(|| AppError::other("update_failed", format!("no checksum published for {asset}")))?;

    let dir = data_dir.join("tools");
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(exe("yt-dlp"));
    let fresh = dir.join(format!("{}.new", exe("yt-dlp")));
    let _ = std::fs::remove_file(&fresh);
    let opts = DownloadOptions {
        expected_sha256: Some(want),
        overwrite: true,
        connections: 1,
        progress,
        ..Default::default()
    };
    downloader.download(&format!("{base}/{asset}"), &fresh, &opts, cancel).await?;
    if target.exists() {
        let _ = std::fs::rename(&target, dir.join(format!("{}.bak", exe("yt-dlp"))));
    }
    std::fs::rename(&fresh, &target)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(target)
}

/// Where FFmpeg is downloaded from on Windows: BtbN's LGPL build, whose
/// checksum file is published next to the archive.
pub const FFMPEG_BASE: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest";
pub const FFMPEG_ARCHIVE: &str = "ffmpeg-master-latest-win64-lgpl.zip";

/// Pulls `ffmpeg` and `ffprobe` out of a downloaded archive into `dir`.
/// Only those two files are read, whatever else the archive contains, and
/// names are matched by file name so a hostile path cannot escape `dir`.
pub fn extract_ffmpeg(zip_path: &Path, dir: &Path) -> Result<(), AppError> {
    extract_named(zip_path, dir, &[exe("ffmpeg"), exe("ffprobe")], true)
}

/// Extracts exactly the files called `wanted` (matched by file name). With
/// `require_bin` only entries under a `bin/` folder count.
pub fn extract_named(zip_path: &Path, dir: &Path, wanted: &[String], require_bin: bool) -> Result<(), AppError> {
    let file = std::fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| AppError::other("install_failed", format!("the FFmpeg archive is not valid: {e}")))?;
    std::fs::create_dir_all(dir)?;
    let mut found = 0;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| AppError::other("install_failed", format!("cannot read the FFmpeg archive: {e}")))?;
        if !entry.is_file() {
            continue;
        }
        // zip 9 can fail to read a name (not valid text): such an entry is not one of the wanted tools.
        let Ok(name) = entry.name().map(|n| n.replace('\\', "/")) else { continue };
        let base = name.rsplit('/').next().unwrap_or("");
        // Only `bin/<tool>`; the archive also holds docs and samples.
        if !wanted.iter().any(|w| w == base) || (require_bin && !name.contains("/bin/")) {
            continue;
        }
        let out = dir.join(format!("{base}.new"));
        let mut f = std::fs::File::create(&out)?;
        std::io::copy(&mut entry, &mut f)?;
        drop(f);
        std::fs::rename(&out, dir.join(base))?;
        found += 1;
    }
    if found < wanted.len() {
        return Err(AppError::other("install_failed", "the downloaded archive does not contain the expected tools"));
    }
    Ok(())
}

/// Downloads FFmpeg (Windows builds only) into the data dir, after checking the
/// archive against the SHA-256 published beside it.
pub async fn install_ffmpeg(
    downloader: &Downloader,
    data_dir: &Path,
    base: &str,
    archive: &str,
    cancel: &CancellationToken,
    progress: Option<nova_download_core::ProgressFn>,
) -> Result<(), AppError> {
    let sums = downloader.fetch_bytes(&format!("{base}/checksums.sha256"), &[], 4 * 1024 * 1024).await?;
    let want = hash_for(&String::from_utf8_lossy(&sums), archive)
        .ok_or_else(|| AppError::other("install_failed", format!("no checksum published for {archive}")))?;
    let dir = installed_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    let zip_path = dir.join(format!("{archive}.part"));
    let _ = std::fs::remove_file(&zip_path);
    let opts = DownloadOptions {
        expected_sha256: Some(want),
        overwrite: true,
        connections: 4,
        progress,
        ..Default::default()
    };
    downloader.download(&format!("{base}/{archive}"), &zip_path, &opts, cancel).await?;
    let result = extract_ffmpeg(&zip_path, &dir);
    let _ = std::fs::remove_file(&zip_path);
    result
}

pub const DENO_BASE: &str = "https://github.com/denoland/deno/releases/latest/download";
pub const DENO_ARCHIVE: &str = "deno-x86_64-pc-windows-msvc.zip";

/// Deno publishes `<asset>.sha256sum` as PowerShell `Get-FileHash` output
/// ("Hash : <hex>"), not as a `sha256sum` line, so accept both shapes.
pub fn parse_single_hash(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        let candidate = match line.split_once(':') {
            Some((k, v)) if k.trim().eq_ignore_ascii_case("hash") => v.trim(),
            _ => line.split_whitespace().next().unwrap_or(""),
        };
        if candidate.len() == 64 && candidate.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(candidate.to_ascii_lowercase());
        }
    }
    None
}

/// Downloads the Deno runtime (Windows) so yt-dlp can solve YouTube's
/// signature challenges. The archive is checked against Deno's published hash.
pub async fn install_deno(
    downloader: &Downloader,
    data_dir: &Path,
    base: &str,
    archive: &str,
    cancel: &CancellationToken,
    progress: Option<nova_download_core::ProgressFn>,
) -> Result<(), AppError> {
    let sum = downloader.fetch_bytes(&format!("{base}/{archive}.sha256sum"), &[], 64 * 1024).await?;
    let want = parse_single_hash(&String::from_utf8_lossy(&sum))
        .ok_or_else(|| AppError::other("install_failed", format!("no checksum published for {archive}")))?;
    let dir = installed_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    let zip_path = dir.join(format!("{archive}.part"));
    let _ = std::fs::remove_file(&zip_path);
    let opts = DownloadOptions {
        expected_sha256: Some(want),
        overwrite: true,
        connections: 2,
        progress,
        ..Default::default()
    };
    downloader.download(&format!("{base}/{archive}"), &zip_path, &opts, cancel).await?;
    let result = extract_named(&zip_path, &dir, &[exe("deno")], false);
    let _ = std::fs::remove_file(&zip_path);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn prefers_updated_then_bundled_ytdlp() {
        let data = tempfile::tempdir().unwrap();
        let res = tempfile::tempdir().unwrap();
        std::fs::write(res.path().join(exe("yt-dlp")), b"b").unwrap();
        assert_eq!(resolve(Some(res.path()), data.path()).ytdlp, Some(res.path().join(exe("yt-dlp"))));
        std::fs::create_dir_all(data.path().join("tools")).unwrap();
        std::fs::write(data.path().join("tools").join(exe("yt-dlp")), b"u").unwrap();
        assert_eq!(resolve(Some(res.path()), data.path()).ytdlp, Some(data.path().join("tools").join(exe("yt-dlp"))));
    }

    /// Regression: Tauri installs `resources/*` into `<resource dir>/resources/`,
    /// which the old lookup never searched, so a correctly installed app still
    /// reported "FFmpeg/yt-dlp not available".
    #[test]
    fn finds_tools_in_the_resources_subfolder() {
        let data = tempfile::tempdir().unwrap();
        let res = tempfile::tempdir().unwrap();
        let sub = res.path().join("resources");
        std::fs::create_dir_all(&sub).unwrap();
        for n in ["ffmpeg", "ffprobe", "yt-dlp"] {
            std::fs::write(sub.join(exe(n)), b"x").unwrap();
        }
        let p = resolve(Some(res.path()), data.path());
        assert_eq!(p.ffmpeg, sub.join(exe("ffmpeg")));
        assert_eq!(p.ffprobe, sub.join(exe("ffprobe")));
        assert_eq!(p.ytdlp, Some(sub.join(exe("yt-dlp"))));
        assert!(p.has_ffmpeg() && p.has_ytdlp());
    }

    #[test]
    fn installed_ffmpeg_wins_over_bundled() {
        let data = tempfile::tempdir().unwrap();
        let res = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(data.path().join("tools")).unwrap();
        for d in [res.path().to_path_buf(), data.path().join("tools")] {
            std::fs::write(d.join(exe("ffmpeg")), b"x").unwrap();
            std::fs::write(d.join(exe("ffprobe")), b"x").unwrap();
        }
        assert_eq!(resolve(Some(res.path()), data.path()).ffmpeg, data.path().join("tools").join(exe("ffmpeg")));
    }

    #[test]
    fn reports_missing_tools_honestly() {
        let data = tempfile::tempdir().unwrap();
        let res = tempfile::tempdir().unwrap();
        let p = resolve(Some(res.path()), data.path());
        // Nothing is shipped or installed here; only a PATH hit could change this.
        if on_path("yt-dlp").is_none() {
            assert!(!p.has_ytdlp());
        }
        if on_path("ffmpeg").is_none() {
            assert!(!p.has_ffmpeg());
        }
    }

    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
    }

    #[test]
    fn extracts_only_the_two_binaries_from_bin() {
        let d = tempfile::tempdir().unwrap();
        let z = d.path().join("f.zip");
        let (ff, fp) = (exe("ffmpeg"), exe("ffprobe"));
        make_zip(
            &z,
            &[
                (&format!("ffmpeg-x/bin/{ff}"), b"FF"),
                (&format!("ffmpeg-x/bin/{fp}"), b"FP"),
                ("ffmpeg-x/bin/ffplay.exe", b"NO"),
                ("ffmpeg-x/LICENSE.txt", b"NO"),
                (&format!("ffmpeg-x/doc/{ff}"), b"NO"),
                (&format!("../../evil/bin/{ff}.evil"), b"NO"),
            ],
        );
        let out = d.path().join("out");
        extract_ffmpeg(&z, &out).unwrap();
        assert_eq!(std::fs::read(out.join(&ff)).unwrap(), b"FF");
        assert_eq!(std::fs::read(out.join(&fp)).unwrap(), b"FP");
        let mut names: Vec<_> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names.len(), 2, "unexpected files: {names:?}");
    }

    #[test]
    fn archive_without_the_tools_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        let z = d.path().join("f.zip");
        make_zip(&z, &[("readme.txt", b"hi")]);
        let e = extract_ffmpeg(&z, &d.path().join("o")).unwrap_err();
        assert_eq!(e.code, "install_failed");
        std::fs::write(&z, b"not a zip").unwrap();
        assert_eq!(extract_ffmpeg(&z, &d.path().join("o")).unwrap_err().code, "install_failed");
    }

    #[test]
    fn parses_powershell_and_plain_single_hashes() {
        let h = "CBA84B26E0DF5AE7F74FC66B86A95B866872A86292EBD84FA1E959927EDD93BF";
        let ps = format!("Algorithm : SHA256\r\nHash      : {h}\r\n");
        assert_eq!(parse_single_hash(&ps), Some(h.to_ascii_lowercase()));
        assert_eq!(parse_single_hash(&format!("{h}  deno.zip\n")), Some(h.to_ascii_lowercase()));
        assert_eq!(parse_single_hash("Algorithm : SHA256\n"), None);
        assert_eq!(parse_single_hash("Hash : nothex"), None);
    }

    #[test]
    fn deno_folder_is_put_on_the_ytdlp_path_and_nothing_else_is() {
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(data.path().join("tools")).unwrap();
        std::fs::write(data.path().join("tools").join(exe("deno")), b"d").unwrap();
        let with = resolve(None, data.path());
        assert!(with.has_deno());
        assert_eq!(bridge_config(Path::new("yt-dlp"), &with).extra_path, vec![data.path().join("tools")]);
        let none = ToolPaths { ffmpeg: "f".into(), ffprobe: "p".into(), ytdlp: None, deno: None };
        assert!(bridge_config(Path::new("yt-dlp"), &none).extra_path.is_empty());
    }

    #[test]
    fn parses_checksum_lists() {
        let sums = format!("{}  yt-dlp.exe\n{} *yt-dlp_linux\nnot a line\n", "ab".repeat(32), "CD".repeat(32));
        assert_eq!(hash_for(&sums, "yt-dlp.exe"), Some("ab".repeat(32)));
        assert_eq!(hash_for(&sums, "yt-dlp_linux"), Some("cd".repeat(32)));
        assert_eq!(hash_for(&sums, "other"), None);
    }
}
