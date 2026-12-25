use std::ffi::OsString;
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};
use reqwest::Url;

const DEFAULT_PORT: u16 = 4141;
const DEFAULT_WINDOW: u64 = 400;
const DEFAULT_MAX_WAIT: u64 = 5000;
const DEFAULT_GAP: u64 = 30;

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
    #[command(about = "Run a test command with many seeds and save the smallest failing plan")]
    Hunt(HuntArgs),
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
pub struct HuntArgs {
    #[command(flatten)]
    pub proxy: ProxyArgs,

    #[arg(
        long,
        default_value_t = 50,
        value_parser = clap::value_parser!(u64).range(1..),
        help = "Number of seeds to try, starting from 1"
    )]
    pub seeds: u64,

    #[arg(
        long,
        value_name = "FILE",
        default_value = "bug.json",
        help = "File that receives the smallest failing plan"
    )]
    pub out: PathBuf,

    #[arg(
        last = true,
        required = true,
        value_name = "COMMAND",
        help = "Test command, it receives the proxy address in SALIP_URL"
    )]
    pub command: Vec<OsString>,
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

    #[arg(long, default_value_t = DEFAULT_PORT, help = "Local port the proxy listens on")]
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
        default_value_t = DEFAULT_WINDOW,
        help = "Close a batch after this many milliseconds without a new request"
    )]
    pub window: u64,

    #[arg(
        long,
        value_name = "MS",
        default_value_t = DEFAULT_MAX_WAIT,
        help = "Longest time in milliseconds a batch stays open, and then waits for responses"
    )]
    pub max_wait: u64,

    #[arg(
        long,
        value_name = "MS",
        default_value_t = DEFAULT_GAP,
        help = "Delay in milliseconds between released responses"
    )]
    pub gap: u64,
}

impl ProxyArgs {
    pub fn replay_command(&self, plan: &Path) -> String {
        let mut command = format!(
            "salip replay --target {} --path {} --plan {}",
            self.target,
            quote(&self.path),
            quote(&plan.display().to_string())
        );
        for (option, value, default) in [
            ("--port", u64::from(self.port), u64::from(DEFAULT_PORT)),
            ("--window", self.window, DEFAULT_WINDOW),
            ("--max-wait", self.max_wait, DEFAULT_MAX_WAIT),
            ("--gap", self.gap, DEFAULT_GAP),
        ] {
            if value != default {
                command.push_str(&format!(" {option} {value}"));
            }
        }
        command
    }
}

fn quote(value: &str) -> String {
    if value.contains(char::is_whitespace) {
        format!("\"{value}\"")
    } else {
        value.to_string()
    }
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
    fn hunt_reads_command_after_separator() {
        let Command::Hunt(args) = parse(&[
            "hunt",
            "--target",
            "http://localhost:3000",
            "--",
            "npx",
            "playwright",
            "test",
            "--retries=0",
        ]) else {
            panic!("expected the hunt command");
        };
        assert_eq!(args.seeds, 50);
        assert_eq!(args.out, PathBuf::from("bug.json"));
        assert_eq!(args.command, ["npx", "playwright", "test", "--retries=0"]);
    }

    #[test]
    fn hunt_requires_a_command_and_a_seed() {
        let base = ["salip", "hunt", "--target", "http://localhost:3000"];
        let without_seeds = [&base[..], &["--seeds", "0", "--", "npx"]].concat();
        assert!(Cli::try_parse_from(base).is_err());
        assert!(Cli::try_parse_from(without_seeds).is_err());
    }

    #[test]
    fn replay_command_includes_only_changed_options() {
        let replay_command = |extra: &[&str]| {
            let base = ["run", "--target", "http://localhost:3000"];
            let Command::Run(args) = parse(&[&base[..], extra].concat()) else {
                panic!("expected the run command");
            };
            args.proxy.replay_command(Path::new("my plans/bug.json"))
        };
        let expected =
            "salip replay --target http://localhost:3000/ --path /api --plan \"my plans/bug.json\"";

        assert_eq!(replay_command(&[]), expected);
        assert_eq!(
            replay_command(&["--window", "800", "--gap", "5"]),
            format!("{expected} --window 800 --gap 5")
        );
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
