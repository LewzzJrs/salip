use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::Query;
use axum::http::header::CONTENT_TYPE;
use axum::routing::{any, get};
use reqwest::{Client, Method, Url};
use salip::plan::{HoldRule, Plan};
use salip::proxy::{self, ProxyConfig};
use salip::scheduler::Timing;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio::time::sleep;

const LONG: Duration = Duration::from_secs(20);

const QUICK_BATCH: Timing = Timing {
    window: Duration::from_millis(300),
    max_wait: LONG,
    gap: Duration::from_millis(50),
};

const SLOW_BATCH: Timing = Timing {
    window: LONG,
    max_wait: LONG,
    gap: Duration::from_millis(50),
};

async fn start_upstream(router: Router) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

async fn start_proxy(upstream: SocketAddr, timing: Timing, hold: HoldRule) -> String {
    let listener = proxy::bind(0).await.unwrap();
    let address = listener.local_addr().unwrap();
    let config = ProxyConfig {
        target: Url::parse(&format!("http://{upstream}")).unwrap(),
        path_prefix: "/api".to_string(),
        timing,
        hold,
        held_requests: None,
    };
    tokio::spawn(proxy::serve(listener, config));
    format!("http://{address}")
}

fn hold_plan(identities: &[&str]) -> HoldRule {
    let hold: BTreeSet<String> = identities.iter().map(ToString::to_string).collect();
    HoldRule::Plan(Plan::new(hold))
}

fn test_client() -> Client {
    Client::builder().no_proxy().build().unwrap()
}

fn search_router() -> Router {
    Router::new().route(
        "/api/search",
        get(|Query(query): Query<HashMap<String, String>>| async move {
            if let Some(delay) = query.get("delay") {
                sleep(Duration::from_millis(delay.parse().unwrap())).await;
            }
            query["q"].clone()
        }),
    )
}

#[derive(Clone, Default)]
struct Received(Arc<Mutex<Vec<String>>>);

impl Received {
    fn fetch(&self, url: String) -> JoinHandle<()> {
        let received = self.clone();
        tokio::spawn(async move {
            let response = test_client().get(url).send().await.unwrap();
            let body = response.text().await.unwrap();
            received.0.lock().unwrap().push(body);
        })
    }

    fn bodies(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

#[tokio::test]
async fn held_response_arrives_after_newer_response() {
    let upstream = start_upstream(search_router()).await;
    let proxy_url = start_proxy(
        upstream,
        QUICK_BATCH,
        hold_plan(&["GET /api/search?q=ban #1"]),
    )
    .await;
    let received = Received::default();

    let first = received.fetch(format!("{proxy_url}/api/search?q=ban"));
    sleep(Duration::from_millis(100)).await;
    let second = received.fetch(format!("{proxy_url}/api/search?q=bandung"));
    first.await.unwrap();
    second.await.unwrap();

    assert_eq!(received.bodies(), ["bandung", "ban"]);
}

#[tokio::test]
async fn responses_follow_arrival_order_without_holds() {
    let upstream = start_upstream(search_router()).await;
    let proxy_url = start_proxy(upstream, QUICK_BATCH, HoldRule::Nothing).await;
    let received = Received::default();

    let first = received.fetch(format!("{proxy_url}/api/search?q=ban&delay=700"));
    sleep(Duration::from_millis(100)).await;
    let second = received.fetch(format!("{proxy_url}/api/search?q=bandung"));
    first.await.unwrap();
    second.await.unwrap();

    assert_eq!(received.bodies(), ["ban", "bandung"]);
}

#[tokio::test]
async fn slow_response_body_keeps_its_place() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let upstream = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            thread::spawn(move || {
                let mut buffer = [0; 4096];
                let length = stream.read(&mut buffer).unwrap();
                let is_slow = String::from_utf8_lossy(&buffer[..length]).contains("/api/slow");
                let head = "HTTP/1.1 200 OK\r\ncontent-length: 4\r\nconnection: close\r\n\r\n";
                stream.write_all(head.as_bytes()).unwrap();
                if is_slow {
                    thread::sleep(Duration::from_millis(900));
                    stream.write_all(b"slow").unwrap();
                } else {
                    stream.write_all(b"fast").unwrap();
                }
            });
        }
    });
    let proxy_url = start_proxy(upstream, QUICK_BATCH, HoldRule::Nothing).await;
    let received = Received::default();

    let first = received.fetch(format!("{proxy_url}/api/slow"));
    sleep(Duration::from_millis(100)).await;
    let second = received.fetch(format!("{proxy_url}/api/fast"));
    first.await.unwrap();
    second.await.unwrap();

    assert_eq!(received.bodies(), ["slow", "fast"]);
}

#[tokio::test]
async fn unscheduled_requests_skip_the_batch() {
    let router = Router::new()
        .route("/page", any(|| async { "page" }))
        .route("/api/options", any(|| async { "options" }))
        .route(
            "/api/events",
            any(|| async {
                (
                    [(CONTENT_TYPE, "text/event-stream; charset=utf-8")],
                    "events",
                )
            }),
        )
        .route("/api/accept", any(|| async { "accept" }));
    let proxy_url = start_proxy(start_upstream(router).await, SLOW_BATCH, HoldRule::Nothing).await;
    let started_at = Instant::now();

    for (method, path, accept) in [
        (Method::GET, "/page", "*/*"),
        (Method::OPTIONS, "/api/options", "*/*"),
        (Method::GET, "/api/events", "*/*"),
        (Method::GET, "/api/accept", "text/event-stream"),
    ] {
        let response = test_client()
            .request(method, format!("{proxy_url}{path}"))
            .header("accept", accept)
            .send()
            .await
            .unwrap();
        assert!(path.ends_with(&response.text().await.unwrap()));
    }

    assert!(started_at.elapsed() < LONG);
}

#[tokio::test]
async fn cancelled_client_does_not_block_the_batch() {
    let upstream = start_upstream(search_router()).await;
    let proxy_url = start_proxy(upstream, QUICK_BATCH, HoldRule::Nothing).await;
    let received = Received::default();
    let started_at = Instant::now();

    let cancelled = received.fetch(format!("{proxy_url}/api/search?q=ban&delay=60000"));
    sleep(Duration::from_millis(100)).await;
    let kept = received.fetch(format!("{proxy_url}/api/search?q=bandung"));
    sleep(Duration::from_millis(100)).await;
    cancelled.abort();
    kept.await.unwrap();

    assert_eq!(received.bodies(), ["bandung"]);
    assert!(started_at.elapsed() < LONG);
}

async fn search_with_seed(words: &[&str], seed: u64) -> Vec<String> {
    let upstream = start_upstream(search_router()).await;
    let proxy_url = start_proxy(upstream, QUICK_BATCH, HoldRule::Seed(seed)).await;
    let received = Received::default();

    let mut requests = Vec::new();
    for word in words {
        requests.push(received.fetch(format!("{proxy_url}/api/search?q={word}")));
        sleep(Duration::from_millis(60)).await;
    }
    for request in requests {
        request.await.unwrap();
    }
    received.bodies()
}

#[tokio::test]
async fn same_seed_releases_in_the_same_order() {
    let words = ["b", "ba", "ban", "band", "bandu", "bandun"];
    let rule = HoldRule::Seed(42);
    let (held, free): (Vec<&str>, Vec<&str>) = words
        .iter()
        .partition(|word| rule.should_hold(&format!("GET /api/search?q={word} #1")));
    assert!(!held.is_empty() && !free.is_empty());
    let expected = [free, held].concat();

    let (first, second) = tokio::join!(search_with_seed(&words, 42), search_with_seed(&words, 42));

    assert_eq!(first, expected);
    assert_eq!(second, expected);
}

#[tokio::test]
async fn plan_holds_only_the_listed_occurrence() {
    let upstream = start_upstream(search_router()).await;
    let hold = hold_plan(&["GET /api/search?q=ban #2"]);
    let proxy_url = start_proxy(upstream, QUICK_BATCH, hold).await;
    let received = Received::default();

    let mut requests = Vec::new();
    for word in ["ban", "x", "ban", "y"] {
        requests.push(received.fetch(format!("{proxy_url}/api/search?q={word}")));
        sleep(Duration::from_millis(60)).await;
    }
    for request in requests {
        request.await.unwrap();
    }

    assert_eq!(received.bodies(), ["ban", "x", "y", "ban"]);
}

#[test]
fn replay_fails_when_the_plan_is_missing() {
    let output = Command::new(env!("CARGO_BIN_EXE_salip"))
        .args(["replay", "--target", "http://127.0.0.1:1", "--port", "0"])
        .args(["--plan", "missing-plan.json"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("could not read plan missing-plan.json"));
}
