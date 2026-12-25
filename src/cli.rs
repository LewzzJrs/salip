use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use reqwest::Url;

#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    #[command(about = "Start the proxy and hold responses chosen by a seed")]
    Run(RunArgs),
    #[command(about = "Start the proxy and hold the responses listed in a plan")]
    Replay(ReplayArgs),
}

#[derive(Debug, Args)]
pub struct RunArgs {
    #[command(flatten)]
    pub proxy: ProxyArgs,

    #[arg(
        long,
        help = "Seed that decides which responses are held, nothing is held without it"
    )]
    pub seed: Option<u64>,
}

#[derive(Debug, Args)]
pub struct ReplayArgs {
    #[command(flatten)]
    pub proxy: ProxyArgs,

    #[arg(
        long,
        value_name = "FILE",
        help = "Plan file that lists the held requests"
    )]
    pub plan: PathBuf,
}

#[derive(Debug, Args)]
pub struct ProxyArgs {
    #[arg(
        long,
        value_name = "URL",
        value_parser = parse_target,
        help = "Server that receives the forwarded requests, for example http://localhost:3000"
    )]
    pub target: Url,

    #[arg(long, default_value_t = 4141, help = "Local port the proxy listens on")]
    pub port: u16,

    #[arg(
        long,
        value_name = "PREFIX",
        default_value = "/api",
        value_parser = parse_path,
        help = "Only requests whose path starts with this prefix are scheduled"
    )]
    pub path: String,

    #[arg(
        long,
        value_name = "MS",
        default_value_t = 400,
        help = "Close a batch after this many milliseconds without a new request"
    )]
    pub window: u64,

    #[arg(
        long,
        value_name = "MS",
        default_value_t = 5000,
        help = "Longest time in milliseconds a batch stays open, and then waits for responses"
    )]
    pub max_wait: u64,

    #[arg(
        long,
        value_name = "MS",
        default_value_t = 30,
        help = "Delay in milliseconds between released responses"
    )]
    pub gap: u64,
}

fn parse_path(value: &str) -> Result<String, String> {
    if value.starts_with('/') {
        Ok(value.to_string())
    } else {
        Err("path must start with /".to_string())
    }
}

fn parse_target(value: &str) -> Result<Url, String> {
    if !value.starts_with("http://") && !value.starts_with("https://") {
        return Err("target must start with http:// or https://".to_string());
    }

    let target = Url::parse(value).map_err(|error| error.to_string())?;

    if target.path() != "/" || target.query().is_some() || target.fragment().is_some() {
        return Err("target must not include a path, query, or fragment".to_string());
    }

    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Command {
        Cli::try_parse_from([&["salip"], arguments].concat())
            .expect("arguments should parse")
            .command
    }

    #[test]
    fn run_uses_defaults() {
        let Command::Run(args) = parse(&["run", "--target", "http://localhost:3000"]) else {
            panic!("expected the run command");
        };
        let proxy = args.proxy;
        assert_eq!(args.seed, None);
        assert_eq!(proxy.port, 4141);
        assert_eq!(proxy.target.as_str(), "http://localhost:3000/");
        assert_eq!(proxy.path, "/api");
        assert_eq!((proxy.window, proxy.max_wait, proxy.gap), (400, 5000, 30));
    }

    #[test]
    fn run_accepts_port_and_seed() {
        let Command::Run(args) = parse(&[
            "run",
            "--target",
            "https://example.com",
            "--port",
            "5000",
            "--seed",
            "42",
        ]) else {
            panic!("expected the run command");
        };
        assert_eq!(args.proxy.port, 5000);
        assert_eq!(args.seed, Some(42));
    }

    #[test]
    fn replay_reads_plan_path() {
        let Command::Replay(args) = parse(&[
            "replay",
            "--target",
            "http://localhost:3000",
            "--plan",
            "bug.json",
        ]) else {
            panic!("expected the replay command");
        };
        assert_eq!(args.plan, PathBuf::from("bug.json"));
    }

    #[test]
    fn replay_requires_a_plan() {
        let result = Cli::try_parse_from(["salip", "replay", "--target", "http://localhost:3000"]);
        assert!(result.is_err());
    }

    #[test]
    fn path_without_leading_slash_is_rejected() {
        assert_eq!(parse_path("api").unwrap_err(), "path must start with /");
    }

    #[test]
    fn target_without_scheme_is_rejected() {
        let error = parse_target("localhost:3000").unwrap_err();
        assert_eq!(error, "target must start with http:// or https://");
    }

    #[test]
    fn target_with_path_or_query_is_rejected() {
        for value in ["http://localhost:3000/api", "http://localhost:3000?a=1"] {
            let error = parse_target(value).unwrap_err();
            assert_eq!(error, "target must not include a path, query, or fragment");
        }
    }
}
