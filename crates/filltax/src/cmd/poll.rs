//! `filltax poll`: CoinGecko prices for the watchlist every `POLL_INTERVAL_S` (60 s on a paid
//! plan, hourly on a Demo key).
//!
//! - every watchlist mint plus the majors we price fills against (wSOL, USDC, USDT, ...):
//!   `/onchain/simple/networks/solana/token_price/{addresses}`, 100 addresses per call (30 on
//!   Demo);
//! - the CEX-listed group also by coin id from `/simple/price` (CoinGecko's exchange-wide
//!   price), so its venue gap can be measured against centralised markets.
//!
//! Over REST, in batches, never over the WebSocket.

use anyhow::Result;
use filltax_core::Config;
use filltax_core::coingecko::{CapReached, CoinGecko};
use filltax_core::rows::{PriceRow, now_ms};
use filltax_decode::programs::MAJORS;
use serde_json::Value;
use std::time::Duration;

#[derive(clickhouse::Row, serde::Deserialize)]
struct WatchMint {
    mint: String,
    cg_id: String,
    grp: String,
}

async fn watch_mints(ch: &clickhouse::Client) -> Result<Vec<WatchMint>> {
    Ok(ch
        .query("SELECT mint, cg_id, toString(grp) AS grp FROM watchlist WHERE as_of = (SELECT max(as_of) FROM watchlist)")
        .fetch_all()
        .await?)
}

/// The `n` most-swapped mints in the last two hours of captured legs, majors left out.
async fn captured_mints(ch: &clickhouse::Client, n: usize, polled: &[String]) -> Result<Vec<String>> {
    if n == 0 {
        return Ok(vec![]);
    }
    Ok(ch
        .query(
            "SELECT mint FROM (SELECT arrayJoin([mint_in, mint_out]) AS mint FROM swap_legs \
             WHERE block_time > now() - INTERVAL 2 HOUR) WHERE mint NOT IN ? GROUP BY mint ORDER BY count() DESC LIMIT ?",
        )
        .bind(polled)
        .bind(n as u64)
        .fetch_all()
        .await?)
}

pub async fn poll_once(cg: &CoinGecko, ch: &clickhouse::Client, captured: usize) -> Result<usize> {
    let watch = watch_mints(ch).await?;
    let ts = {
        let s = now_ms() / 1000;
        (s - s % 60) as u32
    };
    let mut mints: Vec<String> = MAJORS.iter().map(|m| m.to_string()).collect();
    mints.extend(watch.iter().map(|w| w.mint.clone()));
    // tokens traded in captured swaps that aren't on the watchlist: route hops and the other
    // side of trades in watched pools
    let extra = captured_mints(ch, captured, &mints).await?;
    mints.extend(extra);
    mints.sort();
    mints.dedup();
    let cg_id_of: std::collections::HashMap<&str, &str> = watch.iter().map(|w| (w.mint.as_str(), w.cg_id.as_str())).collect();

    let mut rows = Vec::new();
    for chunk in mints.chunks(cg.plan().price_batch()) {
        for (mint, price) in cg.onchain_token_prices(chunk).await? {
            rows.push(PriceRow {
                ts,
                cg_id: cg_id_of.get(mint.as_str()).copied().unwrap_or("").to_string(),
                mint,
                price_usd: price,
                source: "onchain".into(),
            });
        }
    }

    let cex: Vec<&WatchMint> = watch.iter().filter(|w| w.grp == "cex_listed" && !w.cg_id.is_empty()).collect();
    for chunk in cex.chunks(250) {
        let ids = chunk.iter().map(|w| w.cg_id.as_str()).collect::<Vec<_>>().join(",");
        let v = cg.get("/simple/price", "/simple/price", &[("ids", ids), ("vs_currencies", "usd".into())]).await?;
        for w in chunk {
            if let Some(p) = v.pointer(&format!("/{}/usd", w.cg_id)).and_then(Value::as_f64)
                && p.is_finite()
                && p > 0.0
            {
                rows.push(PriceRow { ts, mint: w.mint.clone(), cg_id: w.cg_id.clone(), price_usd: p, source: "simple".into() });
            }
        }
    }
    filltax_core::ch::insert_rows(ch, "prices", &rows).await?;
    Ok(rows.len())
}

/// `captured`: also price this many of the most-swapped tokens among captured legs (for runs
/// without a watchlist, e.g. a Demo key).
pub async fn run(cfg: &Config, ch: clickhouse::Client, once: bool, captured: usize) -> Result<()> {
    let cg = CoinGecko::new(cfg, Some(ch.clone()), "poll")?;
    let mut tick = tokio::time::interval(Duration::from_secs(cfg.poll_interval_s));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        match poll_once(&cg, &ch, captured).await {
            Ok(n) => {
                tracing::info!(prices = n, "polled");
                if once {
                    println!("{n} prices written");
                    return Ok(());
                }
            }
            Err(e) if e.downcast_ref::<CapReached>().is_some() => {
                // don't hammer the API or crash-loop under systemd: wait and re-check
                tracing::error!(error = %e, "credit cap reached; pausing for an hour");
                if once {
                    return Err(e);
                }
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
            Err(e) => {
                tracing::warn!(error = %e, "poll failed");
                if once {
                    return Err(e);
                }
            }
        }
    }
}
