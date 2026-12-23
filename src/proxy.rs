use std::net::Ipv4Addr;

use anyhow::{Context, Result};
use axum::Router;
use axum::body::{self, Body};
use axum::extract::{Request, State};
use axum::http::header::{CONNECTION, HOST};
use axum::http::{HeaderMap, HeaderName, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use tokio::net::TcpListener;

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

#[derive(Clone)]
struct ProxyState {
    client: Client,
    target: Url,
}

pub async fn bind(port: u16) -> Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .with_context(|| format!("could not listen on 127.0.0.1:{port}"))
}

pub async fn serve(listener: TcpListener, target: Url) -> Result<()> {
    let client = Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .build()
        .context("could not create the HTTP client")?;
    let router = Router::new()
        .fallback(forward)
        .with_state(ProxyState { client, target });

    axum::serve(listener, router)
        .await
        .context("proxy server stopped unexpectedly")
}

async fn forward(State(state): State<ProxyState>, request: Request) -> Response {
    let (parts, request_body) = request.into_parts();
    let method = parts.method;
    let uri = parts.uri;
    tracing::info!("request {method} {uri}");

    let body_bytes = match body::to_bytes(request_body, usize::MAX).await {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::warn!("could not read request body for {method} {uri}: {error}");
            return (
                StatusCode::BAD_REQUEST,
                format!("salip could not read the request body: {error}\n"),
            )
                .into_response();
        }
    };

    let mut headers = parts.headers;
    remove_hop_by_hop_headers(&mut headers);
    headers.remove(HOST);

    let result = state
        .client
        .request(method.clone(), upstream_url(&state.target, &uri))
        .headers(headers)
        .body(body_bytes)
        .send()
        .await;

    match result {
        Ok(upstream_response) => {
            let status = upstream_response.status();
            tracing::info!("response {status} {method} {uri}");
            into_client_response(upstream_response)
        }
        Err(error) => {
            let reason = anyhow::Error::new(error.without_url());
            let message = format!("salip could not reach {}: {reason:#}", state.target);
            tracing::error!("{message}");
            (StatusCode::BAD_GATEWAY, format!("{message}\n")).into_response()
        }
    }
}

fn upstream_url(target: &Url, uri: &Uri) -> Url {
    let mut url = target.clone();
    url.set_path(uri.path());
    url.set_query(uri.query());
    url
}

fn into_client_response(upstream_response: reqwest::Response) -> Response {
    let status = upstream_response.status();
    let mut headers = upstream_response.headers().clone();
    remove_hop_by_hop_headers(&mut headers);

    let mut response = Response::new(Body::new(reqwest::Body::from(upstream_response)));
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
