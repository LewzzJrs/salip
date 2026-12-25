use std::io::{self, IsTerminal};
use std::time::Duration;

use anyhow::Result;
use clap::Parser;
use salip::cli::{Cli, Command, RunArgs};
use salip::proxy::{self, ProxyConfig};
use salip::scheduler::Timing;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_ansi(io::stderr().is_terminal())
        .with_target(false)
        .init();

    match Cli::parse().command {
        Command::Run(args) => run(args).await,
    }
}

async fn run(args: RunArgs) -> Result<()> {
    let listener = proxy::bind(args.port).await?;
    let address = listener.local_addr()?;
    tracing::info!(
        "listening on http://{address}, forwarding to {}",
        args.target
    );

    let config = ProxyConfig {
        target: args.target,
        path_prefix: args.path,
        timing: Timing {
            window: Duration::from_millis(args.window),
            max_wait: Duration::from_millis(args.max_wait),
            gap: Duration::from_millis(args.gap),
        },
        hold: |_| false,
    };
    proxy::serve(listener, config).await
}
