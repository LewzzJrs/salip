mod common;

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{Server, example_path, run_check};
use salip::plan::Plan;

struct HuntResult {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn plan_path(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.json"));
    let _ = fs::remove_file(&path);
    path
}

fn run_hunt(target: &str, out: &Path, seeds: &str, command: &[&OsStr]) -> HuntResult {
    let output = Command::new(env!("CARGO_BIN_EXE_salip"))
        .args(["hunt", "--target", target, "--port", "0"])
        .args(["--window", "200", "--seeds", seeds])
        .arg("--out")
        .arg(out)
        .arg("--")
        .args(command)
        .output()
        .unwrap();
    HuntResult {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

#[test]
fn hunt_finds_the_demo_bug_and_keeps_only_the_older_search() {
    let demo = Server::start_demo();
    let out = plan_path("hunt-demo");
    let check = example_path("demo_check");

    let result = run_hunt(&demo.url, &out, "50", &[check.as_os_str()]);

    assert_eq!(result.code, Some(1), "{}{}", result.stdout, result.stderr);
    assert!(result.stdout.contains("GET /api/search?q=ban #1"));
    assert!(result.stdout.contains("salip replay --target"));
    assert!(result.stderr.contains("check it for private data"));
    assert!(!result.stderr.contains("check that it uses SALIP_URL"));
    let expected = BTreeSet::from(["GET /api/search?q=ban #1".to_string()]);
    assert_eq!(Plan::load(&out).unwrap().hold, expected);

    let salip = Server::start_salip(&["replay", "--plan", out.to_str().unwrap()], &demo.url);
    let (code, message) = run_check(&salip.url);
    assert_eq!(code, Some(1), "{message}");
}

#[test]
fn hunt_stops_when_the_command_fails_without_holds() {
    let demo = Server::start_demo();
    let target = demo.url.clone();
    drop(demo);
    let out = plan_path("hunt-baseline");
    let check = example_path("demo_check");

    let result = run_hunt(&target, &out, "50", &[check.as_os_str()]);

    assert_eq!(result.code, Some(2));
    assert!(result.stderr.contains("salip held nothing"));
    assert!(!result.stdout.contains("seed 1"));
    assert!(!out.exists());
}

#[test]
fn hunt_warns_when_the_command_never_calls_salip() {
    let out = plan_path("hunt-clean");
    let command = [env!("CARGO_BIN_EXE_salip"), "--version"].map(OsStr::new);

    let result = run_hunt("http://127.0.0.1:1", &out, "2", &command);

    assert_eq!(result.code, Some(0), "{}", result.stderr);
    assert!(result.stdout.contains("no bug found with 2 seeds"));
    assert!(result.stderr.contains("check that it uses SALIP_URL"));
    assert!(!out.exists());
}

#[test]
fn hunt_treats_a_missing_command_as_an_error() {
    let out = plan_path("hunt-missing");
    let command = [OsStr::new("salip-missing-command")];

    let result = run_hunt("http://127.0.0.1:1", &out, "2", &command);

    assert_eq!(result.code, Some(2));
    assert!(
        result
            .stderr
            .contains("could not run salip-missing-command")
    );
}

#[cfg(windows)]
#[test]
fn hunt_runs_batch_files_from_path_without_extension() {
    let demo = Server::start_demo();
    let out = plan_path("hunt-batch");
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join("batch files");
    fs::create_dir_all(&directory).unwrap();
    let check = example_path("demo_check");
    let script = format!(
        "@if not \"%~1\"==\"two words\" exit /b 0\r\n@\"{}\"\r\n",
        check.display()
    );
    fs::write(directory.join("salip-batch-check.cmd"), script).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_salip"))
        .args(["hunt", "--target", &demo.url, "--port", "0"])
        .args(["--window", "200", "--out"])
        .arg(&out)
        .args(["--", "salip-batch-check", "two words"])
        .env("PATH", &directory)
        .output()
        .unwrap();

    let message = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{message}");
}
