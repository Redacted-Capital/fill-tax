//! Read-only reports and checks: `coverage`, `storage`, `credits`, `check-clickhouse`,
//! `check-coingecko`.

use crate::rpc::Rpc;
use anyhow::{Context, Result};
use filltax_core::Config;
use filltax_core::coingecko::{CoinGecko, PaidPlanOnly};
use filltax_core::watch;
use filltax_decode::programs::{Registry, USDC};
use filltax_decode::rpc_json::from_rpc_json;
use filltax_decode::{Pubkey, decode};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

const GB: f64 = (1u64 << 30) as f64;
/// Winners are announced 22 Dec 2026 12:00 UTC; storage is projected to then.
const JUDGING_TS: i64 = 1_797_940_800;

/// `coverage --blocks N`: of the swaps in N recent blocks that touch a watchlist token, how
/// many would the stream filter catch? Misses are listed by DEX.
pub async fn coverage(cfg: &Config, ch: &clickhouse::Client, blocks: u64) -> Result<()> {
    let f = watch::latest(ch).await?;
    anyhow::ensure!(!f.mints.is_empty(), "no watchlist yet: run `filltax refresh` first");
    let accounts: HashSet<String> = f.accounts().into_iter().collect();
    let watch = f.mint_set();
    let reg = Registry::get();
    let rpc = Rpc::new(&cfg.solana_rpc_url)?;
    let tip = rpc.get_slot().await?;
    let (mut swaps, mut caught, mut done, mut slot) = (0usize, 0usize, 0u64, tip.saturating_sub(blocks + 10));
    let mut misses: BTreeMap<String, usize> = BTreeMap::new();
    let mut caught_by_mint_only = 0usize;
    let mints: HashSet<&String> = f.mints.iter().collect();
    while done < blocks {
        let Ok(block) = rpc.get_block(slot).await else {
            slot += 1;
            continue;
        };
        slot += 1;
        if !block.is_object() {
            continue;
        }
        done += 1;
        let bt = block.get("blockTime").and_then(Value::as_i64);
        for (i, tx) in block.get("transactions").and_then(Value::as_array).into_iter().flatten().enumerate() {
            if tx.pointer("/meta/err").is_some_and(|e| !e.is_null()) {
                continue;
            }
            let Ok(view) = from_rpc_json(tx, Some(slot - 1), bt, Some(i as u32)) else { continue };
            let d = decode(&view);
            let hits: Vec<&filltax_decode::Leg> =
                d.legs.iter().filter(|l| watch.contains(&l.mint_in) || watch.contains(&l.mint_out)).collect();
            if hits.is_empty() {
                continue;
            }
            swaps += 1;
            let keys: Vec<String> = view.keys.iter().map(Pubkey::to_b58).collect();
            if keys.iter().any(|k| accounts.contains(k)) {
                caught += 1;
                if keys.iter().any(|k| mints.contains(k)) {
                    caught_by_mint_only += 1;
                }
            } else {
                for l in hits {
                    *misses.entry(reg.dex(&l.program).map(|d| d.id.to_string()).unwrap_or_else(|| l.program.to_b58())).or_default() += 1;
                }
            }
        }
        eprint!("\r{done}/{blocks} blocks, {swaps} watchlist swaps");
    }
    eprintln!();
    let pct = |n: usize| if swaps == 0 { 0.0 } else { 100.0 * n as f64 / swaps as f64 };
    println!("{blocks} blocks: {swaps} successful transactions swap a watchlist token");
    println!("caught by the filter ({} accounts): {caught} ({:.1}%)", accounts.len(), pct(caught));
    println!("  of which the mint alone would catch: {caught_by_mint_only} ({:.1}%)", pct(caught_by_mint_only));
    if misses.is_empty() {
        println!("no misses");
    } else {
        println!("missed legs by DEX:");
        let mut m: Vec<_> = misses.into_iter().collect();
        m.sort_by_key(|x| std::cmp::Reverse(x.1));
        for (dex, n) in m {
            println!("  {dex}: {n}");
        }
    }
    Ok(())
}

#[derive(clickhouse::Row, serde::Deserialize)]
struct PartStat {
    table: String,
    rows: u64,
    bytes: u64,
}

/// `storage`: disk used per table, GB per day of data, and a projection to judging day.
pub async fn storage(cfg: &Config, ch: &clickhouse::Client) -> Result<()> {
    let parts: Vec<PartStat> = ch
        .query(
            "SELECT table, sum(rows) AS rows, sum(bytes_on_disk) AS bytes FROM system.parts \
             WHERE database = currentDatabase() AND active GROUP BY table ORDER BY bytes DESC",
        )
        .fetch_all()
        .await
        .context("reading system.parts (the user needs SELECT on system.parts)")?;
    let now = filltax_core::rows::now_ms() / 1000;
    println!("{:<18} {:>12} {:>8} {:>10} {:>10} {:>12}", "table", "rows", "B/row", "GB now", "GB/day", "GB 22 Dec");
    let (mut tot_now, mut tot_day, mut tot_proj) = (0.0, 0.0, 0.0);
    for p in &parts {
        let time_col = match p.table.as_str() {
            "raw_tx" | "txs" | "swap_legs" | "blocks" | "fill_costs" | "sandwiches" => "block_time",
            "prices" | "cg_calls" => "ts",
            "collector_stats" => "minute",
            _ => "",
        };
        let gb = p.bytes as f64 / GB;
        let (per_day, proj) = if time_col.is_empty() {
            (0.0, gb)
        } else {
            let (lo, hi): (u32, u32) =
                ch.query(&format!("SELECT toUInt32(min({time_col})), toUInt32(max({time_col})) FROM {}", p.table)).fetch_one().await?;
            let span_days = (f64::from(hi) - f64::from(lo)) / 86400.0;
            if span_days < 1.0 / 24.0 {
                (f64::NAN, f64::NAN)
            } else {
                let per_day = gb / span_days;
                let total_days = (JUDGING_TS - i64::from(lo)) as f64 / 86400.0;
                let kept_days = if p.table == "raw_tx" { total_days.min(f64::from(cfg.raw_ttl_days)) } else { total_days };
                (per_day, per_day * kept_days)
            }
        };
        if per_day.is_finite() {
            tot_day += per_day;
            tot_proj += proj;
        }
        tot_now += gb;
        let fmt = |x: f64, prec: usize| if x.is_finite() { format!("{x:.prec$}") } else { "n/a".to_string() };
        let per_row = if p.rows > 0 { p.bytes as f64 / p.rows as f64 } else { 0.0 };
        println!("{:<18} {:>12} {:>8.0} {:>10.2} {:>10} {:>12}", p.table, p.rows, per_row, gb, fmt(per_day, 2), fmt(proj, 1));
    }
    println!("{:<18} {:>12} {:>8} {:>10.2} {:>10.2} {:>12.1}", "total", "", "", tot_now, tot_day, tot_proj);
    let free = filltax_core::ch::free_bytes(ch).await? as f64 / GB;
    println!(
        "free on ClickHouse's disk: {free:.0} GB; raw TTL {} days, RAW_KEEP {:?}; raw pauses below {} GB free, inserts halt below {} GB",
        cfg.raw_ttl_days, cfg.raw_keep, cfg.raw_pause_free_gb, cfg.halt_free_gb
    );
    println!(
        "(rates need at least an hour of data; fresh parts compress less than merged ones; {} days to judging)",
        (JUDGING_TS - now) / 86400
    );
    Ok(())
}

#[derive(clickhouse::Row, serde::Deserialize)]
struct CallStat {
    caller: String,
    endpoint: String,
    calls: u64,
    credits: u64,
}

/// `credits`: our own count of CoinGecko credits this month, and CoinGecko's if asked.
pub async fn credits(cfg: &Config, ch: &clickhouse::Client, remote: bool) -> Result<()> {
    let rows: Vec<CallStat> = ch
        .query(
            "SELECT toString(caller) AS caller, toString(endpoint) AS endpoint, count() AS calls, toUInt64(sum(credits)) AS credits \
             FROM cg_calls WHERE ts >= toStartOfMonth(now('UTC')) GROUP BY caller, endpoint ORDER BY credits DESC",
        )
        .fetch_all()
        .await?;
    let total: u64 = rows.iter().map(|r| r.credits).sum();
    println!("this month (UTC), counted by Fill Tax: {total} credits of the {} cap", cfg.cg_monthly_credit_cap);
    for r in &rows {
        println!("  {:<8} {:<48} {:>8} calls {:>8} credits", r.caller, r.endpoint, r.calls, r.credits);
    }
    let today: u64 = ch.query("SELECT toUInt64(sum(credits)) FROM cg_calls WHERE ts >= toStartOfDay(now('UTC'))").fetch_one().await?;
    println!("today: {today} credits");
    if remote {
        let cg = CoinGecko::new(cfg, Some(ch.clone()), "credits")?;
        match cg.key_info().await {
            Ok(v) => println!("CoinGecko /key: {}", serde_json::to_string_pretty(&v)?),
            Err(e) if e.downcast_ref::<PaidPlanOnly>().is_some() => {
                println!("{e}: see your usage in CoinGecko's developer dashboard instead")
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub async fn check_clickhouse(cfg: &Config, ch: &clickhouse::Client) -> Result<()> {
    let version: String = ch.query("SELECT version()").fetch_one().await.with_context(|| {
        format!("cannot query ClickHouse at {} as {}", filltax_core::config::host_only(&cfg.clickhouse_url), cfg.clickhouse_user)
    })?;
    let user: String = ch.query("SELECT currentUser()").fetch_one().await?;
    let tables: Vec<String> =
        ch.query("SELECT name FROM system.tables WHERE database = currentDatabase() ORDER BY name").fetch_all().await?;
    println!(
        "ClickHouse {version} at {} as {user}, database {}",
        filltax_core::config::host_only(&cfg.clickhouse_url),
        cfg.clickhouse_database
    );
    let expected = [
        "blocks",
        "cg_calls",
        "collector_stats",
        "cross_check_daily",
        "fill_costs",
        "prices",
        "raw_tx",
        "sandwiches",
        "swap_legs",
        "tip_accounts",
        "txs",
        "watch_pools",
        "watchlist",
    ];
    let missing: Vec<&str> = expected.iter().copied().filter(|t| !tables.iter().any(|x| x == t)).collect();
    if missing.is_empty() {
        println!("all {} tables present", expected.len());
    } else {
        println!("missing tables: {} (run `filltax migrate`)", missing.join(", "));
    }
    match filltax_core::ch::free_bytes(ch).await {
        Ok(b) => println!("free disk: {:.0} GB", b as f64 / GB),
        Err(e) => println!("free disk: unknown ({e})"),
    }
    Ok(())
}

pub async fn check_coingecko(cfg: &Config, ch: Option<clickhouse::Client>) -> Result<()> {
    let cg = CoinGecko::new(cfg, ch, "check")?;
    println!("plan: {} ({})", cfg.coingecko_plan.name(), cg.plan_base());
    if cfg.coingecko_plan == filltax_core::config::CgPlan::Pro {
        let v = cg.key_info().await?;
        for k in [
            "plan",
            "rate_limit_request_per_minute",
            "monthly_call_credit",
            "current_total_monthly_calls",
            "current_remaining_monthly_calls",
        ] {
            if let Some(x) = v.get(k) {
                println!("{k}: {x}");
            }
        }
    } else {
        cg.ping().await?;
        println!("ping ok (Demo keys can't call /key: see usage in CoinGecko's developer dashboard)");
    }
    let p = cg.onchain_token_prices(&[USDC.to_string()]).await?;
    match p.first() {
        Some((_, price)) => println!("onchain token price works: USDC = ${price}"),
        None => println!("onchain token price returned no price for USDC"),
    }
    Ok(())
}
