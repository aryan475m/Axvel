//! `axvel` — thin local CLI client for `axveld` (with `--ephemeral` in-process daemon mode).

mod cli;

use clap::Parser;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let parsed = cli::Cli::parse();
    cli::run(parsed).await
}
