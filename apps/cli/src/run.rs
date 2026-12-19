use crate::cli::*;
use crate::progress::{Meter, human};
use nova_download_core::{CancellationToken, DownloadOptions, Downloader, DownloaderConfig};
use nova_media_engine::*;
use nova_ytdlp_bridge::{BridgeConfig, CookieFile, YtDlp};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct CliError {
    pub code: String,
    pub message: String,
    pub exit: u8,
}

impl CliError {
    fn new(code: &str, message: impl Into<String>, exit: u8) -> Self {
        Self { code: code.into(), message: message.into(), exit }
    }
}

impl From<MediaError> for CliError {
    fn from(e: MediaError) -> Self {
        let exit = match e {
            MediaError::Cancelled => 130,
            MediaError::ValidationFailed(_) => 3,
            MediaError::LoginRequired | MediaError::PrivateOrRestricted | MediaError::Drm => 4,
            _ => 1,
        };
        Self::new(e.code(), format!("{e} / {}", e.message_fa()), exit)
    }
}

impl From<nova_download_core::DownloadError> for CliError {
    fn from(e: nova_download_core::DownloadError) -> Self {
        MediaError::from(e).into()
    }
}

/// Cancels on Ctrl-C so partial work stays resumable.
fn cancel_on_ctrl_c() -> CancellationToken {
    let token = CancellationToken::new();
    let t2 = token.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            t2.cancel();
        }
    });
    token
}

pub async fn dispatch(cli: Cli) -> Result<(), CliError> {
    let cancel = cancel_on_ctrl_c();
    match cli.command {
        Command::Get(a) => get(a, &cancel).await,
        Command::Media { action } => match action {
            MediaAction::Inspect { url, tools, json } => inspect(&url, &tools, json, &cancel).await,
            MediaAction::Get {
                url,
                tools,
                output,
                quality,
                max_height,
                height,
                all,
                allow_reencode,
                overwrite,
                no_deep_check,
            } => {
                let choice = match (quality, height, max_height) {
                    (_, Some(h), _) => QualityChoice::ExactHeight(h),
                    (_, _, Some(h)) => QualityChoice::MaxHeight(h),
                    (Quality::Best, ..) => QualityChoice::Best,
                    (Quality::Smallest, ..) => QualityChoice::Smallest,
                    (Quality::Audio, ..) => QualityChoice::AudioOnly,
                };
                media_get(&url, &tools, output, choice, all, allow_reencode, overwrite, no_deep_check, &cancel).await
            }
            MediaAction::Doctor { tools } => doctor(&tools, &cancel).await,
        },
    }
}

async fn get(a: GetArgs, cancel: &CancellationToken) -> Result<(), CliError> {
    let dl = Downloader::new(DownloaderConfig { allow_private_hosts: a.allow_private, ..Default::default() })?;
    let meter = Arc::new(Meter::new());
    let m2 = Arc::clone(&meter);
    let opts = DownloadOptions {
        connections: a.connections,
        expected_sha256: a.sha256,
        overwrite: a.overwrite,
        progress: Some(Arc::new(move |p| m2.show("downloading", p.downloaded, p.total))),
        ..Default::default()
    };
    let probe = dl.probe(&a.url, &opts).await?;
    let dest = resolve_output(a.output, &probe.suggested_filename);
    let out = dl.download(&a.url, &dest, &opts, cancel).await?;
    meter.finish();
    println!(
        "{} ({}, {} connection(s){})",
        out.path.display(),
        human(out.bytes),
        out.connections_used,
        if out.resumed { ", resumed" } else { "" }
    );
    Ok(())
}

fn resolve_output(output: Option<PathBuf>, suggested: &str) -> PathBuf {
    match output {
        Some(p) if p.is_dir() => p.join(suggested),
        Some(p) => p,
        None => PathBuf::from(suggested),
    }
}

struct Built {
    engine: MediaEngine,
    cookies: Option<Arc<CookieFile>>,
}

fn build(t: &ToolArgs) -> Result<Built, CliError> {
    let dl =
        Arc::new(Downloader::new(DownloaderConfig { allow_private_hosts: t.allow_private, ..Default::default() })?);
    let tools = Arc::new(Tools::new(FfmpegConfig {
        ffmpeg: t.ffmpeg.clone(),
        ffprobe: t.ffprobe.clone(),
        ..Default::default()
    }));
    let ytdlp = match &t.ytdlp {
        Some(path) => {
            let mut cfg = BridgeConfig::new(path);
            cfg.expected_sha256.clone_from(&t.ytdlp_sha256);
            Some(Arc::new(YtDlp::new(cfg).map_err(MediaError::from)?))
        }
        None => None,
    };
    let mut engine = MediaEngine::new(dl, tools, ytdlp);
    for a in nova_site_adapters::default_adapters() {
        engine.register_adapter(a);
    }
    // The cookie file is copied into a private temp file that is deleted on exit.
    let cookies = match &t.cookies {
        Some(p) => {
            let text =
                std::fs::read_to_string(p).map_err(|e| CliError::new("io", format!("cannot read cookies: {e}"), 1))?;
            Some(Arc::new(CookieFile::create(&text).map_err(MediaError::from)?))
        }
        None => None,
    };
    Ok(Built { engine, cookies })
}

async fn inspect(url: &str, t: &ToolArgs, json: bool, cancel: &CancellationToken) -> Result<(), CliError> {
    let b = build(t)?;
    let info = b.engine.inspect(url, &InspectOptions { cookies: b.cookies.clone(), playlist: true }, cancel).await?;
    if json {
        println!("{}", serde_json_pretty(&info));
        return Ok(());
    }
    println!("{}  [{}]", info.title, info.adapter_id);
    for (i, item) in info.items.iter().enumerate() {
        if info.items.len() > 1 {
            println!("\n#{} {}", i + 1, item.title);
        }
        for o in &item.options {
            let size = o.est_size.map_or(String::new(), |s| format!("  ~{}", human(s)));
            let mux = if o.needs_mux { "  (audio+video combined)" } else { "" };
            println!("  {:<22} {:<5} {}{size}{mux}", o.label, o.container, o.video_codec.as_deref().unwrap_or(""));
        }
    }
    Ok(())
}

fn serde_json_pretty(info: &MediaInfo) -> String {
    serde_json::to_string_pretty(info).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

#[allow(clippy::too_many_arguments)]
async fn media_get(
    url: &str,
    t: &ToolArgs,
    output: Option<PathBuf>,
    choice: QualityChoice,
    all: bool,
    allow_reencode: bool,
    overwrite: bool,
    no_deep_check: bool,
    cancel: &CancellationToken,
) -> Result<(), CliError> {
    let b = build(t)?;
    let info = b.engine.inspect(url, &InspectOptions { cookies: b.cookies.clone(), playlist: all }, cancel).await?;
    let items: Vec<&MediaItem> = if all { info.items.iter().collect() } else { info.items.iter().take(1).collect() };
    let multi = items.len() > 1;
    let mut failures = 0;
    for (n, item) in items.iter().enumerate() {
        let result = download_item(
            &b,
            item,
            n,
            multi,
            output.as_deref(),
            choice,
            allow_reencode,
            overwrite,
            no_deep_check,
            cancel,
        )
        .await;
        match result {
            Ok(()) => {}
            // One bad playlist entry must not stop the rest.
            Err(e) if multi && e.exit != 130 => {
                failures += 1;
                eprintln!("item {} failed [{}]: {}", n + 1, e.code, e.message);
            }
            Err(e) => return Err(e),
        }
    }
    if failures > 0 {
        return Err(CliError::new("partial_failure", format!("{failures} of {} items failed", items.len()), 2));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn download_item(
    b: &Built,
    item: &MediaItem,
    n: usize,
    multi: bool,
    output: Option<&Path>,
    choice: QualityChoice,
    allow_reencode: bool,
    overwrite: bool,
    no_deep_check: bool,
    cancel: &CancellationToken,
) -> Result<(), CliError> {
    let option = select_option(&item.options, choice)?;
    let mut plan = option.plan.clone();
    plan.mux.allow_reencode = allow_reencode;
    let name = format!("{}.{}", sanitize(&item.title, n, multi), plan.output_ext);
    let dest = match output {
        Some(p) if p.is_dir() => p.join(&name),
        Some(p) if !multi => p.to_path_buf(),
        Some(p) => p.join(&name),
        None => PathBuf::from(&name),
    };
    let meter = Arc::new(Meter::new());
    let m2 = Arc::clone(&meter);
    let cb: JobEventFn = Arc::new(move |ev| match ev {
        JobEvent::Stream { index, downloaded, total } => m2.show(&format!("stream {}", index + 1), downloaded, total),
        JobEvent::Segments { index, done, total } => {
            m2.show(&format!("stream {} segments", index + 1), done as u64, Some(total as u64))
        }
        JobEvent::Stage(s) => {
            if matches!(s, Stage::Muxing | Stage::Validating | Stage::Publishing) {
                m2.note(&format!("{s:?}..."));
            }
        }
    });
    let settings = JobSettings { deep_decode: !no_deep_check, overwrite, ..Default::default() };
    let out = b.engine.job(settings).run(&plan, &dest, Some(cb), cancel).await;
    meter.finish();
    let out = out?;
    let verified = out.report.as_ref().map_or("image checked".to_string(), |r| {
        format!(
            "validated: {} {}{}",
            r.video_codec.as_deref().unwrap_or("-"),
            r.audio_codec.as_deref().unwrap_or("-"),
            if r.decoded_fully { ", fully decoded" } else { "" }
        )
    });
    println!("{} ({}, {verified})", out.path.display(), human(out.bytes));
    Ok(())
}

fn sanitize(title: &str, n: usize, multi: bool) -> String {
    let base = nova_download_core::sanitize_filename(title);
    if multi { format!("{:03}-{base}", n + 1) } else { base }
}

async fn doctor(t: &ToolArgs, cancel: &CancellationToken) -> Result<(), CliError> {
    let b = build(t)?;
    match b.engine.tools().check(cancel).await {
        Ok(v) => println!("ffmpeg:  {v}"),
        Err(e) => println!("ffmpeg:  MISSING ({e})"),
    }
    match &t.ytdlp {
        Some(p) => match YtDlp::new(BridgeConfig::new(p)) {
            Ok(y) => println!("yt-dlp:  {}", y.version(cancel).await.unwrap_or_else(|e| format!("error ({e})"))),
            Err(e) => println!("yt-dlp:  {e}"),
        },
        None => println!("yt-dlp:  not configured (set --ytdlp or NOVA_YTDLP)"),
    }
    for (id, version, status) in b.engine.registry().list() {
        println!("adapter: {id} v{version} {status:?}");
    }
    Ok(())
}
