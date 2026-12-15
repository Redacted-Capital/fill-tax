//! Settings from the environment (the gitignored `.env`; see `.env.example`).
//!
//! Secrets (ClickHouse password, gRPC token, CoinGecko key) are never printed: `Debug` shows
//! only whether they are set.

use anyhow::{Context, Result, bail};
use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CgPlan {
    /// Analyst and other paid plans: pro-api.coingecko.com, `x-cg-pro-api-key`.
    Pro,
    /// Free demo keys: api.coingecko.com, `x-cg-demo-api-key`.
    Demo,
}

impl CgPlan {
    pub fn name(self) -> &'static str {
        match self {
            CgPlan::Pro => "pro",
            CgPlan::Demo => "demo",
        }
    }

    /// Addresses per onchain simple token price call (Demo 30, Analyst and up 100).
    pub fn price_batch(self) -> usize {
        match self {
            CgPlan::Pro => 100,
            CgPlan::Demo => 30,
        }
    }

    /// Default monthly cap: below the plan's allowance (Analyst 500,000; Demo 10,000).
    fn default_credit_cap(self) -> u64 {
        match self {
            CgPlan::Pro => 450_000,
            CgPlan::Demo => 9_000,
        }
    }

    /// Default rate: below the plan's limit (Analyst 500 a minute; Demo 100).
    fn default_calls_per_min(self) -> u32 {
        match self {
            CgPlan::Pro => 400,
            CgPlan::Demo => 90,
        }
    }

    /// Default seconds between price polls. A Demo key's 10,000 credits a month cover about
    /// 300 calls a day, so a 400-token watchlist (14 calls a round) is polled hourly.
    fn default_poll_interval_s(self) -> u64 {
        match self {
            CgPlan::Pro => 60,
            CgPlan::Demo => 3600,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterMode {
    /// Watchlist mints plus the pools whose swap instructions don't list the mint.
    Watchlist,
    /// Every transaction of the known DEX programs (fallback; about 7x the traffic).
    Programs,
}

#[derive(Clone)]
pub struct Config {
    pub clickhouse_url: String,
    pub clickhouse_database: String,
    pub clickhouse_user: String,
    pub clickhouse_password: String,
    pub grpc_endpoint: Option<String>,
    pub grpc_x_token: Option<String>,
    pub coingecko_api_key: Option<String>,
    pub coingecko_plan: CgPlan,
    /// The poller and refresh stop calling CoinGecko once this month's count reaches it.
    pub cg_monthly_credit_cap: u64,
    /// Calls per minute we allow ourselves (the Analyst plan allows 500, Demo 100).
    pub cg_calls_per_min: u32,
    /// Seconds between price polls.
    pub poll_interval_s: u64,
    pub raw_ttl_days: u32,
    pub raw_keep: RawKeep,
    /// Below this much free disk the collector stops storing raw blobs.
    pub raw_pause_free_gb: u64,
    /// Below this much free disk the collector stops inserting anything.
    pub halt_free_gb: u64,
    pub filter_max_accounts: usize,
    /// Most accounts in one transaction filter (the provider's `account_include` limit); a longer
    /// list is split across several filters of one subscription.
    pub filter_accounts_per_filter: usize,
    pub filter_mode: FilterMode,
    pub solana_rpc_url: String,
}

/// Which swap transactions get a compact raw copy, for re-decoding later (`RAW_KEEP`).
/// Arb-like transactions never do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawKeep {
    /// Every one (`all`, the default).
    All,
    /// Only those with a leg that has no pool price yet (`unpriced`): an unknown DEX, or one
    /// without a price decoder. Cuts raw storage by about three quarters, but a decoder bug in
    /// a priced DEX can then only be fixed going forward.
    Unpriced,
    /// None: the disk guard's pause.
    Off,
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn parsed<T: FromStr>(name: &str, default: T) -> Result<T>
where
    T::Err: fmt::Display,
{
    match var(name) {
        None => Ok(default),
        Some(v) => v.parse().map_err(|e| anyhow::anyhow!("{name}={v:?} is not valid: {e}")),
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let coingecko_plan = match var("COINGECKO_PLAN").as_deref().unwrap_or("pro") {
            "pro" | "analyst" => CgPlan::Pro,
            "demo" => CgPlan::Demo,
            other => bail!("COINGECKO_PLAN must be pro or demo, not {other:?}"),
        };
        let filter_mode = match var("FILTER_MODE").as_deref().unwrap_or("watchlist") {
            "watchlist" => FilterMode::Watchlist,
            "programs" => FilterMode::Programs,
            other => bail!("FILTER_MODE must be watchlist or programs, not {other:?}"),
        };
        let raw_keep = match var("RAW_KEEP").as_deref().unwrap_or("all") {
            "all" => RawKeep::All,
            "unpriced" => RawKeep::Unpriced,
            other => bail!("RAW_KEEP must be all or unpriced, not {other:?}"),
        };
        let cfg = Config {
            clickhouse_url: var("CLICKHOUSE_URL").unwrap_or_else(|| "http://127.0.0.1:8123".into()),
            clickhouse_database: var("CLICKHOUSE_DATABASE").unwrap_or_else(|| "fill_tax".into()),
            clickhouse_user: var("CLICKHOUSE_USER").unwrap_or_else(|| "default".into()),
            clickhouse_password: var("CLICKHOUSE_PASSWORD").unwrap_or_default(),
            grpc_endpoint: var("GRPC_ENDPOINT"),
            grpc_x_token: var("GRPC_X_TOKEN"),
            coingecko_api_key: var("COINGECKO_API_KEY"),
            coingecko_plan,
            cg_monthly_credit_cap: parsed("CG_MONTHLY_CREDIT_CAP", coingecko_plan.default_credit_cap())?,
            cg_calls_per_min: parsed("CG_CALLS_PER_MIN", coingecko_plan.default_calls_per_min())?,
            poll_interval_s: parsed("POLL_INTERVAL_S", coingecko_plan.default_poll_interval_s())?,
            raw_ttl_days: parsed("RAW_TTL_DAYS", 30)?,
            raw_keep,
            raw_pause_free_gb: parsed("RAW_PAUSE_FREE_GB", 150)?,
            halt_free_gb: parsed("HALT_FREE_GB", 50)?,
            filter_max_accounts: parsed("FILTER_MAX_ACCOUNTS", 1000)?,
            filter_accounts_per_filter: parsed("FILTER_ACCOUNTS_PER_FILTER", 600)?,
            filter_mode,
            solana_rpc_url: var("SOLANA_RPC_URL").unwrap_or_else(|| "https://api.mainnet-beta.solana.com".into()),
        };
        if !(1..=3650).contains(&cfg.raw_ttl_days) {
            bail!("RAW_TTL_DAYS must be between 1 and 3650");
        }
        if cfg.cg_calls_per_min == 0 {
            bail!("CG_CALLS_PER_MIN must be at least 1");
        }
        if cfg.poll_interval_s < 10 {
            bail!("POLL_INTERVAL_S must be at least 10");
        }
        if cfg.filter_accounts_per_filter == 0 {
            bail!("FILTER_ACCOUNTS_PER_FILTER must be at least 1");
        }
        Ok(cfg)
    }

    pub fn grpc(&self) -> Result<(String, Option<String>)> {
        let endpoint = self.grpc_endpoint.clone().context("GRPC_ENDPOINT is not set in .env")?;
        Ok((endpoint, self.grpc_x_token.clone()))
    }

    pub fn coingecko_key(&self) -> Result<&str> {
        self.coingecko_api_key
            .as_deref()
            .context("COINGECKO_API_KEY is not set in .env (a free Demo key works for most commands: set COINGECKO_PLAN=demo)")
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let set = |o: &Option<String>| if o.is_some() { "<set>" } else { "<unset>" };
        f.debug_struct("Config")
            .field("clickhouse_url", &self.clickhouse_url)
            .field("clickhouse_database", &self.clickhouse_database)
            .field("clickhouse_user", &self.clickhouse_user)
            .field("clickhouse_password", &if self.clickhouse_password.is_empty() { "<empty>" } else { "<set>" })
            .field("grpc_endpoint", &set(&self.grpc_endpoint))
            .field("grpc_x_token", &set(&self.grpc_x_token))
            .field("coingecko_api_key", &set(&self.coingecko_api_key))
            .field("coingecko_plan", &self.coingecko_plan)
            .field("cg_monthly_credit_cap", &self.cg_monthly_credit_cap)
            .field("cg_calls_per_min", &self.cg_calls_per_min)
            .field("poll_interval_s", &self.poll_interval_s)
            .field("raw_ttl_days", &self.raw_ttl_days)
            .field("raw_keep", &self.raw_keep)
            .field("raw_pause_free_gb", &self.raw_pause_free_gb)
            .field("halt_free_gb", &self.halt_free_gb)
            .field("filter_max_accounts", &self.filter_max_accounts)
            .field("filter_accounts_per_filter", &self.filter_accounts_per_filter)
            .field("filter_mode", &self.filter_mode)
            .field("solana_rpc_url", &host_only(&self.solana_rpc_url))
            .finish()
    }
}

/// Scheme and host of a URL, without path or query (RPC URLs often carry an API key).
pub fn host_only(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let host = rest.split(['/', '?']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or(host);
    if scheme.is_empty() { host.to_string() } else { format!("{scheme}://{host}") }
}

#[cfg(test)]
mod tests {
    use super::host_only;

    #[test]
    fn host_only_drops_keys() {
        assert_eq!(host_only("https://rpc.example.com/?api-key=SECRET"), "https://rpc.example.com");
        // secret-scan: allow (made-up test input)
        let with_credentials = "https://user:pw@rpc.example.com/v1/SECRET"; // secret-scan: allow
        assert_eq!(host_only(with_credentials), "https://rpc.example.com");
        assert_eq!(host_only("http://127.0.0.1:8123"), "http://127.0.0.1:8123");
    }
}
