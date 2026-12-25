use std::io::{self, IsTerminal};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use salip::cli::{Cli, Command, HuntArgs, ProxyArgs, ReplayArgs, RunArgs};
use salip::hunt::{HuntConfig, hunt};
use salip::plan::{HoldRule, Plan};
use salip::proxy::{self, ProxyConfig};
use salip::scheduler::Timing;
use tracing::Level;

const BUG_FOUND: u8 = 1;
const ERROR: u8 = 2;

#[tokio::main]
async fn main() -> ExitCode {
    let command = Cli::parse().command;
    let level = match command {
        Command::Hunt(_) => Level::WARN,
        _ => Level::INFO,
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_writer(io::stderr)
        .with_ansi(io::stderr().is_terminal())
        .with_target(false)
        .init();

    let result = match command {
        Command::Run(args) => run(args).await,
        Command::Replay(args) => replay(args).await,
        Command::Hunt(args) => find_bug(args).await,
    };
    result.unwrap_or_else(|error| {
        eprintln!("Error: {error:?}");
        ExitCode::from(ERROR)
    })
}

async fn run(args: RunArgs) -> Result<ExitCode> {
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

async fn replay(args: ReplayArgs) -> Result<ExitCode> {
    let plan = Plan::load(&args.plan)?;
    tracing::info!("holding responses listed in plan {}", args.plan.display());
    start_proxy(args.proxy, HoldRule::Plan(plan)).await
}

async fn find_bug(args: HuntArgs) -> Result<ExitCode> {
    let replay_command = args.proxy.replay_command(&args.out);
    let mut command = args.command.into_iter();
    let config = HuntConfig {
        port: args.proxy.port,
        proxy: proxy_config(args.proxy, HoldRule::Nothing),
        seeds: args.seeds,
        program: command.next().context("the test command is missing")?,
        arguments: command.collect(),
    };

    let Some(bug) = hunt(&config).await? else {
        println!("no bug found with {} seeds", args.seeds);
        return Ok(ExitCode::SUCCESS);
    };

    println!("\nbug found with seed {}, caused by holding:", bug.seed);
    for identity in &bug.plan.hold {
        println!("  {identity}");
    }
    bug.plan.save(&args.out)?;
    println!("plan saved to {}", args.out.display());
    println!("replay it with:\n  {replay_command}");
    Ok(ExitCode::from(BUG_FOUND))
}

async fn start_proxy(args: ProxyArgs, hold: HoldRule) -> Result<ExitCode> {
    let listener = proxy::bind(args.port).await?;
    let address = listener.local_addr()?;
    tracing::info!(
        "listening on http://{address}, forwarding to {}",
        args.target
    );
    proxy::serve(listener, proxy_config(args, hold)).await?;
    Ok(ExitCode::SUCCESS)
}

fn proxy_config(args: ProxyArgs, hold: HoldRule) -> ProxyConfig {
    ProxyConfig {
        target: args.target,
        path_prefix: args.path,
        timing: Timing {
            window: Duration::from_millis(args.window),
            max_wait: Duration::from_millis(args.max_wait),
            gap: Duration::from_millis(args.gap),
        },
        hold,
        held_requests: None,
    }
}
