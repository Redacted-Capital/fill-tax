//! `filltax crosscheck`: compares our capture with CoinGecko's trade feed for the pools we saw
//! most trades on in the last day. One call per pool. A Demo key gets each pool's last 300
//! trades from the past 24 hours, which is enough for this check.

use anyhow::Result;
use filltax_core::Config;
use filltax_core::coingecko::CoinGecko;
use filltax_core::crosscheck::{OurLeg, compare, parse_trades, window};
use filltax_core::rows::{CrossCheckRow, now_ms};
use std::collections::HashSet;

#[derive(clickhouse::Row, serde::Deserialize)]
struct BusyPool {
    pool: String,
    dex: String,
}

#[derive(clickhouse::Row, serde::Deserialize)]
struct LegAmounts {
    signature: String,
    block_time: u32,
    mint_in: String,
    mint_out: String,
    amount_in: u64,
    amount_out: u64,
    decimals_in: u8,
    decimals_out: u8,
}

pub async fn run(cfg: &Config, ch: clickhouse::Client, pools: usize) -> Result<()> {
    let cg = CoinGecko::new(cfg, Some(ch.clone()), "crosscheck")?;
    // busiest first; with a pool list from `refresh`, only pools CoinGecko listed (others
    // answer 404). A Demo key has no pool list, so then any pool named by its own account.
    let listed: u64 = ch.query("SELECT count() FROM watch_pools").fetch_one().await?;
    let only_listed =
        if listed > 0 { "AND pool IN (SELECT pool FROM watch_pools WHERE as_of = (SELECT max(as_of) FROM watch_pools))" } else { "" };
    let busy: Vec<BusyPool> = ch
        .query(&format!(
            "SELECT pool, any(dex) AS dex FROM swap_legs WHERE block_time > now() - INTERVAL 1 DAY AND NOT pool_is_authority \
             {only_listed} GROUP BY pool ORDER BY count() DESC LIMIT ?"
        ))
        .bind(pools as u64)
        .fetch_all()
        .await?;
    if busy.is_empty() {
        println!("no captured swaps in the last day: nothing to check");
        return Ok(());
    }
    // the slots we were connected for
    let captured: HashSet<u64> =
        ch.query("SELECT slot FROM blocks WHERE block_time > now() - INTERVAL 2 DAY").fetch_all::<u64>().await?.into_iter().collect();
    let now = (now_ms() / 1000) as u32;
    let mut rows = Vec::new();
    println!("{:<46} {:<16} {:>9} {:>9} {:>10} {:>8} {:>8}", "pool", "dex", "CG caught", "ours in CG", "CG trades", "gap p50", "gap p90");
    for p in &busy {
        let path = format!("/onchain/networks/solana/pools/{}/trades", p.pool);
        let v = match cg.get("/onchain/networks/solana/pools/trades", &path, &[]).await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(pool = %p.pool, error = %e, "trades call failed");
                continue;
            }
        };
        let cg_trades = parse_trades(&v);
        // Only our legs inside the span of CoinGecko's trades are compared. On a busy pool their
        // last 300 trades cover minutes, where two days of our legs ran past the job's memory cap.
        // Signatures live in txs; look up only this pool's transactions there.
        let legs: Vec<LegAmounts> = match window(&cg_trades, |slot| captured.contains(&slot)) {
            None => Vec::new(),
            Some((start, end)) => {
                ch.query(
                    "SELECT base58Encode(t.signature) AS signature, l.block_time AS block_time, l.mint_in AS mint_in, \
                     l.mint_out AS mint_out, l.amount_in AS amount_in, l.amount_out AS amount_out, \
                     l.decimals_in AS decimals_in, l.decimals_out AS decimals_out \
                     FROM (SELECT * FROM swap_legs FINAL WHERE pool = ? AND block_time >= ? AND block_time <= ?) AS l \
                     INNER JOIN (SELECT DISTINCT slot, tx_index, signature FROM txs \
                       WHERE block_time >= ? AND block_time <= ? AND (slot, tx_index) IN \
                       (SELECT slot, tx_index FROM swap_legs WHERE pool = ? AND block_time >= ? AND block_time <= ?)) AS t \
                     ON l.slot = t.slot AND l.tx_index = t.tx_index",
                )
                .bind(&p.pool)
                .bind(start)
                .bind(end)
                .bind(start)
                .bind(end)
                .bind(&p.pool)
                .bind(start)
                .bind(end)
                .fetch_all()
                .await?
            }
        };
        let ui = |a: u64, d: u8| a as f64 / 10f64.powi(i32::from(d));
        let ours: Vec<OurLeg> = legs
            .iter()
            .map(|l| OurLeg {
                signature: l.signature.clone(),
                block_time: l.block_time,
                mint_in: l.mint_in.clone(),
                mint_out: l.mint_out.clone(),
                amount_in: ui(l.amount_in, l.decimals_in),
                amount_out: ui(l.amount_out, l.decimals_out),
            })
            .collect();
        let c = compare(&cg_trades, &ours, |slot| captured.contains(&slot));
        let pct = |a: u32, b: u32| if b == 0 { "n/a".to_string() } else { format!("{:.1}%", 100.0 * f64::from(a) / f64::from(b)) };
        let bps = |x: Option<f64>| x.map_or("n/a".to_string(), |g| format!("{g:.1}"));
        println!(
            "{:<46} {:<16} {:>9} {:>9} {:>10} {:>8} {:>8}",
            p.pool,
            p.dex,
            pct(c.cg_matched, c.cg_trades),
            pct(c.our_matched, c.our_legs),
            format!("{}/{}", c.cg_trades, c.cg_trades + c.cg_outside),
            bps(c.gap_quantile(0.5)),
            bps(c.gap_quantile(0.9))
        );
        rows.push(CrossCheckRow {
            day: (now / 86_400) as u16,
            pool: p.pool.clone(),
            dex: p.dex.clone(),
            window_start: c.window_start,
            window_end: c.window_end,
            cg_trades: c.cg_trades,
            cg_matched: c.cg_matched,
            our_legs: c.our_legs,
            our_matched: c.our_matched,
            amount_gap_bps_median: c.gap_quantile(0.5),
            amount_gap_bps_p90: c.gap_quantile(0.9),
            plan: cfg.coingecko_plan.name().to_string(),
            checked_at: now,
        });
    }
    filltax_core::ch::insert_rows(&ch, "cross_check_daily", &rows).await?;
    Ok(())
}
