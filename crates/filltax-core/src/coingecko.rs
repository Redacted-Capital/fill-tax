//! CoinGecko REST client. Every call goes through here, so every call is rate-limited,
//! retried, checked against the monthly credit cap and recorded in `cg_calls`.
//!
//! Prices are polled over REST in batches (100 addresses per onchain call on paid plans, 30 on
//! Demo). We never use the WebSocket, which costs 0.1 credit per message.

use crate::config::{CgPlan, Config};
use crate::rows::{CgCallRow, now_ms};
use anyhow::{Context, Result, anyhow, bail};
use clickhouse::Client;
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const PRO_BASE: &str = "https://pro-api.coingecko.com/api/v3";
pub const DEMO_BASE: &str = "https://api.coingecko.com/api/v3";

#[derive(Debug, thiserror::Error)]
#[error("CoinGecko monthly credit cap reached: {used} of {cap} credits used this month (CG_MONTHLY_CREDIT_CAP)")]
pub struct CapReached {
    pub used: u64,
    pub cap: u64,
}

/// The endpoint isn't available on the configured plan (CoinGecko error 10005, or a paid-only
/// endpoint called with a Demo key).
#[derive(Debug, thiserror::Error)]
#[error("{what} needs a paid CoinGecko plan (Analyst or above); this key is on COINGECKO_PLAN={plan}")]
pub struct PaidPlanOnly {
    pub what: String,
    pub plan: &'static str,
}

pub struct CoinGecko {
    http: reqwest::Client,
    plan: CgPlan,
    base: &'static str,
    header: &'static str,
    key: String,
    ch: Option<Client>,
    caller: &'static str,
    min_gap: Duration,
    next_slot: tokio::sync::Mutex<Instant>,
    cap: u64,
    /// (when last read from cg_calls, credits used this month since then included)
    used: Mutex<(Option<Instant>, u64)>,
}

impl CoinGecko {
    /// `ch` is where calls are recorded; without it the cap is checked against this
    /// process's own count only. `caller` names the command in `cg_calls`.
    pub fn new(cfg: &Config, ch: Option<Client>, caller: &'static str) -> Result<Self> {
        let key = cfg.coingecko_key()?.to_string();
        let (base, header) = match cfg.coingecko_plan {
            CgPlan::Pro => (PRO_BASE, "x-cg-pro-api-key"),
            CgPlan::Demo => (DEMO_BASE, "x-cg-demo-api-key"),
        };
        let http = reqwest::Client::builder().user_agent("fill-tax").timeout(Duration::from_secs(30)).gzip(true).build()?;
        Ok(CoinGecko {
            http,
            plan: cfg.coingecko_plan,
            base,
            header,
            key,
            ch: ch.map(|c| c.with_setting("async_insert", "1").with_setting("wait_for_async_insert", "0")),
            caller,
            min_gap: Duration::from_secs_f64(60.0 / f64::from(cfg.cg_calls_per_min)),
            next_slot: tokio::sync::Mutex::new(Instant::now()),
            cap: cfg.cg_monthly_credit_cap,
            used: Mutex::new((None, 0)),
        })
    }

    pub fn plan_base(&self) -> &'static str {
        self.base
    }

    pub fn plan(&self) -> CgPlan {
        self.plan
    }

    /// Fails with [`PaidPlanOnly`] on a Demo key, before spending a call.
    pub fn require_paid(&self, what: &str) -> Result<()> {
        if self.plan == CgPlan::Demo {
            return Err(PaidPlanOnly { what: what.to_string(), plan: self.plan.name() }.into());
        }
        Ok(())
    }

    /// Credits used this calendar month (UTC), from `cg_calls`.
    pub async fn credits_this_month(&self) -> Result<u64> {
        let Some(ch) = &self.ch else {
            return Ok(self.used.lock().unwrap().1);
        };
        let n: u64 = ch
            .query("SELECT toUInt64(sum(credits)) FROM cg_calls WHERE ts >= toStartOfMonth(now('UTC'))")
            .fetch_one()
            .await
            .context("reading cg_calls")?;
        Ok(n)
    }

    async fn check_cap(&self) -> Result<()> {
        let stale = {
            let u = self.used.lock().unwrap();
            u.0.is_none_or(|t| t.elapsed() > Duration::from_secs(60))
        };
        if stale && self.ch.is_some() {
            let n = self.credits_this_month().await?;
            *self.used.lock().unwrap() = (Some(Instant::now()), n);
        }
        let used = self.used.lock().unwrap().1;
        if used >= self.cap {
            return Err(CapReached { used, cap: self.cap }.into());
        }
        Ok(())
    }

    async fn wait_turn(&self) {
        let mut next = self.next_slot.lock().await;
        let now = Instant::now();
        if *next > now {
            tokio::time::sleep(*next - now).await;
        }
        *next = Instant::now() + self.min_gap;
    }

    async fn record(&self, label: &str, status: u16, ms: u32) {
        let credits = u8::from((200..300).contains(&status));
        self.used.lock().unwrap().1 += u64::from(credits);
        let Some(ch) = &self.ch else { return };
        let row = CgCallRow { ts: now_ms(), endpoint: label.to_string(), status, credits, ms, caller: self.caller.to_string() };
        if let Err(e) = crate::ch::insert_rows(ch, "cg_calls", &[row]).await {
            tracing::warn!(error = %e, "could not record CoinGecko call in cg_calls");
        }
    }

    /// GET `path` (relative to the plan's base URL). `label` is the endpoint name recorded in
    /// `cg_calls`, without ids or addresses, e.g. "/onchain/simple/token_price".
    pub async fn get(&self, label: &str, path: &str, query: &[(&str, String)]) -> Result<Value> {
        let url = format!("{}{}", self.base, path);
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            self.check_cap().await?;
            self.wait_turn().await;
            let t0 = Instant::now();
            let res = self.http.get(&url).header(self.header, &self.key).query(query).send().await;
            let ms = t0.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
            let resp = match res {
                Ok(r) => r,
                Err(e) => {
                    self.record(label, 0, ms).await;
                    if attempt < 4 {
                        tracing::warn!(endpoint = label, attempt, error = %e.without_url(), "CoinGecko request failed, retrying");
                        tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                        continue;
                    }
                    return Err(anyhow!("CoinGecko {label}: {}", e.without_url()));
                }
            };
            let status = resp.status().as_u16();
            self.record(label, status, ms).await;
            if status == 429 && attempt < 6 {
                let wait = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(1 << attempt.min(5));
                tracing::warn!(endpoint = label, attempt, wait, "CoinGecko rate limit (429), waiting");
                tokio::time::sleep(Duration::from_secs(wait)).await;
                continue;
            }
            if status >= 500 && attempt < 4 {
                tracing::warn!(endpoint = label, attempt, status, "CoinGecko server error, retrying");
                tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                continue;
            }
            let body = resp.bytes().await.map_err(|e| anyhow!("CoinGecko {label}: {}", e.without_url()))?;
            if !(200..300).contains(&status) {
                let text = String::from_utf8_lossy(&body);
                if is_plan_restricted(status, &text) {
                    return Err(PaidPlanOnly { what: format!("CoinGecko {label}"), plan: self.plan.name() }.into());
                }
                let excerpt: String = text.chars().take(300).collect();
                bail!("CoinGecko {label} returned HTTP {status}: {excerpt}");
            }
            return serde_json::from_slice(&body).with_context(|| format!("CoinGecko {label}: response is not JSON"));
        }
    }

    /// The key's plan and usage as CoinGecko reports it (`/key`, paid plans only).
    pub async fn key_info(&self) -> Result<Value> {
        self.require_paid("/key (API usage)")?;
        self.get("/key", "/key", &[]).await
    }

    /// `/ping`: checks the key and base URL on any plan.
    pub async fn ping(&self) -> Result<Value> {
        self.get("/ping", "/ping", &[]).await
    }

    /// USD prices for Solana token addresses from GeckoTerminal's onchain data, at most
    /// [`CgPlan::price_batch`] per call. Returns (address, price) for every address CoinGecko
    /// priced.
    pub async fn onchain_token_prices(&self, addresses: &[String]) -> Result<Vec<(String, f64)>> {
        let max = self.plan.price_batch();
        anyhow::ensure!(addresses.len() <= max, "at most {max} addresses per call on this plan");
        if addresses.is_empty() {
            return Ok(vec![]);
        }
        let path = format!("/onchain/simple/networks/solana/token_price/{}", addresses.join(","));
        let v = self.get("/onchain/simple/networks/solana/token_price", &path, &[]).await?;
        Ok(parse_token_prices(&v))
    }
}

/// CoinGecko's "not on your plan" answer: error code 10005 ("Plan Restricted"), or a 401/403
/// whose message mentions the plan. The docs list the code and an `error_message` field but not
/// the full envelope, so both a top-level and a `status.` placement are accepted.
fn is_plan_restricted(status: u16, body: &str) -> bool {
    if status < 400 || status == 429 {
        return false;
    }
    let code = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.pointer("/status/error_code").or_else(|| v.pointer("/error_code")).and_then(Value::as_i64));
    code == Some(10005) || (matches!(status, 401 | 403) && code.is_none() && body.to_ascii_lowercase().contains("plan"))
}

/// (address, USD price) pairs from an onchain simple token price response.
pub fn parse_token_prices(v: &Value) -> Vec<(String, f64)> {
    v.pointer("/data/attributes/token_prices")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(k, p)| {
                    let p = match p {
                        Value::String(s) => s.parse::<f64>().ok(),
                        Value::Number(n) => n.as_f64(),
                        _ => None,
                    }?;
                    (p.is_finite() && p > 0.0).then(|| (k.clone(), p))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_prices_parse_like_the_documented_response() {
        // shape of the example in CoinGecko's OpenAPI spec; prices come as strings, and a
        // token CoinGecko can't price comes back null
        let v: Value = serde_json::json!({"data": {"id": "x", "type": "simple_token_price", "attributes": {
            "token_prices": {"tokenA": "2084.57379936447", "tokenB": null, "tokenC": "0"}}}});
        assert_eq!(parse_token_prices(&v), vec![("tokenA".to_string(), 2084.57379936447)]);
        assert!(parse_token_prices(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn plan_restriction_is_recognised() {
        // constructed bodies with the documented error codes (10005 Plan Restricted, 10002
        // Missing API Key); the docs don't show the whole envelope
        assert!(is_plan_restricted(401, r#"{"status":{"error_code":10005,"error_message":"x"}}"#));
        assert!(is_plan_restricted(403, r#"{"error_code":10005}"#));
        assert!(!is_plan_restricted(429, r#"{"error_code":10005}"#));
        assert!(!is_plan_restricted(401, r#"{"status":{"error_code":10002,"error_message":"Missing API Key"}}"#));
    }
}
