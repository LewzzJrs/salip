use std::env;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::Client;
use serde::Deserialize;
use tokio::time::sleep;

const DEFAULT_URL: &str = "http://127.0.0.1:4141";
const TYPING_DELAY: Duration = Duration::from_millis(50);

#[derive(Deserialize)]
struct SearchResponse {
    query: String,
}

#[derive(Clone)]
struct Page {
    client: Client,
    base_url: String,
    displayed_query: Arc<Mutex<String>>,
}

impl Page {
    async fn search(self, query: &str) -> Result<()> {
        let url = format!("{}/api/search?q={query}", self.base_url);
        let content = self
            .client
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let response: SearchResponse =
            serde_json::from_str(&content).context("search response is not valid")?;

        *self
            .displayed_query
            .lock()
            .expect("page lock should not be poisoned") = response.query;
        Ok(())
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match type_and_read_page().await {
        Ok(displayed_query) if displayed_query == "bandung" => {
            println!("ok: the page shows results for \"bandung\"");
            ExitCode::SUCCESS
        }
        Ok(displayed_query) => {
            println!("bug: typed \"bandung\" but the page shows results for \"{displayed_query}\"");
            ExitCode::from(1)
        }
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::from(2)
        }
    }
}

async fn type_and_read_page() -> Result<String> {
    let page = Page {
        client: Client::builder().no_proxy().build()?,
        base_url: env::var("SALIP_URL").unwrap_or_else(|_| DEFAULT_URL.to_string()),
        displayed_query: Arc::default(),
    };

    let first = tokio::spawn(page.clone().search("ban"));
    sleep(TYPING_DELAY).await;
    let second = tokio::spawn(page.clone().search("bandung"));
    first.await??;
    second.await??;

    let displayed_query = page
        .displayed_query
        .lock()
        .expect("page lock should not be poisoned")
        .clone();
    Ok(displayed_query)
}
