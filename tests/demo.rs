use std::env::{self, consts::EXE_SUFFIX};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

struct Server {
    child: Child,
    url: String,
    _output: Box<dyn BufRead>,
}

impl Server {
    fn start_demo() -> Self {
        let mut child = Command::new(example_path("demo"))
            .arg("0")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
        Self::wait_until_listening(child, output)
    }

    fn start_salip(arguments: &[&str], target: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_salip"))
            .args(arguments)
            .args(["--target", target, "--port", "0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.stderr.take().unwrap();
        Self::wait_until_listening(child, output)
    }

    fn wait_until_listening(child: Child, output: impl Read + 'static) -> Self {
        let mut output = BufReader::new(output);
        let mut line = String::new();
        loop {
            line.clear();
            let length = output.read_line(&mut line).unwrap();
            assert!(length > 0, "server stopped before listening");
            if let Some((_, rest)) = line.split_once("listening on ") {
                let url = rest.split([',', '\r', '\n']).next().unwrap().to_string();
                return Self {
                    child,
                    url,
                    _output: Box::new(output),
                };
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn example_path(name: &str) -> PathBuf {
    let test_binary = env::current_exe().unwrap();
    let profile_directory = test_binary.parent().and_then(Path::parent).unwrap();
    let path = profile_directory
        .join("examples")
        .join(format!("{name}{EXE_SUFFIX}"));
    assert!(path.exists(), "run cargo build --examples first");
    path
}

fn run_check(url: &str) -> (Option<i32>, String) {
    let output = Command::new(example_path("demo_check"))
        .env("SALIP_URL", url)
        .output()
        .unwrap();
    let message = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (output.status.code(), message)
}

fn check_with_plan(name: &str, content: &str) -> (Option<i32>, String) {
    let plan = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.json"));
    fs::write(&plan, content).unwrap();
    let demo = Server::start_demo();
    let salip = Server::start_salip(&["replay", "--plan", plan.to_str().unwrap()], &demo.url);
    run_check(&salip.url)
}

#[test]
fn check_passes_without_salip() {
    let demo = Server::start_demo();
    let (code, message) = run_check(&demo.url);
    assert_eq!(code, Some(0), "{message}");
}

#[test]
fn check_passes_without_holds() {
    let demo = Server::start_demo();
    let salip = Server::start_salip(&["run"], &demo.url);
    let (code, message) = run_check(&salip.url);
    assert_eq!(code, Some(0), "{message}");
}

#[test]
fn check_fails_when_older_search_is_held() {
    let (code, message) = check_with_plan(
        "held-ban",
        r#"{ "version": 1, "hold": ["GET /api/search?q=ban #1"] }"#,
    );
    assert_eq!(code, Some(1), "{message}");
    assert_eq!(
        message,
        "bug: typed \"bandung\" but the page shows results for \"ban\""
    );
}

#[test]
fn check_passes_when_both_searches_are_held() {
    let (code, message) = check_with_plan(
        "held-both",
        r#"{ "version": 1, "hold": ["GET /api/search?q=ban #1", "GET /api/search?q=bandung #1"] }"#,
    );
    assert_eq!(code, Some(0), "{message}");
}

#[test]
fn check_reports_unreachable_server_separately() {
    let demo = Server::start_demo();
    let url = demo.url.clone();
    drop(demo);
    let (code, _) = run_check(&url);
    assert_eq!(code, Some(2));
}
