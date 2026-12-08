//! Minimal Solana JSON-RPC client for public endpoints (fixtures, coverage, rpc-blocks source).

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone)]
pub struct Rpc {
    http: reqwest::Client,
    url: String,
}

impl Rpc {
    pub fn new(url: &str) -> Result<Self> {
        let http = reqwest::Client::builder().user_agent("fill-tax").timeout(Duration::from_secs(60)).gzip(true).build()?;
        Ok(Self { http, url: url.to_string() })
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let mut delay = Duration::from_millis(500);
        for attempt in 0..6 {
            let resp = self.http.post(&self.url).json(&body).send().await;
            match resp {
                Ok(r) if r.status().as_u16() == 429 || r.status().is_server_error() => {
                    tracing::debug!(method, status = %r.status(), attempt, "rpc retry");
                }
                Ok(r) => {
                    let v: Value = r.json().await.with_context(|| format!("{method}: bad json"))?;
                    if let Some(e) = v.get("error") {
                        bail!("{method}: rpc error {e}");
                    }
                    return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                }
                Err(e) => tracing::debug!(method, error = %e, attempt, "rpc retry"),
            }
            tokio::time::sleep(delay).await;
            delay *= 2;
        }
        bail!("{method}: gave up after retries")
    }

    pub async fn get_transaction(&self, sig: &str) -> Result<Value> {
        self.call("getTransaction", json!([sig, {"encoding": "json", "maxSupportedTransactionVersion": 1, "commitment": "confirmed"}]))
            .await
    }

    pub async fn get_block(&self, slot: u64) -> Result<Value> {
        self.call(
            "getBlock",
            json!([slot, {"encoding": "json", "maxSupportedTransactionVersion": 1, "transactionDetails": "full", "rewards": false, "commitment": "confirmed"}]),
        )
        .await
    }

    pub async fn get_slot(&self) -> Result<u64> {
        self.call("getSlot", json!([{"commitment": "confirmed"}])).await?.as_u64().context("getSlot: not a number")
    }

    pub async fn signatures_for(&self, address: &str, limit: usize) -> Result<Vec<(String, bool)>> {
        let v = self.call("getSignaturesForAddress", json!([address, {"limit": limit, "commitment": "confirmed"}])).await?;
        Ok(v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| Some((s.get("signature")?.as_str()?.to_string(), s.get("err").is_none_or(Value::is_null))))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Owner program of each account (None if the account doesn't exist), 100 per call.
    pub async fn owners(&self, keys: &[String]) -> Result<Vec<Option<String>>> {
        let mut out = Vec::with_capacity(keys.len());
        for chunk in keys.chunks(100) {
            let v =
                self.call("getMultipleAccounts", json!([chunk, {"encoding": "base64", "dataSlice": {"offset": 0, "length": 0}}])).await?;
            let vals = v.get("value").and_then(Value::as_array).context("getMultipleAccounts: no value")?;
            out.extend(vals.iter().map(|a| a.get("owner").and_then(Value::as_str).map(str::to_owned)));
        }
        Ok(out)
    }
}
