use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::http::header::{HOST, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::AppendHeaders;
use axum::routing::any;
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use salip::plan::HoldRule;
use salip::proxy::{self, ProxyConfig};
use salip::scheduler::Timing;
use tokio::net::TcpListener;

async fn start_upstream(router: Router) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

async fn start_proxy(upstream: SocketAddr) -> String {
    let listener = proxy::bind(0).await.unwrap();
    let address = listener.local_addr().unwrap();
    let config = ProxyConfig {
        target: Url::parse(&format!("http://{upstream}")).unwrap(),
        path_prefix: "/api".to_string(),
        timing: Timing {
            window: Duration::from_millis(20),
            max_wait: Duration::from_secs(5),
            gap: Duration::from_millis(5),
        },
        hold: HoldRule::Nothing,
        held_requests: None,
    };
    tokio::spawn(proxy::serve(listener, config));
    format!("http://{address}")
}

fn test_client() -> Client {
    Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .build()
        .unwrap()
}

#[tokio::test]
async fn binds_only_to_loopback() {
    let listener = proxy::bind(0).await.unwrap();
    assert_eq!(listener.local_addr().unwrap().ip().to_string(), "127.0.0.1");
}

#[tokio::test]
async fn forwards_method() {
    let router = Router::new().fallback(|method: Method| async move { method.to_string() });
    let proxy_url = start_proxy(start_upstream(router).await).await;

    for method in [
        Method::GET,
        Method::POST,
        Method::PUT,
        Method::PATCH,
        Method::DELETE,
        Method::OPTIONS,
    ] {
        let response = test_client()
            .request(method.clone(), &proxy_url)
            .send()
            .await
            .unwrap();
        assert_eq!(response.text().await.unwrap(), method.as_str());
    }
}

#[tokio::test]
async fn forwards_path_and_query_unchanged() {
    let router = Router::new().fallback(|uri: Uri| async move { uri.to_string() });
    let proxy_url = start_proxy(start_upstream(router).await).await;
    let path = "/api/search%2Fall?q=ban%20dung&tag=a&tag=b&empty=";

    let response = test_client()
        .get(format!("{proxy_url}{path}"))
        .send()
        .await
        .unwrap();

    assert_eq!(response.text().await.unwrap(), path);
}

#[tokio::test]
async fn forwards_request_headers_and_rewrites_host() {
    let router = Router::new().fallback(|headers: HeaderMap| async move {
        assert!(!headers.contains_key("x-private"));
        assert!(!headers.contains_key("te"));
        format!(
            "{} {}",
            headers["x-custom"].to_str().unwrap(),
            headers[HOST].to_str().unwrap()
        )
    });
    let upstream = start_upstream(router).await;
    let proxy_url = start_proxy(upstream).await;

    let response = test_client()
        .get(&proxy_url)
        .header("x-custom", "kept")
        .header("x-private", "dropped")
        .header("te", "trailers")
        .header("connection", "x-private")
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.unwrap(), format!("kept {upstream}"));
}

#[tokio::test]
async fn forwards_response_headers_without_hop_by_hop() {
    let router = Router::new().fallback(|| async {
        AppendHeaders([
            (SET_COOKIE.as_str(), "first=1"),
            (SET_COOKIE.as_str(), "second=2"),
            ("connection", "x-private"),
            ("x-private", "dropped"),
            ("x-custom", "kept"),
        ])
    });
    let proxy_url = start_proxy(start_upstream(router).await).await;

    let response = test_client().get(&proxy_url).send().await.unwrap();

    let cookies: Vec<_> = response.headers().get_all(SET_COOKIE).iter().collect();
    assert_eq!(cookies, ["first=1", "second=2"]);
    assert_eq!(response.headers()["x-custom"], "kept");
    assert!(!response.headers().contains_key("x-private"));
}

#[tokio::test]
async fn forwards_request_and_response_body() {
    let router = Router::new().fallback(|body: Bytes| async move { body });
    let proxy_url = start_proxy(start_upstream(router).await).await;
    let payload: Vec<u8> = (0..=255).cycle().take(1_000_000).collect();

    let response = test_client()
        .post(&proxy_url)
        .body(payload.clone())
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.bytes().await.unwrap() == payload);
}

#[tokio::test]
async fn forwards_status() {
    let router = Router::new()
        .route("/created", any(|| async { StatusCode::CREATED }))
        .route("/missing", any(|| async { StatusCode::NOT_FOUND }))
        .route("/broken", any(|| async { StatusCode::SERVICE_UNAVAILABLE }));
    let proxy_url = start_proxy(start_upstream(router).await).await;

    for (path, expected) in [("/created", 201), ("/missing", 404), ("/broken", 503)] {
        let response = test_client()
            .get(format!("{proxy_url}{path}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), expected);
    }
}

#[tokio::test]
async fn passes_redirect_through_without_following() {
    let router = Router::new()
        .route(
            "/old",
            any(|| async { (StatusCode::FOUND, [(LOCATION, "/new")]) }),
        )
        .route("/new", any(|| async { "followed" }));
    let proxy_url = start_proxy(start_upstream(router).await).await;

    let response = test_client()
        .get(format!("{proxy_url}/old"))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(response.headers()[LOCATION], "/new");
}

#[tokio::test]
async fn returns_502_when_target_is_unreachable() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_address = listener.local_addr().unwrap();
    drop(listener);
    let proxy_url = start_proxy(closed_address).await;

    let response = test_client().get(&proxy_url).send().await.unwrap();

    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let message = response.text().await.unwrap();
    assert!(message.contains(&format!("salip could not reach http://{closed_address}/")));
}
