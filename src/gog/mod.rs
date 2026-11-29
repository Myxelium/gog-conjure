mod models;

pub use models::*;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use anyhow::{bail, Context, Result};
use reqwest::header::{CONTENT_LENGTH, LOCATION};
use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode};
use serde_json::Value;
use url::Url;

use crate::auth::AuthState;

/// Refuse to buffer more than this when resolving a downlink JSON/metadata response.
const MAX_DOWNLINK_BODY: u64 = 1_048_576; // 1 MiB

#[derive(Clone)]
pub struct GogClient {
    http: Client,
    /// Never follows redirects — prevents pulling multi‑GB CDN bodies into RAM.
    http_no_redirect: Client,
    auth: AuthState,
    /// Owned product ids, including DLCs. Filled on demand and cleared when the library reloads.
    owned_ids: Arc<Mutex<Option<HashSet<u64>>>>,
}

impl GogClient {
    pub fn new(auth: AuthState) -> Self {
        let http = Client::builder()
            .user_agent("gog-conjure/0.1")
            .build()
            .expect("http client");
        let http_no_redirect = Client::builder()
            .user_agent("gog-conjure/0.1")
            .redirect(Policy::none())
            .build()
            .expect("http client (no redirect)");
        Self {
            http,
            http_no_redirect,
            auth,
            owned_ids: Arc::new(Mutex::new(None)),
        }
    }

    pub fn http(&self) -> &Client {
        &self.http
    }

    #[allow(dead_code)]
    pub fn auth(&self) -> &AuthState {
        &self.auth
    }

    async fn bearer_get(&self, url: &str) -> Result<reqwest::Response> {
        let token = self.auth.access_token(&self.http).await?;
        let resp = self
            .http
            .get(url)
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        Ok(resp.error_for_status()?)
    }

    pub async fn list_owned_games(&self) -> Result<Vec<LibraryGame>> {
        if let Ok(mut guard) = self.owned_ids.lock() {
            *guard = None;
        }
        let mut page = 1u32;
        let mut games = Vec::new();

        loop {
            let url = format!(
                "https://embed.gog.com/account/getFilteredProducts?mediaType=1&page={page}"
            );
            let resp = self.bearer_get(&url).await?;
            let body: FilteredProducts = resp.json().await?;
            let total_pages = body.total_pages.max(1);
            games.extend(body.products.into_iter().map(|p| {
                let year = p.release_date.as_ref().and_then(year_from_release);
                LibraryGame {
                    id: p.id,
                    title: p.title,
                    image: p.image,
                    slug: p.slug,
                    category: p.category.filter(|s| !s.trim().is_empty()),
                    year,
                    ..LibraryGame::default()
                }
            }));
            if page >= total_pages {
                break;
            }
            page += 1;
        }

        games.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
        Ok(games)
    }

    /// Developer, publisher, year, and genres from GOG's games database.
    pub async fn folder_meta(&self, id: u64) -> Result<FolderMeta> {
        let url = format!("https://gamesdb.gog.com/platforms/gog/external_releases/{id}");
        let value = self.get_json_public(&url).await?;
        Ok(folder_meta_from_gamesdb(&value))
    }

    pub async fn game_details(&self, id: u64) -> Result<GameDetails> {
        let url = format!("https://embed.gog.com/account/gameDetails/{id}.json");
        let resp = self.bearer_get(&url).await?;
        let value: Value = resp.json().await?;
        let mut details = GameDetails::from_json(id, value)?;
        match self.product_dlcs(id).await {
            Ok(product_dlcs) => {
                details.dlcs = merge_dlcs(std::mem::take(&mut details.dlcs), product_dlcs);
                ensure_unique_ids(&mut details);
            }
            Err(err) => {
                tracing::warn!("could not load DLCs for {id}: {err:#}");
            }
        }
        Ok(details)
    }

    /// Owned DLC installers from `api.gog.com/products/{id}?expand=downloads,expanded_dlcs`.
    ///
    /// The embed `dlcs` array is often empty; the catalog endpoint is what actually
    /// lists installer parts. Unowned DLC ids are dropped when the owned-id list loads.
    async fn product_dlcs(&self, game_id: u64) -> Result<Vec<Dlc>> {
        let url = format!("https://api.gog.com/products/{game_id}?expand=downloads,expanded_dlcs");
        let resp = self.bearer_get(&url).await?;
        let value: Value = resp.json().await.context("product json")?;
        let owned = match self.owned_id_set().await {
            Ok(ids) => Some(ids),
            Err(err) => {
                tracing::warn!("could not load owned product ids: {err:#}");
                None
            }
        };
        let mut dlcs = dlcs_from_product_json(&value, owned.as_ref());
        let pending = dlc_ids_pending(&value);
        let ids: Vec<u64> = match &owned {
            Some(set) => pending.into_iter().filter(|id| set.contains(id)).collect(),
            None => pending,
        };
        if !ids.is_empty() {
            let products = self.fetch_products(&ids).await?;
            let fetched = dlcs_from_product_list(&products, owned.as_ref());
            dlcs = merge_dlcs(fetched, dlcs);
        }
        Ok(dlcs)
    }

    async fn owned_id_set(&self) -> Result<HashSet<u64>> {
        if let Some(ids) = self.owned_ids.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(ids);
        }
        let resp = self
            .bearer_get("https://embed.gog.com/user/data/games")
            .await?;
        let value: Value = resp.json().await.context("owned games json")?;
        let ids: HashSet<u64> = parse_owned_ids(value)?.into_iter().collect();
        if let Ok(mut guard) = self.owned_ids.lock() {
            *guard = Some(ids.clone());
        }
        Ok(ids)
    }

    async fn fetch_products(&self, ids: &[u64]) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        for chunk in ids.chunks(45) {
            let list = chunk
                .iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let url =
                format!("https://api.gog.com/products?ids={list}&expand=downloads,expanded_dlcs");
            let resp = self.bearer_get(&url).await?;
            let value: Value = resp.json().await.context("products json")?;
            if let Some(products) = value.as_array() {
                out.extend(products.iter().cloned());
            }
        }
        Ok(out)
    }

    /// Wide art for the window background.
    ///
    /// Prefers `images.background` on `https://api.gog.com/products/{id}`, then the
    /// Galaxy background on gamesdb (`game.background.url_format`).
    pub async fn galaxy_background_url(&self, id: u64) -> Result<Option<String>> {
        let product_url = format!("https://api.gog.com/products/{id}");
        match self.get_json_public(&product_url).await {
            Ok(value) => {
                if let Some(url) = background_from_value(&value) {
                    return Ok(Some(url));
                }
            }
            Err(_) => {}
        }

        let gamesdb_url = format!("https://gamesdb.gog.com/platforms/gog/external_releases/{id}");
        match self.get_json_public(&gamesdb_url).await {
            Ok(value) => Ok(background_from_gamesdb(&value)),
            Err(err) => Err(err),
        }
    }

    /// Catalog and gamesdb are public. Retry with the user token if the host refuses.
    async fn get_json_public(&self, url: &str) -> Result<Value> {
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        if resp.status() == StatusCode::UNAUTHORIZED || resp.status() == StatusCode::FORBIDDEN {
            let resp = self.bearer_get(url).await?;
            return Ok(resp.json().await.with_context(|| format!("json {url}"))?);
        }
        let resp = resp
            .error_for_status()
            .with_context(|| format!("GET {url}"))?;
        Ok(resp.json().await.with_context(|| format!("json {url}"))?)
    }

    /// Resolve a GOG `downlink` endpoint into a direct CDN URL.
    ///
    /// Critical: must not follow redirects into the CDN and must not buffer the
    /// installer body — that previously loaded entire multi‑GB files into RAM.
    pub async fn resolve_downlink(&self, downlink: &str) -> Result<String> {
        let token = self.auth.access_token(&self.http).await?;
        let request_url = Url::parse(downlink).context("invalid downlink URL")?;

        let resp = self
            .http_no_redirect
            .get(downlink)
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", "application/json,text/plain,*/*")
            .send()
            .await
            .context("resolve downlink")?;

        let status = resp.status();

        // 3xx → use Location (signed CDN URL) without downloading the file.
        if status.is_redirection() {
            if let Some(loc) = resp.headers().get(LOCATION).and_then(|v| v.to_str().ok()) {
                let resolved = request_url
                    .join(loc)
                    .with_context(|| format!("join redirect Location '{loc}'"))?;
                return Ok(resolved.to_string());
            }
            bail!("downlink returned {status} without Location header");
        }

        if status == StatusCode::OK {
            let len = resp
                .headers()
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok());

            if let Some(len) = len {
                if len > MAX_DOWNLINK_BODY {
                    bail!(
                        "downlink response is {len} bytes — refusing to buffer in memory \
                         (expected a small JSON redirect payload)"
                    );
                }
            }

            let bytes = read_body_limited(resp, MAX_DOWNLINK_BODY).await?;

            // Typical GOG response: { "downlink": "https://gog-cdn-.../..." }
            if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                if let Some(url) = v.get("downlink").and_then(|x| x.as_str()) {
                    return Ok(url.to_string());
                }
                if let Some(url) = v.get("url").and_then(|x| x.as_str()) {
                    return Ok(url.to_string());
                }
            }

            // Plain-text URL body
            if let Ok(text) = std::str::from_utf8(&bytes) {
                let trimmed = text.trim();
                if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                    return Ok(trimmed.to_string());
                }
            }

            bail!("could not parse downlink JSON for a CDN URL");
        }

        bail!("could not resolve downlink ({status})")
    }
}

async fn read_body_limited(resp: reqwest::Response, max: u64) -> Result<bytes::Bytes> {
    use futures_util::StreamExt;

    let mut out = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("read downlink body")?;
        if (out.len() as u64) + (chunk.len() as u64) > max {
            bail!("downlink response exceeded {max} bytes — refusing to buffer in memory");
        }
        out.extend_from_slice(&chunk);
    }
    Ok(bytes::Bytes::from(out))
}
