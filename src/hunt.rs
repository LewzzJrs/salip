use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::plan::{HoldRule, Plan};
use crate::proxy::{self, ProxyConfig};

pub struct HuntConfig {
    pub proxy: ProxyConfig,
    pub port: u16,
    pub seeds: u64,
    pub program: OsString,
    pub arguments: Vec<OsString>,
}

#[derive(Debug, PartialEq)]
pub struct Bug {
    pub seed: u64,
    pub plan: Plan,
}

struct Attempt {
    failed: bool,
    held: BTreeSet<String>,
}

pub async fn hunt(config: &HuntConfig) -> Result<Option<Bug>> {
    search(config.seeds, async |hold| run_attempt(config, hold).await).await
}

async fn search(
    seeds: u64,
    mut attempt: impl AsyncFnMut(HoldRule) -> Result<Attempt>,
) -> Result<Option<Bug>> {
    if attempt(HoldRule::Nothing).await?.failed {
        bail!(
            "the command failed while salip held nothing, so the failure is not caused by response order"
        );
    }
    println!("no holds: passed");

    for seed in 1..=seeds {
        let result = attempt(HoldRule::Seed(seed)).await?;
        if !result.failed {
            println!("seed {seed}: passed");
            continue;
        }

        let plan = Plan::new(result.held);
        if plan.hold.is_empty() || !attempt(HoldRule::Plan(plan.clone())).await?.failed {
            println!("seed {seed}: flaky, the failure did not repeat");
            continue;
        }

        println!("seed {seed}: failed twice, held {}", plan.hold.len());
        let plan = shrink(plan, &mut attempt).await?;
        return Ok(Some(Bug { seed, plan }));
    }

    Ok(None)
}

async fn shrink(
    mut plan: Plan,
    attempt: &mut impl AsyncFnMut(HoldRule) -> Result<Attempt>,
) -> Result<Plan> {
    loop {
        let mut removed_any = false;

        for identity in plan.hold.clone() {
            if plan.hold.len() == 1 {
                return Ok(plan);
            }

            let mut smaller = plan.clone();
            smaller.hold.remove(&identity);
            if attempt(HoldRule::Plan(smaller.clone())).await?.failed {
                println!("shrink: removed {identity}");
                plan = smaller;
                removed_any = true;
            } else {
                println!("shrink: kept {identity}");
            }
        }

        if !removed_any {
            return Ok(plan);
        }
    }
}

async fn run_attempt(config: &HuntConfig, hold: HoldRule) -> Result<Attempt> {
    let is_baseline = matches!(hold, HoldRule::Nothing);
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let listener = proxy::bind(config.port).await?;
    let url = format!("http://{}", listener.local_addr()?);
    let server = proxy::serve(
        listener,
        ProxyConfig {
            hold,
            request_log: Some(sender),
            ..config.proxy.clone()
        },
    );

    let mut command = Command::new(resolve_program(&config.program));
    command
        .args(&config.arguments)
        .env("SALIP_URL", url)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if !is_baseline {
        command.stdout(Stdio::null()).stderr(Stdio::null());
    }

    let status = tokio::select! {
        status = command.status() => status
            .with_context(|| format!("could not run {}", config.program.display()))?,
        result = server => {
            result?;
            bail!("the proxy stopped before the command finished");
        }
    };

    if is_baseline && receiver.is_empty() {
        tracing::warn!(
            "the command sent no request to salip with a path starting with {}, check that it uses SALIP_URL",
            config.proxy.path_prefix
        );
    }

    let mut held = BTreeSet::new();
    while let Ok(request) = receiver.try_recv() {
        if request.hold {
            held.insert(request.identity);
        }
    }
    Ok(Attempt {
        failed: !status.success(),
        held,
    })
}

#[cfg(windows)]
fn resolve_program(program: &OsStr) -> PathBuf {
    use std::env;
    use std::path::{self, Path};

    let has_directory = Path::new(program).components().count() > 1;
    let directories: Vec<PathBuf> = if has_directory {
        vec![PathBuf::new()]
    } else {
        env::var_os("PATH")
            .map(|value| env::split_paths(&value).collect())
            .unwrap_or_default()
    };

    for directory in directories {
        for extension in ["", ".com", ".exe", ".bat", ".cmd"] {
            let mut name = program.to_os_string();
            name.push(extension);
            let candidate = directory.join(name);
            let is_runnable = candidate.extension().is_some_and(|extension| {
                ["com", "exe", "bat", "cmd"]
                    .iter()
                    .any(|known| extension.eq_ignore_ascii_case(known))
            });
            if is_runnable && candidate.is_file() {
                return path::absolute(&candidate).unwrap_or(candidate);
            }
        }
    }

    PathBuf::from(program)
}

#[cfg(not(windows))]
fn resolve_program(program: &OsStr) -> PathBuf {
    PathBuf::from(program)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUESTS: [&str; 6] = ["a #1", "b #1", "c #1", "d #1", "e #1", "f #1"];

    fn attempt_with(hold: &HoldRule, fails: impl Fn(&BTreeSet<String>) -> bool) -> Attempt {
        let held = REQUESTS
            .iter()
            .filter(|identity| hold.should_hold(identity))
            .map(ToString::to_string)
            .collect();
        Attempt {
            failed: fails(&held),
            held,
        }
    }

    fn plan_of(identities: &[&str]) -> Plan {
        Plan::new(identities.iter().map(ToString::to_string).collect())
    }

    #[tokio::test]
    async fn shrinks_to_the_single_cause() {
        let bug = search(50, async |hold| {
            Ok(attempt_with(&hold, |held| held.contains("c #1")))
        })
        .await
        .unwrap()
        .expect("bug should be found");

        assert_eq!(bug.plan, plan_of(&["c #1"]));
    }

    #[tokio::test]
    async fn keeps_every_hold_the_bug_needs() {
        let bug = search(50, async |hold| {
            Ok(attempt_with(&hold, |held| {
                held.contains("b #1") && held.contains("e #1")
            }))
        })
        .await
        .unwrap()
        .expect("bug should be found");

        assert_eq!(bug.plan, plan_of(&["b #1", "e #1"]));
    }

    #[tokio::test]
    async fn repeats_shrinking_until_nothing_can_be_removed() {
        let full = plan_of(&["a #1", "b #1", "c #1"]);
        let mut attempt = async |hold: HoldRule| {
            Ok(attempt_with(&hold, |held| {
                held.contains("c #1") && (held.contains("a #1") == held.contains("b #1"))
                    || held.contains("a #1") && held.contains("c #1")
            }))
        };

        let plan = shrink(full, &mut attempt).await.unwrap();

        assert_eq!(plan, plan_of(&["c #1"]));
    }

    #[tokio::test]
    async fn stops_when_the_command_fails_without_holds() {
        let mut attempts = 0;
        let error = search(50, async |hold| {
            attempts += 1;
            Ok(attempt_with(&hold, |_| true))
        })
        .await
        .unwrap_err();

        assert!(error.to_string().contains("salip held nothing"));
        assert_eq!(attempts, 1);
    }

    #[tokio::test]
    async fn skips_a_flaky_failure_and_continues() {
        let mut seeds = Vec::new();
        let mut failed_once = false;
        let result = search(5, async |hold| {
            if let HoldRule::Seed(seed) = hold {
                seeds.push(seed);
            }
            let fails_now = !failed_once && matches!(hold, HoldRule::Seed(2));
            failed_once |= fails_now;
            Ok(attempt_with(&hold, |_| fails_now))
        })
        .await
        .unwrap();

        assert_eq!(result, None);
        assert_eq!(seeds, [1, 2, 3, 4, 5]);
    }

    #[tokio::test]
    async fn failure_without_any_held_request_is_flaky() {
        let result = search(3, async |hold| {
            Ok(Attempt {
                failed: matches!(hold, HoldRule::Seed(_)),
                held: BTreeSet::new(),
            })
        })
        .await
        .unwrap();

        assert_eq!(result, None);
    }

    #[tokio::test]
    async fn attempt_error_stops_the_search() {
        let error = search(50, async |_| bail!("could not run command"))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "could not run command");
    }
}
