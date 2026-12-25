use std::net::Ipv4Addr;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::Router;
use axum::body::{self, Body};
use axum::extract::{Request, State};
use axum::http::header::{ACCEPT, CONNECTION, CONTENT_TYPE, HOST};
use axum::http::{HeaderMap, HeaderName, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use tokio::net::TcpListener;
use tokio::sync::mpsc::UnboundedSender;

use crate::plan::{HoldRule, RequestCounter};
use crate::scheduler::{Scheduler, Timing};

const EVENT_STREAM: &str = "text/event-stream";

const HOP_BY_HOP_HEADERS: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

pub struct ScheduledRequest {
    pub identity: String,
    pub hold: bool,
}

#[derive(Clone)]
pub struct ProxyConfig {
    pub target: Url,
    pub path_prefix: String,
    pub timing: Timing,
    pub hold: HoldRule,
    pub request_log: Option<UnboundedSender<ScheduledRequest>>,
}

struct ProxyState {
    client: Client,
    target: Url,
    path_prefix: String,
    scheduler: Scheduler,
    counter: RequestCounter,
    hold: HoldRule,
    request_log: Option<UnboundedSender<ScheduledRequest>>,
}

pub async fn bind(port: u16) -> Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .with_context(|| format!("could not listen on 127.0.0.1:{port}"))
}

pub async fn serve(listener: TcpListener, config: ProxyConfig) -> Result<()> {
    let client = Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .build()
        .context("could not create the HTTP client")?;
    let state = ProxyState {
        client,
        target: config.target,
        path_prefix: config.path_prefix,
        scheduler: Scheduler::new(config.timing),
        counter: RequestCounter::default(),
        hold: config.hold,
        request_log: config.request_log,
    };
    let router = Router::new().fallback(handle).with_state(Arc::new(state));

    axum::serve(listener, router)
        .await
        .context("proxy server stopped unexpectedly")
}

async fn handle(State(state): State<Arc<ProxyState>>, request: Request) -> Response {
    if !is_schedulable(&state.path_prefix, &request) {
        tracing::info!("passed through {} {}", request.method(), request.uri());
        return match forward(&state, request).await {
            Ok(upstream_response) => stream_response(upstream_response),
            Err(error_response) => error_response,
        };
    }

    let identity = state.counter.identify(request.method(), request.uri());
    let hold = state.hold.should_hold(&identity);
    if let Some(request_log) = &state.request_log {
        let _ = request_log.send(ScheduledRequest {
            identity: identity.clone(),
            hold,
        });
    }
    let ticket = state.scheduler.join(identity, hold);

    let response = match forward(&state, request).await {
        Ok(upstream_response) if is_event_stream(upstream_response.headers()) => {
            return stream_response(upstream_response);
        }
        Ok(upstream_response) => buffer_response(&state.target, upstream_response).await,
        Err(error_response) => error_response,
    };

    ticket.wait_for_turn().await;
    response
}

fn is_schedulable(path_prefix: &str, request: &Request) -> bool {
    let wants_event_stream = request
        .headers()
        .get(ACCEPT)
        .is_some_and(|accept| accept == EVENT_STREAM);

    request.uri().path().starts_with(path_prefix)
        && request.method() != Method::OPTIONS
        && !wants_event_stream
}

fn is_event_stream(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case(EVENT_STREAM))
}

async fn forward(state: &ProxyState, request: Request) -> Result<reqwest::Response, Response> {
    let (parts, request_body) = request.into_parts();

    let body_bytes = body::to_bytes(request_body, usize::MAX)
        .await
        .map_err(|error| {
            let message = format!("salip could not read the request body: {error}");
            error_response(StatusCode::BAD_REQUEST, message)
        })?;

    let mut headers = parts.headers;
    remove_hop_by_hop_headers(&mut headers);
    headers.remove(HOST);

    state
        .client
        .request(parts.method, upstream_url(&state.target, &parts.uri))
        .headers(headers)
        .body(body_bytes)
        .send()
        .await
        .map_err(|error| {
            let reason = anyhow::Error::new(error.without_url());
            let message = format!("salip could not reach {}: {reason:#}", state.target);
            error_response(StatusCode::BAD_GATEWAY, message)
        })
}

fn error_response(status: StatusCode, message: String) -> Response {
    tracing::error!("{message}");
    (status, format!("{message}\n")).into_response()
}

fn upstream_url(target: &Url, uri: &Uri) -> Url {
    let mut url = target.clone();
    url.set_path(uri.path());
    url.set_query(uri.query());
    url
}

fn stream_response(upstream_response: reqwest::Response) -> Response {
    let status = upstream_response.status();
    let headers = upstream_response.headers().clone();
    let body = Body::new(reqwest::Body::from(upstream_response));
    build_response(status, headers, body)
}

async fn buffer_response(target: &Url, upstream_response: reqwest::Response) -> Response {
    let status = upstream_response.status();
    let headers = upstream_response.headers().clone();

    match upstream_response.bytes().await {
        Ok(bytes) => build_response(status, headers, Body::from(bytes)),
        Err(error) => {
            let reason = anyhow::Error::new(error.without_url());
            let message = format!("salip lost the response from {target}: {reason:#}");
            error_response(StatusCode::BAD_GATEWAY, message)
        }
    }
}

fn build_response(status: StatusCode, mut headers: HeaderMap, body: Body) -> Response {
    remove_hop_by_hop_headers(&mut headers);
    let mut response = Response::new(body);
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

fn remove_hop_by_hop_headers(headers: &mut HeaderMap) {
    let listed_in_connection: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| name.trim().parse().ok())
        .collect();

    for name in listed_in_connection {
        headers.remove(name);
    }
    for name in HOP_BY_HOP_HEADERS {
        headers.remove(name);
    }
}
