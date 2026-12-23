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
    fn run_uses_default_port() {
        let cli = Cli::try_parse_from(["salip", "run", "--target", "http://localhost:3000"])
            .expect("arguments should parse");

        let Command::Run(args) = cli.command;
        assert_eq!(args.port, 4141);
        assert_eq!(args.target.as_str(), "http://localhost:3000/");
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
