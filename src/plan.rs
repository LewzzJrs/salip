use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result, ensure};
use axum::http::{Method, Uri};
use serde::{Deserialize, Serialize};

const PLAN_VERSION: u32 = 1;

#[derive(Default)]
pub struct RequestCounter {
    counts: Mutex<HashMap<String, usize>>,
}

#[derive(Clone)]
pub enum HoldRule {
    Nothing,
    Seed(u64),
    Plan(Plan),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    version: u32,
    pub hold: BTreeSet<String>,
}

impl RequestCounter {
    pub fn identify(&self, method: &Method, uri: &Uri) -> String {
        let path_and_query = uri
            .path_and_query()
            .map_or(uri.path(), |value| value.as_str());
        let request = format!("{method} {path_and_query}");

        let mut counts = self
            .counts
            .lock()
            .expect("counter lock should not be poisoned");
        let count = counts.entry(request.clone()).or_default();
        *count += 1;
        format!("{request} #{count}")
    }
}

impl HoldRule {
    pub fn should_hold(&self, identity: &str) -> bool {
        match self {
            Self::Nothing => false,
            Self::Seed(seed) => seed_holds(*seed, identity),
            Self::Plan(plan) => plan.hold.contains(identity),
        }
    }
}

impl Plan {
    pub fn new(hold: BTreeSet<String>) -> Self {
        Self {
            version: PLAN_VERSION,
            hold,
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        let content = fs::read_to_string(path)
            .with_context(|| format!("could not read plan {}", path.display()))?;
        let plan: Self = serde_json::from_str(&content)
            .with_context(|| format!("plan {} is not valid", path.display()))?;
        ensure!(
            plan.version == PLAN_VERSION,
            "plan {} has version {}, but only version {PLAN_VERSION} is supported",
            path.display(),
            plan.version
        );
        Ok(plan)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let content = serde_json::to_string_pretty(self).context("could not encode the plan")?;
        fs::write(path, content + "\n")
            .with_context(|| format!("could not write plan {}", path.display()))?;
        tracing::warn!(
            "plan {} contains request URLs with their query strings, check it for private data before sharing",
            path.display()
        );
        Ok(())
    }
}

fn seed_holds(seed: u64, identity: &str) -> bool {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&seed.to_le_bytes());
    hasher.update(identity.as_bytes());
    hasher.finalize().as_bytes()[0] & 1 == 1
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::path::PathBuf;
    use std::process;

    use super::*;

    struct TempFile(PathBuf);

    impl TempFile {
        fn new(name: &str) -> Self {
            Self(env::temp_dir().join(format!("salip-{}-{name}.json", process::id())))
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn identities() -> Vec<String> {
        (0..1000)
            .map(|number| format!("GET /api/search?q={number} #1"))
            .collect()
    }

    fn decisions(seed: u64, identities: &[String]) -> Vec<bool> {
        let rule = HoldRule::Seed(seed);
        identities
            .iter()
            .map(|identity| rule.should_hold(identity))
            .collect()
    }

    fn load_error(name: &str, content: &str) -> String {
        let file = TempFile::new(name);
        fs::write(&file.0, content).unwrap();
        format!("{:#}", Plan::load(&file.0).unwrap_err())
    }

    #[test]
    fn identity_counts_each_request_separately() {
        let counter = RequestCounter::default();
        let ban = Uri::from_static("/api/search?q=ban");
        let bandung = Uri::from_static("/api/search?q=bandung");

        let seen = [
            counter.identify(&Method::GET, &ban),
            counter.identify(&Method::GET, &bandung),
            counter.identify(&Method::GET, &ban),
            counter.identify(&Method::POST, &ban),
        ];

        assert_eq!(
            seen,
            [
                "GET /api/search?q=ban #1",
                "GET /api/search?q=bandung #1",
                "GET /api/search?q=ban #2",
                "POST /api/search?q=ban #1",
            ]
        );
    }

    #[test]
    fn identity_ignores_scheme_and_host() {
        let counter = RequestCounter::default();
        let uri = Uri::from_static("http://127.0.0.1:4141/api/search?q=ban");
        assert_eq!(
            counter.identify(&Method::GET, &uri),
            "GET /api/search?q=ban #1"
        );
    }

    #[test]
    fn same_seed_gives_same_decisions_in_any_order() {
        let forward = identities();
        let mut backward = forward.clone();
        backward.reverse();

        let mut backward_decisions = decisions(42, &backward);
        backward_decisions.reverse();

        assert_eq!(decisions(42, &forward), decisions(42, &forward));
        assert_eq!(decisions(42, &forward), backward_decisions);
    }

    #[test]
    fn seed_decisions_never_change_between_versions() {
        let held: Vec<u64> = (1..=16)
            .filter(|seed| HoldRule::Seed(*seed).should_hold("GET /api/search?q=ban #1"))
            .collect();
        assert_eq!(held, [4, 5, 14]);
    }

    #[test]
    fn different_seeds_give_different_decisions() {
        assert_ne!(decisions(1, &identities()), decisions(2, &identities()));
    }

    #[test]
    fn seed_holds_about_half_of_the_requests() {
        for seed in 1..=20 {
            let held = decisions(seed, &identities())
                .into_iter()
                .filter(|hold| *hold)
                .count();
            assert!((400..=600).contains(&held), "seed {seed} held {held}");
        }
    }

    #[test]
    fn about_half_of_the_seeds_hold_a_request() {
        let held = (1..=1000)
            .filter(|seed| HoldRule::Seed(*seed).should_hold("GET /api/search?q=ban #1"))
            .count();
        assert!((400..=600).contains(&held), "{held} seeds held the request");
    }

    #[test]
    fn plan_holds_only_listed_requests() {
        let rule = HoldRule::Plan(Plan::new(BTreeSet::from([
            "GET /api/search?q=ban #1".to_string()
        ])));
        assert!(rule.should_hold("GET /api/search?q=ban #1"));
        assert!(!rule.should_hold("GET /api/search?q=ban #2"));
        assert!(!rule.should_hold("GET /api/search?q=bandung #1"));
    }

    #[test]
    fn plan_survives_save_and_load() {
        let file = TempFile::new("round-trip");
        let plan = Plan::new(BTreeSet::from(["GET /api/search?q=ban #1".to_string()]));

        plan.save(&file.0).unwrap();

        let content: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&file.0).unwrap()).unwrap();
        assert_eq!(
            content,
            serde_json::json!({ "version": 1, "hold": ["GET /api/search?q=ban #1"] })
        );
        assert_eq!(Plan::load(&file.0).unwrap(), plan);
    }

    #[test]
    fn unsupported_plan_version_is_rejected() {
        let error = load_error("version", r#"{ "version": 2, "hold": [] }"#);
        assert!(error.contains("has version 2, but only version 1 is supported"));
    }

    #[test]
    fn invalid_plan_is_rejected() {
        let error = load_error("invalid", r#"{ "version": 1 }"#);
        assert!(error.contains("is not valid"));
        assert!(error.contains("missing field `hold`"));
    }
}
