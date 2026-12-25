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
    #[command(about = "Start the proxy and forward requests to the target")]
    Run(RunArgs),
}

#[derive(Debug, Args)]
pub struct RunArgs {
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

    #[test]
    fn run_uses_defaults() {
        let cli = Cli::try_parse_from(["salip", "run", "--target", "http://localhost:3000"])
            .expect("arguments should parse");

        let Command::Run(args) = cli.command;
        assert_eq!(args.port, 4141);
        assert_eq!(args.target.as_str(), "http://localhost:3000/");
        assert_eq!(args.path, "/api");
        assert_eq!((args.window, args.max_wait, args.gap), (400, 5000, 30));
    }

    #[test]
    fn run_accepts_custom_port() {
        let cli = Cli::try_parse_from([
            "salip",
            "run",
            "--target",
            "https://example.com",
            "--port",
            "5000",
        ])
        .expect("arguments should parse");

        let Command::Run(args) = cli.command;
        assert_eq!(args.port, 5000);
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
