use std::collections::HashMap;
use std::env;
use std::net::Ipv4Addr;

use anyhow::{Context, Result};
use axum::extract::Query;
use axum::response::Html;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::net::TcpListener;

const DEFAULT_PORT: u16 = 3000;

const CITIES: [&str; 10] = [
    "Balikpapan",
    "Banda Aceh",
    "Bandung",
    "Banjarmasin",
    "Batam",
    "Bekasi",
    "Bogor",
    "Jakarta",
    "Surabaya",
    "Yogyakarta",
];

const PAGE: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>City search</title>
<style>
  :root { color-scheme: light dark; }
  body { max-width: 32rem; margin: 3rem auto; padding: 0 1rem; font: 1rem/1.5 system-ui, sans-serif; }
  label { display: block; font-weight: 600; }
  input { box-sizing: border-box; width: 100%; padding: 0.5rem; font: inherit; }
</style>
</head>
<body>
<h1>City search</h1>
<label for="search">City name</label>
<input id="search" type="search" autocomplete="off" autofocus>
<p id="summary" role="status">Type to search.</p>
<ul id="results"></ul>
<script>
  const search = document.querySelector("#search");
  const summary = document.querySelector("#summary");
  const results = document.querySelector("#results");

  search.addEventListener("input", async () => {
    const response = await fetch(`/api/search?q=${encodeURIComponent(search.value)}`);
    render(await response.json());
  });

  function render({ query, cities }) {
    summary.textContent = `Results for "${query}": ${cities.length}`;
    results.replaceChildren(...cities.map((city) => {
      const item = document.createElement("li");
      item.textContent = city;
      return item;
    }));
  }
</script>
</body>
</html>
"##;

#[tokio::main]
async fn main() -> Result<()> {
    let port = match env::args().nth(1) {
        Some(value) => value
            .parse()
            .with_context(|| format!("{value} is not a valid port"))?,
        None => DEFAULT_PORT,
    };
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .with_context(|| format!("could not listen on 127.0.0.1:{port}"))?;
    println!("demo listening on http://{}", listener.local_addr()?);

    let router = Router::new()
        .route("/", get(|| async { Html(PAGE) }))
        .route("/api/search", get(search));
    axum::serve(listener, router).await?;
    Ok(())
}

async fn search(Query(parameters): Query<HashMap<String, String>>) -> Json<Value> {
    let query = parameters.get("q").map_or("", String::as_str);
    let prefix = query.to_lowercase();
    let cities: Vec<&str> = CITIES
        .into_iter()
        .filter(|city| city.to_lowercase().starts_with(&prefix))
        .collect();
    Json(json!({ "query": query, "cities": cities }))
}
