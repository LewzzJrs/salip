mod common;

use std::fs;
use std::path::Path;

use common::{Server, run_check};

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
