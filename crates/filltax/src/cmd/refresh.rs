//! `filltax refresh`: builds the watchlist and the pool list from CoinGecko (daily timer).
//!
//! Watchlist groups:
//! - `solana_only`: long-tail Solana tokens from the onchain pools megafilter, liquidity and
//!   volume floors, sorted by 24h volume, in two passes: pools with a GeckoTerminal score of at
//!   least 75 (`checks=good_gt_score`), then pools of tokens listed on CoinGecko
//!   (`checks=on_coingecko`). The score check alone leaves under 100 long-tail tokens.
//! - `tokenized_stock`: the tokenized stocks themselves, from pools quoted in them
//!   (`quote_token_preset=rwa_stock`; no score check, which drops nearly all of them);
//! - `cex_listed`: Solana coins that trade on major centralised exchanges (coins megafilter
//!   with `asset_platform_id=solana` and `exchange_id`), mapped to mints with `/coins/list`.
//!
//! Stablecoins and liquid staking tokens (CoinGecko's `stablecoins` and
//! `liquid-staking-tokens` categories) are dropped: their fills say little about long-tail
//! costs. Copycats are dropped too: of tokens sharing a symbol, those without a CoinGecko id go when one
//! has an id, and otherwise all but the one with the deepest pool go. The stock and CEX groups
//! are kept whole; the long-tail group fills the rest of `--tokens`, busiest first.
//!
//! Majors (SOL, stables, big LSTs) are left out: they are priced, but they'd make the filter
//! match most of the chain. Pools: each watchlist token's pools, owner program resolved by
//! RPC. Pools of DEXes whose swap instruction doesn't list the mint are subscribed by address,
//! busiest first, up to FILTER_MAX_ACCOUNTS minus the mints.

use crate::rpc::Rpc;
use anyhow::{Context, Result};
use filltax_core::Config;
use filltax_core::coingecko::CoinGecko;
use filltax_core::rows::{WatchPoolRow, WatchRow, now_ms};
use filltax_decode::Pubkey;
use filltax_decode::programs::Registry;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

pub struct Args {
    /// Target number of watchlist tokens.
    pub tokens: usize,
    pub min_liquidity_usd: f64,
    pub min_volume_usd: f64,
    /// Liquidity and volume floor for pools quoted in tokenized stocks.
    pub stock_min_usd: f64,
    /// Exchange ids for the CEX-listed group.
    pub exchanges: Vec<String>,
    /// Print what would be written without writing it.
    pub dry_run: bool,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub mint: String,
    pub symbol: String,
    pub name: String,
    pub cg_id: String,
    pub decimals: Option<u8>,
    pub grp: &'static str,
    pub liquidity_usd: f64,
    pub volume_24h_usd: f64,
    pub top_pool: String,
}

#[derive(Clone, Debug)]
pub struct Pool {
    pub address: String,
    pub cg_dex: String,
    pub base: String,
    pub quote: String,
    pub reserve_usd: f64,
    pub volume_24h_usd: f64,
}

fn num(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::String(s)) => s.parse().unwrap_or(0.0),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// "solana_<address>" -> "<address>"
fn strip_network(id: &str) -> &str {
    id.strip_prefix("solana_").unwrap_or(id)
}

/// Pools and their tokens from a JSON:API pools response (megafilter or token pools).
pub fn parse_pools(v: &Value) -> (Vec<Pool>, HashMap<String, Value>) {
    let mut tokens = HashMap::new();
    for inc in v.get("included").and_then(Value::as_array).into_iter().flatten() {
        if inc.get("type").and_then(Value::as_str) == Some("token")
            && let Some(attrs) = inc.get("attributes")
            && let Some(addr) = attrs.get("address").and_then(Value::as_str)
        {
            tokens.insert(addr.to_string(), attrs.clone());
        }
    }
    let pools = v
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let a = p.get("attributes")?;
            let rel = p.get("relationships")?;
            let rel_id = |k: &str| rel.pointer(&format!("/{k}/data/id")).and_then(Value::as_str).map(str::to_string);
            Some(Pool {
                address: a.get("address")?.as_str()?.to_string(),
                cg_dex: rel_id("dex").unwrap_or_default(),
                base: strip_network(&rel_id("base_token")?).to_string(),
                quote: strip_network(&rel_id("quote_token")?).to_string(),
                reserve_usd: num(a.get("reserve_in_usd")),
                volume_24h_usd: num(a.pointer("/volume_usd/h24")),
            })
        })
        .collect();
    (pools, tokens)
}

fn token_from(attrs: Option<&Value>, mint: &str, grp: &'static str, pool: &Pool) -> Token {
    let s = |k: &str| attrs.and_then(|a| a.get(k)).and_then(Value::as_str).unwrap_or("").to_string();
    Token {
        mint: mint.to_string(),
        symbol: s("symbol"),
        name: s("name"),
        cg_id: s("coingecko_coin_id"),
        decimals: attrs.and_then(|a| a.get("decimals")).and_then(Value::as_u64).map(|d| d as u8),
        grp,
        liquidity_usd: pool.reserve_usd,
        volume_24h_usd: pool.volume_24h_usd,
        top_pool: pool.address.clone(),
    }
}

/// CoinGecko ids of coins in categories the watchlist leaves out.
const EXCLUDED_CATEGORIES: [&str; 2] = ["stablecoins", "liquid-staking-tokens"];

async fn excluded_ids(cg: &CoinGecko) -> Result<HashSet<String>> {
    let mut ids = HashSet::new();
    for cat in EXCLUDED_CATEGORIES {
        for page in 1..=8 {
            let q = vec![
                ("vs_currency", "usd".to_string()),
                ("category", cat.to_string()),
                ("per_page", "250".to_string()),
                ("page", page.to_string()),
            ];
            let v = cg.get("/coins/markets", "/coins/markets", &q).await?;
            let coins = v.as_array().cloned().unwrap_or_default();
            ids.extend(coins.iter().filter_map(|c| c.get("id").and_then(Value::as_str)).map(str::to_string));
            if coins.len() < 250 {
                break;
            }
        }
    }
    Ok(ids)
}

/// Drops copycats among tokens sharing a symbol (see the module comment); returns how many.
fn drop_copycats(tokens: &mut BTreeMap<String, Token>) -> usize {
    let mut by_symbol: HashMap<String, Vec<&Token>> = HashMap::new();
    for t in tokens.values().filter(|t| !t.symbol.is_empty()) {
        by_symbol.entry(t.symbol.to_uppercase()).or_default().push(t);
    }
    let mut drop: Vec<String> = Vec::new();
    for group in by_symbol.values().filter(|g| g.len() > 1) {
        if group.iter().any(|t| !t.cg_id.is_empty()) {
            drop.extend(group.iter().filter(|t| t.cg_id.is_empty()).map(|t| t.mint.clone()));
        } else if let Some(keep) = group.iter().max_by(|x, y| x.liquidity_usd.total_cmp(&y.liquidity_usd)) {
            drop.extend(group.iter().filter(|t| t.mint != keep.mint).map(|t| t.mint.clone()));
        }
    }
    for m in &drop {
        tokens.remove(m);
    }
    drop.len()
}

/// The long-tail side of a pool: the non-major token (base preferred).
fn long_tail_side(pool: &Pool) -> Option<&str> {
    let reg = Registry::get();
    let major = |m: &str| m.parse::<Pubkey>().is_ok_and(|k| reg.is_major(&k));
    match (major(&pool.base), major(&pool.quote)) {
        (false, _) => Some(&pool.base),
        (true, false) => Some(&pool.quote),
        (true, true) => None,
    }
}

/// One megafilter query for watchlist tokens.
struct Pass {
    grp: &'static str,
    checks: Option<&'static str>,
    preset: Option<&'static str>,
    min_liquidity_usd: f64,
    min_volume_usd: f64,
}

async fn megafilter_tokens(cg: &CoinGecko, pass: &Pass, want: usize, out: &mut BTreeMap<String, Token>) -> Result<()> {
    let mut added = 0;
    for page in 1..=60 {
        let mut q = vec![
            ("networks", "solana".to_string()),
            ("include", "base_token,quote_token,dex".to_string()),
            ("sort", "h24_volume_usd_desc".to_string()),
            ("reserve_in_usd_min", pass.min_liquidity_usd.to_string()),
            ("h24_volume_usd_min", pass.min_volume_usd.to_string()),
            ("page", page.to_string()),
        ];
        if let Some(c) = pass.checks {
            q.push(("checks", c.to_string()));
        }
        if let Some(p) = pass.preset {
            q.push(("quote_token_preset", p.to_string()));
        }
        let v = cg.get("/onchain/pools/megafilter", "/onchain/pools/megafilter", &q).await?;
        let (pools, tokens) = parse_pools(&v);
        if pools.is_empty() {
            break;
        }
        for pool in &pools {
            // in pools quoted in a tokenized stock the quote token is the stock; the base is
            // usually a meme coin, which has to qualify on its own
            let side = if pass.preset.is_some() { Some(pool.quote.as_str()) } else { long_tail_side(pool) };
            let Some(mint) = side else { continue };
            if mint.parse::<Pubkey>().is_err() || out.contains_key(mint) {
                continue;
            }
            out.insert(mint.to_string(), token_from(tokens.get(mint), mint, pass.grp, pool));
            added += 1;
        }
        if added >= want {
            break;
        }
    }
    tracing::info!(grp = pass.grp, checks = pass.checks.unwrap_or("none"), added, "megafilter tokens");
    Ok(())
}

async fn cex_tokens(cg: &CoinGecko, a: &Args, out: &mut BTreeMap<String, Token>) -> Result<usize> {
    let mut ids: BTreeMap<String, (String, String, f64)> = BTreeMap::new();
    for ex in &a.exchanges {
        for page in 1..=5 {
            let q = vec![
                ("vs_currency", "usd".to_string()),
                ("asset_platform_id", "solana".to_string()),
                ("exchange_id", ex.clone()),
                ("order", "volume_desc".to_string()),
                ("volume_usd_min", a.min_volume_usd.to_string()),
                ("page", page.to_string()),
            ];
            let v = cg.get("/coins/megafilter", "/coins/megafilter", &q).await?;
            let coins = v.as_array().cloned().unwrap_or_default();
            if coins.is_empty() {
                break;
            }
            for c in coins {
                let (Some(id), sym, name) = (
                    c.get("id").and_then(Value::as_str),
                    c.get("symbol").and_then(Value::as_str).unwrap_or(""),
                    c.get("name").and_then(Value::as_str).unwrap_or(""),
                ) else {
                    continue;
                };
                ids.insert(id.to_string(), (sym.to_uppercase(), name.to_string(), num(c.get("total_volume"))));
            }
        }
    }
    if ids.is_empty() {
        return Ok(0);
    }
    // coin id -> Solana mint
    let list = cg.get("/coins/list", "/coins/list", &[("include_platform", "true".to_string())]).await?;
    let mut added = 0;
    for c in list.as_array().into_iter().flatten() {
        let Some(id) = c.get("id").and_then(Value::as_str) else { continue };
        let Some((sym, name, vol)) = ids.get(id) else { continue };
        let Some(mint) = c.pointer("/platforms/solana").and_then(Value::as_str) else { continue };
        let Ok(key) = mint.parse::<Pubkey>() else { continue };
        if Registry::get().is_major(&key) {
            continue;
        }
        let t = out.entry(mint.to_string()).or_insert_with(|| {
            added += 1;
            Token {
                mint: mint.to_string(),
                symbol: sym.clone(),
                name: name.clone(),
                cg_id: id.to_string(),
                decimals: None,
                grp: "cex_listed",
                liquidity_usd: 0.0,
                volume_24h_usd: *vol,
                top_pool: String::new(),
            }
        });
        // a long-tail token that also trades on a CEX belongs to the CEX group; tokenized
        // stocks keep theirs
        if t.grp == "solana_only" {
            t.grp = "cex_listed";
        }
        if t.cg_id.is_empty() {
            t.cg_id = id.to_string();
        }
    }
    tracing::info!(added, coins = ids.len(), "CEX-listed Solana tokens");
    Ok(added)
}

pub async fn run(cfg: &Config, ch: clickhouse::Client, a: Args) -> Result<()> {
    let cg = CoinGecko::new(cfg, Some(ch.clone()), "refresh")?;
    // the pools and coins megafilters are paid-plan endpoints; fail before spending a call
    cg.require_paid("`filltax refresh` (pools and coins megafilter)")?;
    let rpc = Rpc::new(&cfg.solana_rpc_url)?;
    let reg = Registry::get();

    let mut tokens: BTreeMap<String, Token> = BTreeMap::new();
    let long_tail = |checks| Pass {
        grp: "solana_only",
        checks: Some(checks),
        preset: None,
        min_liquidity_usd: a.min_liquidity_usd,
        min_volume_usd: a.min_volume_usd,
    };
    // stocks first, so a stock that also trades in a high-score pool stays in its group
    let stocks = Pass {
        grp: "tokenized_stock",
        checks: None,
        preset: Some("rwa_stock"),
        min_liquidity_usd: a.stock_min_usd,
        min_volume_usd: a.stock_min_usd,
    };
    megafilter_tokens(&cg, &stocks, 100, &mut tokens).await?;
    megafilter_tokens(&cg, &long_tail("good_gt_score"), a.tokens, &mut tokens).await?;
    megafilter_tokens(&cg, &long_tail("on_coingecko"), a.tokens, &mut tokens).await?;
    if !a.exchanges.is_empty() {
        cex_tokens(&cg, &a, &mut tokens).await?;
    }
    let excluded = excluded_ids(&cg).await?;
    let stables: Vec<String> = tokens.values().filter(|t| excluded.contains(&t.cg_id)).map(|t| t.symbol.clone()).collect();
    tokens.retain(|_, t| !excluded.contains(&t.cg_id));
    tracing::info!(n = stables.len(), symbols = %stables.join(","), "dropped stablecoins and liquid staking tokens");
    let copycats = drop_copycats(&mut tokens);
    tracing::info!(copycats, "dropped tokens sharing a symbol");
    // the stock and CEX groups whole, then the busiest long-tail tokens, leaving room in the
    // filter for pools
    let limit = a.tokens.min(cfg.filter_max_accounts);
    let (mut list, mut rest): (Vec<Token>, Vec<Token>) = tokens.into_values().partition(|t| t.grp != "solana_only");
    list.sort_by(|x, y| y.volume_24h_usd.total_cmp(&x.volume_24h_usd));
    list.truncate(limit);
    rest.sort_by(|x, y| y.volume_24h_usd.total_cmp(&x.volume_24h_usd));
    rest.truncate(limit - list.len());
    list.extend(rest);
    anyhow::ensure!(!list.is_empty(), "CoinGecko returned no tokens for the watchlist");

    // each token's pools (first page: the 20 busiest)
    let mut pools: BTreeMap<String, Pool> = BTreeMap::new();
    for t in &list {
        let path = format!("/onchain/networks/solana/tokens/{}/pools", t.mint);
        let q = vec![("include", "dex".to_string()), ("sort", "h24_volume_usd_desc".to_string())];
        match cg.get("/onchain/networks/solana/tokens/pools", &path, &q).await {
            Ok(v) => {
                for p in parse_pools(&v).0 {
                    pools.entry(p.address.clone()).or_insert(p);
                }
            }
            Err(e) if e.downcast_ref::<filltax_core::coingecko::CapReached>().is_some() => return Err(e),
            Err(e) => tracing::warn!(mint = %t.mint, error = %e, "token pools failed"),
        }
    }

    // owner program of each pool account decides the DEX (GeckoTerminal's dex ids don't
    // separate e.g. Raydium AMM v4 from CPMM)
    let addrs: Vec<String> = pools.keys().cloned().collect();
    let owners = rpc.owners(&addrs).await.context("resolving pool owner programs")?;
    let mut rows: Vec<WatchPoolRow> = Vec::new();
    let as_of = (now_ms() / 1000) as u32;
    for (addr, owner) in addrs.iter().zip(owners) {
        let p = &pools[addr];
        let program = owner.unwrap_or_default();
        let dex = program.parse::<Pubkey>().ok().and_then(|k| reg.dex(&k));
        rows.push(WatchPoolRow {
            as_of,
            pool: addr.clone(),
            cg_dex: p.cg_dex.clone(),
            program: program.clone(),
            dex: dex.map(|d| d.id).unwrap_or("unknown").to_string(),
            base_mint: p.base.clone(),
            quote_mint: p.quote.clone(),
            reserve_usd: p.reserve_usd,
            volume_24h_usd: p.volume_24h_usd,
            mint_in_ix: dex.and_then(|d| d.mint_in_swap_ix),
            subscribed: false,
        });
    }
    // Subscribe pools whose swap instruction may not list the mint (known no, or unknown
    // DEX), busiest first, in the room the mints leave.
    let room = cfg.filter_max_accounts.saturating_sub(list.len());
    let mut order: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].mint_in_ix != Some(true)).collect();
    order.sort_by(|&x, &y| rows[y].volume_24h_usd.total_cmp(&rows[x].volume_24h_usd));
    let total_vol: f64 = order.iter().map(|&i| rows[i].volume_24h_usd).sum();
    let mut covered = 0.0;
    for &i in order.iter().take(room) {
        rows[i].subscribed = true;
        covered += rows[i].volume_24h_usd;
    }
    let subscribed = rows.iter().filter(|r| r.subscribed).count();
    println!(
        "watchlist: {} tokens ({} solana_only, {} tokenized_stock, {} cex_listed); pools: {} found, {} subscribed by address covering {:.1}% of no-mint-pool volume",
        list.len(),
        list.iter().filter(|t| t.grp == "solana_only").count(),
        list.iter().filter(|t| t.grp == "tokenized_stock").count(),
        list.iter().filter(|t| t.grp == "cex_listed").count(),
        rows.len(),
        subscribed,
        if total_vol > 0.0 { 100.0 * covered / total_vol } else { 100.0 }
    );
    let unknown: HashSet<&str> = rows.iter().filter(|r| r.dex == "unknown").map(|r| r.program.as_str()).collect();
    if !unknown.is_empty() {
        println!("pool programs not in the DEX table: {}", unknown.into_iter().collect::<Vec<_>>().join(", "));
    }

    let watch: Vec<WatchRow> = list
        .iter()
        .map(|t| WatchRow {
            as_of,
            mint: t.mint.clone(),
            symbol: t.symbol.clone(),
            name: t.name.clone(),
            cg_id: t.cg_id.clone(),
            grp: t.grp.to_string(),
            liquidity_usd: t.liquidity_usd,
            volume_24h_usd: t.volume_24h_usd,
            gt_score: None,
            top_pool: t.top_pool.clone(),
            decimals: t.decimals,
        })
        .collect();
    if a.dry_run {
        for t in watch.iter().take(20) {
            println!("  {} {} {} vol24h=${:.0}", t.grp, t.symbol, t.mint, t.volume_24h_usd);
        }
        println!("dry run: nothing written");
        return Ok(());
    }
    // pools first: the collector reads the watchlist's as_of, then pools of the latest as_of
    filltax_core::ch::insert_rows(&ch, "watch_pools", &rows).await?;
    filltax_core::ch::insert_rows(&ch, "watchlist", &watch).await?;
    println!("written with as_of={as_of}; credits used this month: {}", cg.credits_this_month().await.unwrap_or(0));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pools_parse_like_the_documented_response() {
        // JSON:API shape of /onchain/pools/megafilter and the token pools endpoint, as in
        // CoinGecko's OpenAPI spec (addresses here are placeholders)
        let v: Value = serde_json::json!({
            "data": [{"id": "solana_POOL1", "type": "pool",
                "attributes": {"address": "POOL1", "reserve_in_usd": "1257212.6821", "volume_usd": {"h24": "4631158.03685961"}},
                "relationships": {
                    "base_token": {"data": {"id": "solana_BASE1", "type": "token"}},
                    "quote_token": {"data": {"id": "solana_So11111111111111111111111111111111111111112", "type": "token"}},
                    "dex": {"data": {"id": "pumpswap", "type": "dex"}}}}],
            "included": [{"id": "solana_BASE1", "type": "token",
                "attributes": {"address": "BASE1", "name": "Base One", "symbol": "ONE", "decimals": 6, "coingecko_coin_id": "base-one"}},
                {"id": "pumpswap", "type": "dex", "attributes": {"name": "PumpSwap"}}]
        });
        let (pools, tokens) = parse_pools(&v);
        assert_eq!(pools.len(), 1);
        let p = &pools[0];
        assert_eq!((p.address.as_str(), p.base.as_str(), p.cg_dex.as_str()), ("POOL1", "BASE1", "pumpswap"));
        assert_eq!(p.quote, "So11111111111111111111111111111111111111112");
        assert!((p.reserve_usd - 1257212.6821).abs() < 1e-6 && (p.volume_24h_usd - 4631158.03685961).abs() < 1e-6);
        assert_eq!(tokens["BASE1"]["symbol"], "ONE");
        assert_eq!(long_tail_side(p), Some("BASE1"));
    }

    #[test]
    fn copycats_are_dropped() {
        let t = |mint: &str, symbol: &str, cg_id: &str, liquidity_usd: f64| Token {
            mint: mint.into(),
            symbol: symbol.into(),
            name: String::new(),
            cg_id: cg_id.into(),
            decimals: None,
            grp: "solana_only",
            liquidity_usd,
            volume_24h_usd: 0.0,
            top_pool: String::new(),
        };
        let mut m: BTreeMap<String, Token> = [
            // two listed tokens that share a symbol, and an unlisted copy
            t("a1", "AVA", "ava-ai", 1.0),
            t("a2", "ava", "concierge-io", 2.0),
            t("a3", "AVA", "", 9.0),
            // no listed token: keep the deepest
            t("u1", "UBF", "", 1.0),
            t("u2", "UBF", "", 5.0),
            t("u3", "UBF", "", 3.0),
            t("x", "ONE", "", 1.0),
        ]
        .into_iter()
        .map(|t| (t.mint.clone(), t))
        .collect();
        assert_eq!(drop_copycats(&mut m), 3);
        assert_eq!(m.keys().map(String::as_str).collect::<Vec<_>>(), ["a1", "a2", "u2", "x"]);
    }
}
