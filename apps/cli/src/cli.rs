use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "nova", version, about = "Nova download manager")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Download a file over HTTP(S) with segments and resume.
    Get(GetArgs),
    /// Inspect and download online media (video, audio, HLS, DASH, supported sites).
    Media {
        #[command(subcommand)]
        action: MediaAction,
    },
}

#[derive(Args)]
pub struct GetArgs {
    pub url: String,
    /// Output file or directory (default: current directory).
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    #[arg(short, long, default_value_t = 4)]
    pub connections: usize,
    /// Expected SHA-256 from a trustworthy source.
    #[arg(long)]
    pub sha256: Option<String>,
    #[arg(long)]
    pub overwrite: bool,
    /// Allow loopback/private-network destinations (disabled by default).
    #[arg(long)]
    pub allow_private: bool,
}

#[derive(Args, Clone)]
pub struct ToolArgs {
    /// Path to yt-dlp (needed for Instagram, TikTok and other sites).
    #[arg(long, env = "NOVA_YTDLP")]
    pub ytdlp: Option<PathBuf>,
    /// Pin yt-dlp to this SHA-256 (refuses to run on mismatch).
    #[arg(long, env = "NOVA_YTDLP_SHA256")]
    pub ytdlp_sha256: Option<String>,
    #[arg(long, env = "NOVA_FFMPEG", default_value = "ffmpeg")]
    pub ffmpeg: PathBuf,
    #[arg(long, env = "NOVA_FFPROBE", default_value = "ffprobe")]
    pub ffprobe: PathBuf,
    /// Netscape cookie file for content your own account may access.
    /// Cookies are only used when you pass this flag.
    #[arg(long)]
    pub cookies: Option<PathBuf>,
    #[arg(long)]
    pub allow_private: bool,
}

#[derive(Copy, Clone, ValueEnum)]
pub enum Quality {
    Best,
    Smallest,
    Audio,
}

#[derive(Subcommand)]
pub enum MediaAction {
    /// List the qualities the source really offers.
    Inspect {
        url: String,
        #[command(flatten)]
        tools: ToolArgs,
        /// Machine-readable output.
        #[arg(long)]
        json: bool,
    },
    /// Download, combine and validate media.
    Get {
        url: String,
        #[command(flatten)]
        tools: ToolArgs,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(short, long, value_enum, default_value = "best")]
        quality: Quality,
        /// Highest acceptable height, e.g. 720.
        #[arg(long)]
        max_height: Option<u32>,
        /// Exact height; fails if the source does not offer it.
        #[arg(long, conflicts_with = "max_height")]
        height: Option<u32>,
        /// Download every item of a playlist/carousel.
        #[arg(long)]
        all: bool,
        /// Allow re-encoding when stream copy is impossible.
        #[arg(long)]
        allow_reencode: bool,
        #[arg(long)]
        overwrite: bool,
        /// Skip the full-decode check (faster, weaker validation).
        #[arg(long)]
        no_deep_check: bool,
    },
    /// Show tool versions and adapter health.
    Doctor {
        #[command(flatten)]
        tools: ToolArgs,
    },
}
