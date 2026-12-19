//! `nova` — command-line front end for the Nova download core and media engine.

mod cli;
mod progress;
mod run;

use clap::Parser;

#[tokio::main]
async fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()))
        .with_writer(std::io::stderr)
        .init();
    nova_download_core::init_tls();
    let args = cli::Cli::parse();
    match run::dispatch(args).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error [{}]: {}", e.code, e.message);
            std::process::ExitCode::from(e.exit)
        }
    }
}
