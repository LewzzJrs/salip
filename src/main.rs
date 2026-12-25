use std::io::{self, IsTerminal};
use std::time::Duration;

use anyhow::Result;
use clap::Parser;
use salip::cli::{Cli, Command, ProxyArgs, ReplayArgs, RunArgs};
use salip::plan::{HoldRule, Plan};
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
        Command::Replay(args) => replay(args).await,
    }
}

async fn run(args: RunArgs) -> Result<()> {
    let hold = match args.seed {
        Some(seed) => {
            tracing::info!("holding responses chosen by seed {seed}");
            HoldRule::Seed(seed)
        }
        None => {
            tracing::info!("no seed given, responses are released in arrival order");
            HoldRule::Nothing
        }
    };
    start_proxy(args.proxy, hold).await
}

async fn replay(args: ReplayArgs) -> Result<()> {
    let plan = Plan::load(&args.plan)?;
    tracing::info!("holding responses listed in plan {}", args.plan.display());
    start_proxy(args.proxy, HoldRule::Plan(plan)).await
}

async fn start_proxy(args: ProxyArgs, hold: HoldRule) -> Result<()> {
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
        hold,
    };
    proxy::serve(listener, config).await
}
