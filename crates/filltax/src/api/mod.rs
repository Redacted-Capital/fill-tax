//! `filltax api`: the read-only HTTP API and the web app's static files.
//!
//! Reads ClickHouse as the read-only user (`CLICKHOUSE_READER_USER`), with `readonly=1` on
//! every query besides. Answers are cached (`API_CACHE_S`) and at most a few queries run at a
//! time, so visitors can't load the database; they never reach CoinGecko (no key, no credits).
//! An answer past its time is still served at once while a refresh runs behind it, and a
//! background task keeps the pages' default views and recently visited answers fresh, one at a
//! time, so a visitor rarely waits for ClickHouse.

mod sql;

use anyhow::{Context, Result, bail};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderName, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use clickhouse::{Client, Row};
use filltax_core::Config;
use filltax_core::costs::OUTLIER_BPS;
use serde::{Deserialize, Serialize};
use sql::{Agg, By, FillRow, Filter, Outliers, Sort};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

pub struct Args {
    pub listen: SocketAddr,
    pub web_dir: PathBuf,
    pub cache_s: u64,
    pub allow_non_loopback: bool,
}

/// Fewer similar fills than this and the check says the sample is thin.
const MIN_SAMPLE: u64 = 30;
/// A route or venue needs this many fills to be ranked.
const MIN_ROUTE: u64 = 5;
/// Fully split fills needed for a suggested slippage.
const MIN_SLIPPAGE: u64 = 20;
/// The suggested slippage is never below this.
const SLIPPAGE_FLOOR_BPS: f64 = 10.0;
/// Size bands tried around the asked size, narrowest first: [size / f, size * f].
const BANDS: [f64; 3] = [2.0, 4.0, 10.0];
const MAX_CACHE_ENTRIES: usize = 2000;
/// The cache's memory budget: the API runs under a 192 MB cap on a shared host.
const MAX_CACHE_BYTES: usize = 32 << 20;
const QUERY_TIMEOUT: Duration = Duration::from_secs(25);
const NAMES_TTL: Duration = Duration::from_secs(600);
/// Queries the API runs at once for visitors and the background together.
const QUERY_SLOTS: usize = 4;
/// Background refreshes run one request at a time, so visitors keep the other slots.
const BACKGROUND_SLOTS: usize = 1;
/// An answer past its time is still served (and refreshed behind it) for this much longer; after
/// that the visitor waits for a fresh one rather than see old figures.
const STALE_FOR: Duration = Duration::from_secs(3600);
/// How often the background task looks for answers to refresh.
const REFRESH_TICK: Duration = Duration::from_secs(30);
/// The background task keeps answers visited within this long fresh...
const KEEP_VISITED: Duration = Duration::from_secs(6 * 3600);
/// ...up to this many of them, the most recently visited first (besides the default views).
const KEEP_MAX: usize = 100;
/// `/health` drives the "fills to" line in the top bar: cached this long, and never served stale.
const HEALTH_TTL: Duration = Duration::from_secs(60);
/// Browsers may keep an answer this long; the API's own cache answers in milliseconds anyway.
const BROWSER_MAX_AGE: u64 = 60;

/// The requests the web app's pages make with their default settings, exactly as it sends them.
/// They are computed at startup and kept fresh, so the first visitor after a restart or a quiet
/// spell doesn't wait for them. A request the web app stops making just costs a query now and then.
const DEFAULT_VIEWS: [&str; 17] = [
    "/summary?days=7",
    "/tokens",
    "/tokens?days=7",
    "/breakdown?days=7&by=size",
    "/breakdown?days=7&by=route",
    "/breakdown?days=7&by=dex",
    "/breakdown?days=7&by=hour",
    "/breakdown?days=7&by=route&size=lt10",
    "/breakdown?days=7&by=route&size=10",
    "/breakdown?days=7&by=route&size=100",
    "/breakdown?days=7&by=route&size=1k",
    "/breakdown?days=7&by=route&size=10k",
    "/breakdown?days=7&by=route&size=100k",
    "/fills?sort=newest&limit=25&offset=0",
    "/fills?outliers=only&sort=newest&limit=25&offset=0",
    "/sandwiches?days=7",
    "/crosscheck?days=30",
];

tokio::task_local! {
    /// Set while a request is re-run in the background to refresh its cached answer.
    static REFRESHING: ();
}

/// Majors aren't on the watchlist but appear as the other side of fills.
const MAJOR_SYMBOLS: [(&str, &str); 3] = [
    ("So11111111111111111111111111111111111111112", "SOL"),
    ("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", "USDC"),
    ("Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB", "USDT"),
];

pub async fn run(cfg: &Config, args: Args) -> Result<()> {
    if !args.listen.ip().is_loopback() && !args.allow_non_loopback {
        bail!("refusing to listen on {}: use a loopback address behind the HTTPS proxy (or --allow-non-loopback)", args.listen);
    }
    let reader_user = std::env::var("CLICKHOUSE_READER_USER").ok().filter(|v| !v.trim().is_empty());
    let reader_pw = std::env::var("CLICKHOUSE_READER_PASSWORD").ok().filter(|v| !v.trim().is_empty());
    let (user, password) = match (reader_user, reader_pw) {
        (Some(u), Some(p)) => (u.trim().to_string(), p.trim().to_string()),
        _ => {
            tracing::warn!("CLICKHOUSE_READER_USER / CLICKHOUSE_READER_PASSWORD not set: using CLICKHOUSE_USER, read-only per query");
            (cfg.clickhouse_user.clone(), cfg.clickhouse_password.clone())
        }
    };
    let ch = Client::default()
        .with_url(&cfg.clickhouse_url)
        .with_user(&user)
        .with_password(password)
        .with_database(&cfg.clickhouse_database)
        .with_setting("readonly", "1");
    ch.query("SELECT 1").fetch_one::<u8>().await.with_context(|| format!("ClickHouse at {} as {user}", cfg.clickhouse_url))?;

    let app = Arc::new(App::new(ch, Duration::from_secs(args.cache_s)));
    let api = api_routes(app.clone());
    let _ = app.router.set(api.clone());
    tokio::spawn(app.clone().keep_fresh());
    let index = args.web_dir.join("index.html");
    if !index.exists() {
        tracing::warn!("{} is missing: build the web app (cd web && npm ci && npm run build); serving the API only", index.display());
    }
    let header = |name: &'static str, value: &'static str| {
        SetResponseHeaderLayer::if_not_present(HeaderName::from_static(name), HeaderValue::from_static(value))
    };
    let router = web_routes(&args.web_dir)
        .nest("/api", api)
        .layer(header("x-content-type-options", "nosniff"))
        .layer(header("referrer-policy", "strict-origin-when-cross-origin"))
        .layer(header("x-frame-options", "DENY"))
        .layer(header(
            "content-security-policy",
            "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; font-src 'self' data:; \
             connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'",
        ));
    let listener = tokio::net::TcpListener::bind(args.listen).await.with_context(|| format!("listen on {}", args.listen))?;
    tracing::info!(listen = %args.listen, user, web = %args.web_dir.display(), "api up");
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn api_routes(app: Arc<App>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/summary", get(summary))
        .route("/tokens", get(tokens))
        .route("/token/{mint}", get(token))
        .route("/breakdown", get(breakdown))
        .route("/fills", get(fills))
        .route("/check", get(check))
        .route("/sandwiches", get(sandwiches))
        .route("/crosscheck", get(crosscheck))
        .fallback(|| async { ApiError::NotFound("no such endpoint".into()) })
        .with_state(app)
}

/// The web app's files: built files under `/assets` (a missing one is a plain 404, never the
/// page), and `index.html` for every other path, since the app does its own routing.
fn web_routes(web_dir: &std::path::Path) -> Router {
    let index = web_dir.join("index.html");
    Router::new()
        .nest_service("/assets", ServeDir::new(web_dir.join("assets")))
        .fallback_service(ServeDir::new(web_dir).fallback(ServeFile::new(index)))
        .layer(axum::middleware::from_fn(web_cache))
}

/// Cache rules for the web app's files, which Cloudflare and browsers follow. Built files under
/// `/assets` have a content hash in their name and never change, so they may be kept a year. The
/// page itself is checked again on every load, so a deploy reaches visitors at once. A miss is
/// never kept: Cloudflare otherwise holds a 404 at its edge and has browsers keep it for hours,
/// which leaves the page without its icons or code long after the file is back.
async fn web_cache(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let assets = req.uri().path().starts_with("/assets/");
    let mut res = next.run(req).await;
    let ok = res.status().is_success() || res.status() == StatusCode::NOT_MODIFIED;
    let rule = match (ok, assets) {
        (false, _) => "no-store",
        (true, true) => "public, max-age=31536000, immutable",
        (true, false) => "no-cache",
    };
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(rule));
    res
}

struct App {
    ch: Client,
    cache: Mutex<HashMap<String, Entry>>,
    cache_ttl: Duration,
    gate: Semaphore,
    names: Mutex<Option<(Instant, Arc<Names>)>>,
    /// The API's own routes, so a request can be re-run in the background.
    router: OnceLock<Router>,
    /// Requests being re-run in the background now.
    refreshing: Mutex<HashSet<String>>,
    background: Semaphore,
}

/// A cached answer.
struct Entry {
    body: Bytes,
    /// When it was computed.
    made: Instant,
    /// When a visitor last asked for it.
    visited: Instant,
    /// Whether it may be served past its time and refreshed in the background.
    keep: bool,
}

type Shared = State<Arc<App>>;

enum ApiError {
    Bad(String),
    NotFound(String),
    Timeout,
    Internal(anyhow::Error),
}

impl From<clickhouse::error::Error> for ApiError {
    fn from(e: clickhouse::error::Error) -> Self {
        ApiError::Internal(e.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, msg) = match self {
            ApiError::Bad(m) => (StatusCode::BAD_REQUEST, m),
            ApiError::NotFound(m) => (StatusCode::NOT_FOUND, m),
            ApiError::Timeout => (StatusCode::SERVICE_UNAVAILABLE, "the query took too long; try a shorter window".into()),
            ApiError::Internal(e) => {
                tracing::warn!("api query failed: {e:#}");
                (StatusCode::INTERNAL_SERVER_ERROR, "query failed".into())
            }
        };
        (status, Json(serde_json::json!({ "error": msg }))).into_response()
    }
}

impl App {
    fn new(ch: Client, cache_ttl: Duration) -> Self {
        App {
            ch,
            cache: Mutex::new(HashMap::new()),
            cache_ttl,
            gate: Semaphore::new(QUERY_SLOTS),
            names: Mutex::new(None),
            router: OnceLock::new(),
            refreshing: Mutex::new(HashSet::new()),
            background: Semaphore::new(BACKGROUND_SLOTS),
        }
    }

    /// The cached answer for `key` if it may be served, and whether it is still within `ttl`.
    fn lookup(&self, key: &str, ttl: Duration, stale_for: Duration) -> Option<(Bytes, bool)> {
        let mut m = self.cache.lock().unwrap();
        let e = m.get_mut(key)?;
        let age = e.made.elapsed();
        if age >= ttl + stale_for {
            return None;
        }
        e.visited = Instant::now();
        Some((e.body.clone(), age < ttl))
    }

    fn store(&self, key: String, body: Bytes, keep: bool) {
        if body.len() > MAX_CACHE_BYTES / 8 {
            return;
        }
        let mut m = self.cache.lock().unwrap();
        // a background refresh keeps the time of the last visit
        let visited = m.remove(&key).map_or_else(Instant::now, |e| e.visited);
        let mut bytes: usize = m.values().map(|e| e.body.len()).sum();
        if m.len() >= MAX_CACHE_ENTRIES || bytes + body.len() > MAX_CACHE_BYTES {
            // make room: drop the answers visited longest ago, down to 90% of the budget
            let mut by_visit: Vec<(Instant, String)> = m.iter().map(|(k, e)| (e.visited, k.clone())).collect();
            by_visit.sort();
            for (_, k) in by_visit {
                if m.len() < MAX_CACHE_ENTRIES * 9 / 10 && bytes + body.len() <= MAX_CACHE_BYTES * 9 / 10 {
                    break;
                }
                if let Some(e) = m.remove(&k) {
                    bytes -= e.body.len();
                }
            }
        }
        m.insert(key, Entry { body, made: Instant::now(), visited, keep });
    }

    /// Serve `uri` from the cache, or run `f` (one of a few at a time) and cache its JSON. An
    /// answer past its time is served as it is while a refresh runs in the background.
    async fn serve<T, F>(self: &Arc<Self>, uri: &Uri, f: F) -> Result<Response, ApiError>
    where
        T: Serialize,
        F: Future<Output = Result<T, ApiError>>,
    {
        self.serve_with(uri, self.cache_ttl, STALE_FOR, f).await
    }

    /// Like `serve`, but the answer is never older than `ttl`.
    async fn serve_live<T, F>(self: &Arc<Self>, uri: &Uri, ttl: Duration, f: F) -> Result<Response, ApiError>
    where
        T: Serialize,
        F: Future<Output = Result<T, ApiError>>,
    {
        self.serve_with(uri, ttl, Duration::ZERO, f).await
    }

    async fn serve_with<T, F>(self: &Arc<Self>, uri: &Uri, ttl: Duration, stale_for: Duration, f: F) -> Result<Response, ApiError>
    where
        T: Serialize,
        F: Future<Output = Result<T, ApiError>>,
    {
        let key = uri.to_string();
        let keep = !stale_for.is_zero();
        // a background refresh always runs the query
        let refreshing = REFRESHING.try_with(|_| ()).is_ok();
        let hit = if refreshing { None } else { self.lookup(&key, ttl, stale_for) };
        let body = match hit {
            Some((b, fresh)) => {
                if !fresh {
                    self.refresh_later(key);
                }
                b
            }
            None => {
                let _permit = self.gate.acquire().await.map_err(|e| ApiError::Internal(e.into()))?;
                // another request may have filled it while this one waited
                match if refreshing { None } else { self.lookup(&key, ttl, Duration::ZERO) } {
                    Some((b, _)) => b,
                    None => {
                        let v = tokio::time::timeout(QUERY_TIMEOUT, f).await.map_err(|_| ApiError::Timeout)??;
                        let b = Bytes::from(serde_json::to_vec(&v).map_err(|e| ApiError::Internal(e.into()))?);
                        self.store(key, b.clone(), keep);
                        b
                    }
                }
            }
        };
        let max_age = format!("public, max-age={}", ttl.as_secs().min(BROWSER_MAX_AGE));
        Ok((
            [
                (header::CONTENT_TYPE, HeaderValue::from_static("application/json")),
                (header::CACHE_CONTROL, HeaderValue::from_str(&max_age).unwrap()),
            ],
            body,
        )
            .into_response())
    }

    /// Refresh `key` in the background, unless that's already under way.
    fn refresh_later(self: &Arc<Self>, key: String) {
        let app = self.clone();
        tokio::spawn(async move { app.refresh(key).await });
    }

    /// Re-run the request `key` (one background request at a time), which replaces its cached answer.
    async fn refresh(&self, key: String) {
        if !self.refreshing.lock().unwrap().insert(key.clone()) {
            return;
        }
        // removes `key` from `refreshing` however this ends
        struct Done<'a>(&'a App, &'a str);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.refreshing.lock().unwrap().remove(self.1);
            }
        }
        let _done = Done(self, &key);
        let (Some(router), Ok(_slot)) = (self.router.get().cloned(), self.background.acquire().await) else {
            return;
        };
        let Ok(req) = axum::http::Request::get(key.as_str()).body(axum::body::Body::empty()) else {
            return;
        };
        let Ok(res) = REFRESHING.scope((), router.oneshot(req)).await;
        if !res.status().is_success() {
            tracing::warn!(key, status = %res.status(), "background refresh failed");
        }
    }

    /// Keep the default views, and the answers visitors asked for lately, fresh: refresh each a
    /// little before its time is up, oldest first, one at a time.
    async fn keep_fresh(self: Arc<Self>) {
        loop {
            for key in self.due() {
                self.refresh(key).await;
            }
            tokio::time::sleep(REFRESH_TICK).await;
        }
    }

    /// The answers to refresh now, oldest first: default views not cached yet, then cached ones
    /// within a tick of their time.
    fn due(&self) -> Vec<String> {
        let soon = self.cache_ttl.saturating_sub(REFRESH_TICK);
        let m = self.cache.lock().unwrap();
        let mut visited: Vec<(&String, &Entry)> =
            m.iter().filter(|(k, e)| e.keep && !DEFAULT_VIEWS.contains(&k.as_str()) && e.visited.elapsed() < KEEP_VISITED).collect();
        visited.sort_by_key(|(_, e)| std::cmp::Reverse(e.visited));
        visited.truncate(KEEP_MAX);
        let mut due: Vec<(Option<Instant>, String)> = DEFAULT_VIEWS
            .iter()
            .map(|k| (m.get(*k).map(|e| e.made), k.to_string()))
            .chain(visited.into_iter().map(|(k, e)| (Some(e.made), k.clone())))
            .filter(|(made, _)| made.is_none_or(|t| t.elapsed() >= soon))
            .collect();
        due.sort();
        due.into_iter().map(|(_, k)| k).collect()
    }

    async fn names(&self) -> Result<Arc<Names>, ApiError> {
        if let Some((t, n)) = self.names.lock().unwrap().as_ref()
            && t.elapsed() < NAMES_TTL
        {
            return Ok(n.clone());
        }
        let rows: Vec<TokenInfo> = self
            .ch
            .query(
                "SELECT mint, symbol, name, grp, cg_id, liquidity_usd, volume_24h_usd, top_pool, as_of FROM watchlist \
                 ORDER BY as_of DESC LIMIT 1 BY mint",
            )
            .fetch_all()
            .await?;
        let latest = rows.iter().map(|r| r.as_of).max().unwrap_or(0);
        let n = Arc::new(Names { latest, by_mint: rows.into_iter().map(|r| (r.mint.clone(), r)).collect() });
        *self.names.lock().unwrap() = Some((Instant::now(), n.clone()));
        Ok(n)
    }
}

#[derive(Clone, Debug, Row, Serialize, Deserialize)]
struct TokenInfo {
    mint: String,
    symbol: String,
    name: String,
    grp: String,
    cg_id: String,
    liquidity_usd: f64,
    volume_24h_usd: f64,
    top_pool: String,
    as_of: u32,
}

struct Names {
    /// The latest watchlist's `as_of`.
    latest: u32,
    by_mint: HashMap<String, TokenInfo>,
}

/// A token as shown: watchlist facts (from CoinGecko) when we have them.
#[derive(Clone, Debug, Serialize)]
struct TokenOut {
    mint: String,
    symbol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    info: Option<TokenInfo>,
    on_watchlist: bool,
}

impl Names {
    fn symbol(&self, mint: &str) -> String {
        if let Some(t) = self.by_mint.get(mint) {
            return t.symbol.clone();
        }
        MAJOR_SYMBOLS.iter().find(|(m, _)| *m == mint).map_or_else(|| format!("{}…", &mint[..mint.len().min(6)]), |(_, s)| s.to_string())
    }

    fn token(&self, mint: &str) -> TokenOut {
        let info = self.by_mint.get(mint).cloned();
        TokenOut {
            mint: mint.to_string(),
            symbol: self.symbol(mint),
            on_watchlist: info.as_ref().is_some_and(|i| i.as_of == self.latest),
            info,
        }
    }
}

fn bad(e: String) -> ApiError {
    ApiError::Bad(e)
}

async fn agg_rows(app: &App, key: &str, f: &Filter) -> Result<Vec<Agg>, ApiError> {
    let w = f.to_where().map_err(bad)?;
    Ok(w.bind(app.ch.query(&sql::agg_sql(key, &w))).fetch_all().await?)
}

async fn agg_one(app: &App, f: &Filter) -> Result<Option<Agg>, ApiError> {
    Ok(agg_rows(app, "''", f).await?.into_iter().next())
}

async fn count(app: &App, f: &Filter) -> Result<u64, ApiError> {
    let w = f.to_where().map_err(bad)?;
    Ok(w.bind(app.ch.query(&format!("SELECT count() FROM fill_costs FINAL WHERE {}", w.sql))).fetch_one().await?)
}

// ---- health -------------------------------------------------------------------------------

#[derive(Debug, Row, Serialize, Deserialize)]
struct Freshness {
    last_block: u32,
    last_price: u32,
    last_costs: u32,
    last_fill: u32,
    watchlist_as_of: u32,
    watchlist_tokens: u64,
}

async fn freshness(app: &App) -> Result<Freshness, ApiError> {
    Ok(app
        .ch
        .query(
            "SELECT toUInt32(ifNull((SELECT max(block_time) FROM blocks), 0)) AS last_block, \
             toUInt32(ifNull((SELECT max(ts) FROM prices), 0)) AS last_price, \
             toUInt32(ifNull((SELECT max(computed_at) FROM fill_costs), 0)) AS last_costs, \
             toUInt32(ifNull((SELECT max(block_time) FROM fill_costs), 0)) AS last_fill, \
             toUInt32(ifNull((SELECT max(as_of) FROM watchlist), 0)) AS watchlist_as_of, \
             toUInt64(ifNull((SELECT count() FROM watchlist WHERE as_of = (SELECT max(as_of) FROM watchlist)), 0)) AS watchlist_tokens",
        )
        .fetch_one()
        .await?)
}

#[derive(Serialize)]
struct HealthOut {
    now: u32,
    freshness: Freshness,
}

async fn health(State(app): Shared, uri: Uri) -> Result<Response, ApiError> {
    app.serve_live(&uri, HEALTH_TTL, async { Ok(HealthOut { now: now(), freshness: freshness(&app).await? }) }).await
}

fn now() -> u32 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as u32)
}

// ---- summary ------------------------------------------------------------------------------

#[derive(Serialize)]
struct SummaryOut {
    days: u32,
    now: u32,
    outlier_bps: f64,
    all: Option<Agg>,
    outliers: u64,
    tokens: u64,
    sandwiches: u64,
    victim_loss_usd: f64,
    freshness: Freshness,
}

async fn summary(State(app): Shared, uri: Uri, Query(f): Query<Filter>) -> Result<Response, ApiError> {
    app.serve(&uri, async {
        let days = f.days();
        let only = Filter { outliers: Outliers::Only, ..f.clone() };
        let w = f.to_where().map_err(bad)?;
        let (all, outliers, tokens, (sandwiches, victim_loss_usd), freshness) = tokio::try_join!(
            agg_one(&app, &f),
            count(&app, &only),
            async {
                let q = w.bind(app.ch.query(&format!("SELECT uniq(token) FROM fill_costs FINAL WHERE {}", w.sql)));
                Ok::<u64, ApiError>(q.fetch_one().await?)
            },
            async {
                let sql = format!(
                    "SELECT count(), sum(ifNull(victim_loss_usd, 0)) FROM sandwiches FINAL WHERE block_time >= now() - INTERVAL {days} DAY"
                );
                Ok::<(u64, f64), ApiError>(app.ch.query(&sql).fetch_one().await?)
            },
            freshness(&app),
        )?;
        Ok(SummaryOut { days, now: now(), outlier_bps: OUTLIER_BPS, all, outliers, tokens, sandwiches, victim_loss_usd, freshness })
    })
    .await
}

// ---- tokens -------------------------------------------------------------------------------

#[derive(Serialize)]
struct TokenAgg {
    token: TokenOut,
    #[serde(flatten)]
    agg: Agg,
}

#[derive(Serialize)]
struct TokensOut {
    days: u32,
    tokens: Vec<TokenAgg>,
}

async fn tokens(State(app): Shared, uri: Uri, Query(f): Query<Filter>) -> Result<Response, ApiError> {
    app.serve(&uri, async {
        let (rows, names) = tokio::try_join!(agg_rows(&app, "token", &f), app.names())?;
        let tokens = rows.into_iter().map(|agg| TokenAgg { token: names.token(&agg.key), agg }).collect();
        Ok(TokensOut { days: f.days(), tokens })
    })
    .await
}

#[derive(Debug, Row, Serialize, Deserialize)]
struct PriceRow {
    price_usd: f64,
    ts: u32,
    source: String,
}

#[derive(Serialize)]
struct TokenPageOut {
    days: u32,
    token: TokenOut,
    price: Option<PriceRow>,
    all: Option<Agg>,
    outliers: u64,
}

async fn token(State(app): Shared, uri: Uri, Path(mint): Path<String>, Query(f): Query<Filter>) -> Result<Response, ApiError> {
    if !sql::is_mint(&mint) {
        return Err(bad("not a mint address".into()));
    }
    app.serve(&uri, async {
        let f = Filter { token: Some(mint.clone()), ..f };
        let only = Filter { outliers: Outliers::Only, ..f.clone() };
        let price = async {
            let q = app.ch.query("SELECT price_usd, ts, source FROM prices WHERE mint = ? ORDER BY ts DESC LIMIT 1").bind(mint.as_str());
            Ok::<_, ApiError>(q.fetch_optional::<PriceRow>().await?)
        };
        let (all, outliers, price, names) = tokio::try_join!(agg_one(&app, &f), count(&app, &only), price, app.names())?;
        Ok(TokenPageOut { days: f.days(), token: names.token(&mint), price, all, outliers })
    })
    .await
}

// ---- breakdown ----------------------------------------------------------------------------

#[derive(Deserialize)]
struct ByQuery {
    by: By,
}

#[derive(Serialize)]
struct Group {
    label: String,
    #[serde(flatten)]
    agg: Agg,
}

#[derive(Serialize)]
struct BreakdownOut {
    days: u32,
    by: &'static str,
    groups: Vec<Group>,
}

async fn breakdown(State(app): Shared, uri: Uri, Query(b): Query<ByQuery>, Query(f): Query<Filter>) -> Result<Response, ApiError> {
    app.serve(&uri, async {
        let mut rows = agg_rows(&app, &b.by.expr(), &f).await?;
        let order = |k: &str| -> i64 {
            match b.by {
                By::Size => sql::SIZES.iter().position(|s| s.0 == k).map_or(99, |p| p as i64),
                By::Hour => k.parse().unwrap_or(99),
                _ => 0,
            }
        };
        rows.sort_by_key(|r| order(&r.key));
        if matches!(b.by, By::Route | By::Dex) {
            rows.sort_by_key(|r| std::cmp::Reverse(r.fills));
        }
        let label = |k: &str| match b.by {
            By::Size => sql::SIZES.iter().find(|s| s.0 == k).map_or(k.to_string(), |s| s.1.to_string()),
            By::Hour => format!("{k:0>2}:00 UTC"),
            _ => k.to_string(),
        };
        let by = match b.by {
            By::Size => "size",
            By::Route => "route",
            By::Dex => "dex",
            By::Hour => "hour",
            By::Side => "side",
            By::Day => "day",
        };
        Ok(BreakdownOut { days: f.days(), by, groups: rows.into_iter().map(|agg| Group { label: label(&agg.key), agg }).collect() })
    })
    .await
}

// ---- fills --------------------------------------------------------------------------------

#[derive(Deserialize)]
struct PageQuery {
    #[serde(default)]
    sort: Sort,
    limit: Option<u32>,
    offset: Option<u32>,
}

#[derive(Serialize)]
struct FillOut {
    symbol: String,
    given_symbol: String,
    received_symbol: String,
    #[serde(flatten)]
    row: FillRow,
}

#[derive(Serialize)]
struct FillsOut {
    days: u32,
    total: u64,
    limit: u32,
    offset: u32,
    fills: Vec<FillOut>,
}

async fn fills(State(app): Shared, uri: Uri, Query(p): Query<PageQuery>, Query(f): Query<Filter>) -> Result<Response, ApiError> {
    let limit = p.limit.unwrap_or(50).clamp(1, 200);
    let offset = p.offset.unwrap_or(0);
    if offset > 10_000 {
        return Err(bad("offset must be at most 10000".into()));
    }
    app.serve(&uri, async {
        let w = f.to_where().map_err(bad)?;
        let sql = format!(
            "SELECT {} FROM fill_costs FINAL WHERE {} ORDER BY {} LIMIT {limit} OFFSET {offset}",
            sql::FILL_COLUMNS,
            w.sql,
            p.sort.order_by()
        );
        let rows = async { Ok::<Vec<FillRow>, ApiError>(w.bind(app.ch.query(&sql)).fetch_all().await?) };
        let (rows, total, names) = tokio::try_join!(rows, count(&app, &f), app.names())?;
        let fills = rows
            .into_iter()
            .map(|row| FillOut {
                symbol: names.symbol(&row.token),
                given_symbol: names.symbol(&row.mint_given),
                received_symbol: names.symbol(&row.mint_received),
                row,
            })
            .collect();
        Ok(FillsOut { days: f.days(), total, limit, offset, fills })
    })
    .await
}

// ---- pre-trade check ----------------------------------------------------------------------

#[derive(Deserialize)]
struct CheckQuery {
    token: String,
    usd: f64,
    side: Option<String>,
    days: Option<u32>,
}

#[derive(Clone, Serialize)]
struct Band {
    /// Fills between usd / factor and usd * factor; None means every size.
    factor: Option<f64>,
    min_usd: Option<f64>,
    max_usd: Option<f64>,
    fills: u64,
}

#[derive(Serialize)]
struct Slippage {
    /// Fully split fills in the band (no unpriced leg).
    fills: u64,
    /// fee + impact + sandwich loss, bps, at p50 and p90
    p50: Option<f64>,
    p90: Option<f64>,
    /// p90 - p50 rounded up to 5 bps, at least SLIPPAGE_FLOOR_BPS; None below MIN_SLIPPAGE fills.
    suggested_bps: Option<f64>,
}

#[derive(Serialize)]
struct SandwichStats {
    band_fills: u64,
    band_sandwiched: u64,
    token_fills: u64,
    token_sandwiched: u64,
    /// Median sandwich loss of the token's sandwiched fills, bps.
    median_loss_bps: Option<f64>,
}

#[derive(Serialize)]
struct Thresholds {
    min_sample: u64,
    min_route: u64,
    min_slippage: u64,
    slippage_floor_bps: f64,
    outlier_bps: f64,
}

#[derive(Serialize)]
struct CheckOut {
    token: TokenOut,
    alternatives: Vec<TokenOut>,
    usd: f64,
    side: Option<String>,
    days: u32,
    /// Band counts tried, narrowest first, then every size.
    bands: Vec<Band>,
    band: Band,
    sample: Option<Agg>,
    all_sizes: Option<Agg>,
    routes: Vec<Agg>,
    venues: Vec<Agg>,
    cheapest_route: Option<String>,
    cheapest_venue: Option<String>,
    slippage: Slippage,
    sandwich: SandwichStats,
    thresholds: Thresholds,
}

#[derive(Row, Deserialize)]
struct BandCounts {
    in_band: Vec<u64>,
    every: u64,
}

#[derive(Row, Deserialize)]
struct SlipRow {
    n: u64,
    q: Vec<f64>,
}

/// The option with the lowest median all-in cost, among at least two with MIN_ROUTE fills.
fn cheapest(rows: &[Agg]) -> Option<String> {
    let ranked: Vec<&Agg> = rows.iter().filter(|r| r.fills >= MIN_ROUTE && r.all_in_q.first().is_some_and(|v| v.is_finite())).collect();
    if ranked.len() < 2 {
        return None;
    }
    ranked.into_iter().min_by(|a, b| a.all_in_q[0].total_cmp(&b.all_in_q[0])).map(|r| r.key.clone())
}

async fn check(State(app): Shared, uri: Uri, Query(q): Query<CheckQuery>) -> Result<Response, ApiError> {
    if !(q.usd.is_finite() && q.usd > 0.0 && q.usd <= 1e8) {
        return Err(bad("usd must be a size in USD between 0 and 100,000,000".into()));
    }
    app.serve(&uri, async {
        let names = app.names().await?;
        let base = Filter { days: q.days, side: q.side.clone(), ..Default::default() };
        // the token: a mint, or a symbol on the watchlist (the most traded one if several)
        let wanted = q.token.trim().trim_start_matches('$');
        let mut candidates: Vec<String> = if sql::is_mint(wanted) {
            vec![wanted.to_string()]
        } else {
            names.by_mint.values().filter(|t| t.symbol.eq_ignore_ascii_case(wanted)).map(|t| t.mint.clone()).collect()
        };
        if candidates.is_empty() {
            return Err(ApiError::NotFound(format!("no token {wanted:?} on the watchlist")));
        }
        if candidates.len() > 1 {
            let w = base.to_where().map_err(bad)?;
            let sql = format!("SELECT token, count() FROM fill_costs FINAL WHERE {} AND token IN ? GROUP BY token", w.sql);
            let counts: Vec<(String, u64)> = w.bind(app.ch.query(&sql)).bind(&candidates).fetch_all().await?;
            let n = |m: &String| counts.iter().find(|(t, _)| t == m).map_or(0, |(_, c)| *c);
            candidates.sort_by_key(|m| std::cmp::Reverse(n(m)));
        }
        let mint = candidates.remove(0);
        let base = Filter { token: Some(mint.clone()), ..base };
        let w = base.to_where().map_err(bad)?;

        // how many fills of each size band, narrowest first
        let bounds: Vec<(f64, f64)> = BANDS.iter().map(|f| (q.usd / f, q.usd * f)).collect();
        let cols: Vec<String> = bounds.iter().map(|(lo, hi)| format!("countIf(notional_usd BETWEEN {lo} AND {hi})")).collect();
        let sql = format!("SELECT [{}] AS in_band, count() AS every FROM fill_costs FINAL WHERE {}", cols.join(", "), w.sql);
        let BandCounts { in_band, every } = w.bind(app.ch.query(&sql)).fetch_one().await?;
        let mut bands: Vec<Band> = BANDS
            .iter()
            .zip(&bounds)
            .zip(&in_band)
            .map(|((f, (lo, hi)), n)| Band { factor: Some(*f), min_usd: Some(*lo), max_usd: Some(*hi), fills: *n })
            .collect();
        bands.push(Band { factor: None, min_usd: None, max_usd: None, fills: every });
        // the narrowest band with a full sample; else the widest band with a few fills; else all
        let pick = bands
            .iter()
            .position(|b| b.factor.is_some() && b.fills >= MIN_SAMPLE)
            .or_else(|| (bands[BANDS.len() - 1].fills >= MIN_ROUTE).then_some(BANDS.len() - 1))
            .unwrap_or(BANDS.len());
        let chosen = &bands[pick];
        let band_filter = Filter { min_usd: chosen.min_usd, max_usd: chosen.max_usd, ..base.clone() };
        let wb = band_filter.to_where().map_err(bad)?;

        let slip = async {
            let sql = format!(
                "SELECT count() AS n, quantiles(0.5, 0.9)(fee_impact_bps + sandwich_bps) AS q FROM fill_costs FINAL \
                 WHERE {} AND unpriced_legs = 0",
                wb.sql
            );
            let r: SlipRow = wb.bind(app.ch.query(&sql)).fetch_one().await?;
            Ok::<(u64, Vec<f64>), ApiError>((r.n, r.q))
        };
        let sw = async {
            let sql = format!("SELECT medianIf(sandwich_bps, sandwiched) FROM fill_costs FINAL WHERE {}", w.sql);
            Ok::<f64, ApiError>(w.bind(app.ch.query(&sql)).fetch_one().await?)
        };
        let (sample, all_sizes, routes, venues, (n_split, sq), loss) = tokio::try_join!(
            agg_one(&app, &band_filter),
            agg_one(&app, &base),
            agg_rows(&app, "toString(route)", &band_filter),
            agg_rows(&app, sql::PATH_EXPR, &band_filter),
            slip,
            sw,
        )?;
        let finite = |v: Option<&f64>| v.copied().filter(|x| x.is_finite());
        let (p50, p90) = (finite(sq.first()), finite(sq.get(1)));
        let suggested_bps = match (p50, p90) {
            (Some(a), Some(b)) if n_split >= MIN_SLIPPAGE => Some((((b - a) / 5.0).ceil() * 5.0).max(SLIPPAGE_FLOOR_BPS)),
            _ => None,
        };
        let sandwich = SandwichStats {
            band_fills: sample.as_ref().map_or(0, |a| a.fills),
            band_sandwiched: sample.as_ref().map_or(0, |a| a.sandwiched_fills),
            token_fills: all_sizes.as_ref().map_or(0, |a| a.fills),
            token_sandwiched: all_sizes.as_ref().map_or(0, |a| a.sandwiched_fills),
            median_loss_bps: Some(loss).filter(|x| x.is_finite()),
        };
        let mut routes = routes;
        routes.sort_by_key(|r| std::cmp::Reverse(r.fills));
        let mut venues = venues;
        venues.sort_by_key(|r| std::cmp::Reverse(r.fills));
        venues.truncate(12);
        Ok(CheckOut {
            token: names.token(&mint),
            alternatives: candidates.iter().map(|m| names.token(m)).collect(),
            usd: q.usd,
            side: base.side.clone(),
            days: base.days(),
            band: chosen.clone(),
            cheapest_route: cheapest(&routes),
            cheapest_venue: cheapest(&venues),
            bands,
            sample,
            all_sizes,
            routes,
            venues,
            slippage: Slippage { fills: n_split, p50, p90, suggested_bps },
            sandwich,
            thresholds: Thresholds {
                min_sample: MIN_SAMPLE,
                min_route: MIN_ROUTE,
                min_slippage: MIN_SLIPPAGE,
                slippage_floor_bps: SLIPPAGE_FLOOR_BPS,
                outlier_bps: OUTLIER_BPS,
            },
        })
    })
    .await
}

// ---- sandwiches ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct SandwichQuery {
    days: Option<u32>,
    token: Option<String>,
    limit: Option<u32>,
}

#[derive(Debug, Row, Serialize, Deserialize)]
struct SandwichRow {
    block_time: u32,
    slot: u64,
    pool: String,
    dex: String,
    attacker: String,
    front_signature: String,
    back_signature: String,
    victim_signatures: Vec<String>,
    mint_in: String,
    mint_out: String,
    front_move_bps: Option<f64>,
    victim_loss_usd: Option<f64>,
}

#[derive(Serialize)]
struct SandwichOut {
    symbol_in: String,
    symbol_out: String,
    #[serde(flatten)]
    row: SandwichRow,
}

#[derive(Serialize)]
struct SandwichesOut {
    days: u32,
    total: u64,
    victim_loss_usd: f64,
    sandwiches: Vec<SandwichOut>,
}

async fn sandwiches(State(app): Shared, uri: Uri, Query(q): Query<SandwichQuery>) -> Result<Response, ApiError> {
    let days = q.days.unwrap_or(sql::DEFAULT_DAYS);
    if !(1..=sql::MAX_DAYS).contains(&days) {
        return Err(bad(format!("days must be 1 to {}", sql::MAX_DAYS)));
    }
    if q.token.as_deref().is_some_and(|t| !sql::is_mint(t)) {
        return Err(bad("token must be a mint address".into()));
    }
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    app.serve(&uri, async {
        let mut cond = format!("block_time >= now() - INTERVAL {days} DAY");
        if q.token.is_some() {
            cond.push_str(" AND (mint_in = ? OR mint_out = ?)");
        }
        let bind = |mut query: clickhouse::query::Query| {
            if let Some(t) = &q.token {
                query = query.bind(t.as_str()).bind(t.as_str());
            }
            query
        };
        let rows_sql = format!(
            "SELECT block_time, slot, pool, dex, attacker, front_signature, back_signature, victim_signatures, mint_in, mint_out, \
             front_move_bps, victim_loss_usd FROM sandwiches FINAL WHERE {cond} \
             ORDER BY block_time DESC, slot DESC LIMIT {limit}"
        );
        let totals_sql = format!("SELECT count(), sum(ifNull(victim_loss_usd, 0)) FROM sandwiches FINAL WHERE {cond}");
        let rows = async { Ok::<Vec<SandwichRow>, ApiError>(bind(app.ch.query(&rows_sql)).fetch_all().await?) };
        let totals = async { Ok::<(u64, f64), ApiError>(bind(app.ch.query(&totals_sql)).fetch_one().await?) };
        let (rows, (total, victim_loss_usd), names) = tokio::try_join!(rows, totals, app.names())?;
        let sandwiches = rows
            .into_iter()
            .map(|row| SandwichOut { symbol_in: names.symbol(&row.mint_in), symbol_out: names.symbol(&row.mint_out), row })
            .collect();
        Ok(SandwichesOut { days, total, victim_loss_usd, sandwiches })
    })
    .await
}

// ---- cross-check --------------------------------------------------------------------------

#[derive(Deserialize)]
struct DaysQuery {
    days: Option<u32>,
}

#[derive(Debug, Row, Serialize, Deserialize)]
struct CrossRow {
    day_text: String,
    pool: String,
    dex: String,
    base_mint: String,
    quote_mint: String,
    window_start: u32,
    window_end: u32,
    cg_trades: u32,
    cg_matched: u32,
    our_legs: u32,
    our_matched: u32,
    amount_gap_bps_median: Option<f64>,
    amount_gap_bps_p90: Option<f64>,
    plan: String,
}

#[derive(Row, Deserialize)]
struct PoolMints {
    pool: String,
    a: String,
    b: String,
}

#[derive(Serialize)]
struct CrossOut {
    /// Base/quote symbols.
    pair: String,
    #[serde(flatten)]
    row: CrossRow,
}

#[derive(Default, Serialize)]
struct CrossDay {
    day: String,
    pools: u32,
    cg_trades: u64,
    cg_matched: u64,
    our_legs: u64,
    our_matched: u64,
    /// Median over pools of each pool's median amount gap.
    amount_gap_bps_median: Option<f64>,
}

#[derive(Serialize)]
struct CrosscheckOut {
    days: u32,
    by_day: Vec<CrossDay>,
    pools: Vec<CrossOut>,
}

async fn crosscheck(State(app): Shared, uri: Uri, Query(q): Query<DaysQuery>) -> Result<Response, ApiError> {
    let days = q.days.unwrap_or(sql::MAX_DAYS);
    if !(1..=sql::MAX_DAYS).contains(&days) {
        return Err(bad(format!("days must be 1 to {}", sql::MAX_DAYS)));
    }
    app.serve(&uri, async {
        let sql = format!(
            "SELECT toString(c.day) AS day_text, c.pool, c.dex, p.base_mint, p.quote_mint, c.window_start, c.window_end, c.cg_trades, \
             c.cg_matched, c.our_legs, c.our_matched, c.amount_gap_bps_median, c.amount_gap_bps_p90, c.plan \
             FROM cross_check_daily AS c FINAL \
             LEFT JOIN (SELECT pool, base_mint, quote_mint FROM watch_pools ORDER BY as_of DESC LIMIT 1 BY pool) AS p ON c.pool = p.pool \
             WHERE c.day >= today() - {days} ORDER BY c.day DESC, c.cg_trades DESC"
        );
        let rows = async { Ok::<Vec<CrossRow>, ApiError>(app.ch.query(&sql).fetch_all().await?) };
        let (mut rows, names) = tokio::try_join!(rows, app.names())?;
        // pools the stream doesn't subscribe to by address aren't in watch_pools: take their
        // mints from the captured swaps instead
        let missing: Vec<&str> = rows.iter().filter(|r| r.base_mint.is_empty()).map(|r| r.pool.as_str()).collect();
        if !missing.is_empty() {
            let q = app.ch.query("SELECT pool, any(mint_in) AS a, any(mint_out) AS b FROM swap_legs WHERE pool IN ? GROUP BY pool");
            let found: Vec<PoolMints> = q.bind(&missing).fetch_all().await?;
            // the base is the watchlist token if just one side is on it, else the non-major
            let rank = |m: &str| match () {
                _ if names.by_mint.contains_key(m) => 0,
                _ if !filltax_decode::programs::MAJORS.contains(&m) => 1,
                _ => 2,
            };
            for r in rows.iter_mut().filter(|r| r.base_mint.is_empty()) {
                if let Some(p) = found.iter().find(|p| p.pool == r.pool) {
                    let (base, quote) = if rank(&p.b) < rank(&p.a) { (&p.b, &p.a) } else { (&p.a, &p.b) };
                    (r.base_mint, r.quote_mint) = (base.clone(), quote.clone());
                }
            }
        }
        let mut by_day: Vec<CrossDay> = Vec::new();
        let mut gaps: HashMap<String, Vec<f64>> = HashMap::new();
        for r in &rows {
            if by_day.last().is_none_or(|d| d.day != r.day_text) {
                by_day.push(CrossDay { day: r.day_text.clone(), ..Default::default() });
            }
            let d = by_day.last_mut().unwrap();
            d.pools += 1;
            d.cg_trades += u64::from(r.cg_trades);
            d.cg_matched += u64::from(r.cg_matched);
            d.our_legs += u64::from(r.our_legs);
            d.our_matched += u64::from(r.our_matched);
            if let Some(g) = r.amount_gap_bps_median {
                gaps.entry(r.day_text.clone()).or_default().push(g);
            }
        }
        for d in &mut by_day {
            if let Some(mut v) = gaps.remove(&d.day) {
                v.sort_by(f64::total_cmp);
                d.amount_gap_bps_median = v.get(v.len() / 2).copied();
            }
        }
        let pools = rows
            .into_iter()
            .map(|row| {
                let sym = |m: &str| if m.is_empty() { "?".to_string() } else { names.symbol(m) };
                CrossOut { pair: format!("{}/{}", sym(&row.base_mint), sym(&row.quote_mint)), row }
            })
            .collect();
        Ok(CrosscheckOut { days, by_day, pools })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn web_files_cache_rules() {
        use tower::ServiceExt;
        let dir = std::env::temp_dir().join(format!("filltax-web-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("index.html"), "<!doctype html>page").unwrap();
        std::fs::write(dir.join("assets/app-abc.js"), "js").unwrap();
        let app = web_routes(&dir);
        let call = |path: &'static str| {
            let app = app.clone();
            async move {
                let res = app.oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
                let cc = res.headers().get(header::CACHE_CONTROL).map(|v| v.to_str().unwrap().to_string());
                (res.status(), cc)
            }
        };
        assert_eq!(call("/assets/app-abc.js").await, (StatusCode::OK, Some("public, max-age=31536000, immutable".into())));
        // a chunk from an earlier build: a plain 404, never the page, and never kept
        assert_eq!(call("/assets/app-old.js").await, (StatusCode::NOT_FOUND, Some("no-store".into())));
        assert_eq!(call("/").await, (StatusCode::OK, Some("no-cache".into())));
        assert_eq!(call("/routes").await, (StatusCode::OK, Some("no-cache".into())));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn stale_answers_are_served_at_once_and_refreshed_behind() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static RUNS: AtomicU32 = AtomicU32::new(0);
        static LIVE_RUNS: AtomicU32 = AtomicU32::new(0);
        async fn n(State(app): Shared, uri: Uri) -> Result<Response, ApiError> {
            app.serve(&uri, async { Ok(RUNS.fetch_add(1, Ordering::SeqCst) + 1) }).await
        }
        async fn live(State(app): Shared, uri: Uri) -> Result<Response, ApiError> {
            app.serve_live(&uri, Duration::from_millis(200), async { Ok(LIVE_RUNS.fetch_add(1, Ordering::SeqCst) + 1) }).await
        }
        let app = Arc::new(App::new(Client::default(), Duration::from_millis(200)));
        let router = Router::new().route("/n", get(n)).route("/live", get(live)).with_state(app.clone());
        app.router.set(router.clone()).ok();
        let call = |path: &'static str| {
            let router = router.clone();
            async move {
                let res = router.oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
                let body = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
                String::from_utf8(body.to_vec()).unwrap()
            }
        };
        let pause = |ms| tokio::time::sleep(Duration::from_millis(ms));
        assert_eq!(call("/n").await, "1"); // computed
        assert_eq!(call("/n").await, "1"); // cached
        assert_eq!(call("/live").await, "1");
        pause(250).await;
        assert_eq!(call("/n").await, "1"); // past its time: served at once, refreshed behind
        assert_eq!(call("/live").await, "2"); // never served past its time
        pause(100).await;
        assert_eq!(call("/n").await, "2");
        assert_eq!(RUNS.load(Ordering::SeqCst), 2);
        // the background task would refresh the default views (not cached yet) and /n, not /live
        let due = app.due();
        assert_eq!(due.len(), DEFAULT_VIEWS.len() + 1);
        assert!(due.contains(&"/n".to_string()) && !due.contains(&"/live".to_string()));
    }

    fn agg(key: &str, fills: u64, p50: f64) -> Agg {
        Agg {
            key: key.into(),
            fills,
            volume_usd: 0.0,
            traders: 0,
            total_q: vec![p50; 3],
            all_in_q: vec![p50; 3],
            avg_total: 0.0,
            avg_all_in: 0.0,
            avg_venue_gap: 0.0,
            avg_fee_impact: 0.0,
            avg_platform_fee: 0.0,
            avg_sandwich: 0.0,
            avg_unsplit: 0.0,
            avg_residual: 0.0,
            avg_landing: 0.0,
            median_notional_usd: 0.0,
            sandwiched_fills: 0,
            unsplit_fills: 0,
            first_fill: 0,
            last_fill: 0,
        }
    }

    #[test]
    fn cheapest_needs_two_ranked_options() {
        // one option with enough fills is not "the cheapest"
        assert_eq!(cheapest(&[agg("direct", 30, 12.0), agg("dflow", 2, 1.0)]), None);
        assert_eq!(cheapest(&[agg("direct", 30, 12.0), agg("jupiter_v6", 5, 9.0), agg("dflow", 2, 1.0)]).as_deref(), Some("jupiter_v6"));
        assert_eq!(cheapest(&[agg("direct", 30, f64::NAN), agg("jupiter_v6", 5, 9.0)]), None);
    }
}
