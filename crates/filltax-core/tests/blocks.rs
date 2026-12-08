//! The cost split end to end on whole mainnet blocks saved by `filltax fixture-block`: the
//! swap transactions are decoded from their stored compact blobs, turned into the rows the
//! collector writes, read back as cost inputs, and run through sandwich detection and the
//! four-part split.
//!
//! CoinGecko prices aren't part of the fixtures, so these tests price tokens from the blocks'
//! own pools (USDC and USDT at $1, SOL and every other token from the median pre-trade price of
//! its pools against those). That reference only exercises the arithmetic; it is never shown
//! as a result.

use filltax_core::config::RawKeep;
use filltax_core::costs::{FixedBook, Role, TxIn, analyse_slot};
use filltax_core::rows::build;
use filltax_decode::programs::{USDC, WSOL};
use filltax_decode::{compact, decode};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

const USDT: &str = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB";

fn block_files() -> Vec<std::path::PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/blocks");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(".ftb.gz"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no block files in {}", dir.display());
    files
}

fn blocks() -> Vec<(String, Vec<TxIn>)> {
    block_files()
        .iter()
        .map(|p| {
            let mut txs: Vec<TxIn> = filltax_core::blockfile::read(p)
                .unwrap()
                .iter()
                .filter_map(|blob| {
                    let view = compact::decode(blob).unwrap();
                    let d = decode(&view);
                    let rows = build(&view, &d, view.block_time.unwrap_or(0) as u32, 0, &Default::default(), RawKeep::Off)?;
                    Some(TxIn::from_rows(&rows.tx, &rows.legs))
                })
                .collect();
            txs.sort_by_key(|t| t.tx_index);
            (p.file_name().unwrap().to_string_lossy().to_string(), txs)
        })
        .collect()
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some(v[v.len() / 2])
}

/// Test-only USD prices implied by the block's own pools (see the module comment).
fn pool_implied_prices(txs: &[TxIn]) -> FixedBook {
    let mut px: HashMap<String, f64> = HashMap::from([(USDC.to_string(), 1.0), (USDT.to_string(), 1.0)]);
    // two rounds: SOL from the stables, then everything else from SOL and the stables
    for _ in 0..2 {
        let mut quotes: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for l in txs.iter().flat_map(|t| &t.legs) {
            let Some(pb) = l.price_before else { continue };
            if let Some(q) = px.get(&l.mint_out)
                && !px.contains_key(&l.mint_in)
            {
                quotes.entry(l.mint_in.clone()).or_default().push(pb * q);
            }
            if let Some(q) = px.get(&l.mint_in)
                && !px.contains_key(&l.mint_out)
            {
                quotes.entry(l.mint_out.clone()).or_default().push(q / pb);
            }
        }
        for (m, v) in quotes {
            if let Some(p) = median(v) {
                px.insert(m, p);
            }
        }
    }
    FixedBook(px)
}

#[test]
fn cost_split_on_whole_blocks() {
    for (name, txs) in blocks() {
        let prices = pool_implied_prices(&txs);
        assert!(prices.0.contains_key(WSOL), "{name}: no SOL price from the block's pools");
        let r = analyse_slot(&txs, &prices);
        let n = r.fills.len();
        println!("{name}: {} swap transactions, {n} fills priced, skipped {:?}, {} sandwiches", txs.len(), r.skipped, r.sandwiches.len());
        assert!(n * 4 >= txs.len(), "{name}: fewer than a quarter of swap transactions priced");
        let mut small_residual = 0;
        for f in &r.fills {
            let parts = f.venue_gap_bps + f.fee_impact_bps + f.sandwich_bps + f.unsplit_bps + f.residual_bps;
            assert!((parts - f.total_bps).abs() < 1e-6, "{name} {}: parts {parts} != total {}", f.signature, f.total_bps);
            assert!(f.landing_bps.is_some_and(|l| l >= 0.0), "{name} {}: landing {:?}", f.signature, f.landing_bps);
            assert!(f.sandwich_bps >= -1e-9, "{name} {}: negative sandwich loss", f.signature);
            // pools never pay better than their own price before the trade (decoder test), so
            // fee and impact is a cost, rounding aside
            assert!(f.fee_impact_bps >= -0.5, "{name} {}: fee+impact {} bps", f.signature, f.fee_impact_bps);
            if f.tip_lamports > 0 {
                assert!(!f.tip_service.is_empty(), "{name} {}: tip without a service", f.signature);
            }
            if f.residual_bps.abs() < 10.0 {
                small_residual += 1;
            }
        }
        // the legs explain the fill: the residual is small for nearly every fill
        assert!(small_residual * 10 >= n * 9, "{name}: only {small_residual} of {n} fills have |residual| < 10 bps");
        let pick =
            |f: fn(&filltax_core::costs::FillCost) -> f64| median(r.fills.iter().filter(|x| x.role == Role::Trader).map(f).collect());
        println!(
            "  medians (bps): total {:?}, venue {:?}, fee+impact {:?}, unsplit {:?}, residual {:?}, landing {:?}",
            pick(|f| f.total_bps),
            pick(|f| f.venue_gap_bps),
            pick(|f| f.fee_impact_bps),
            pick(|f| f.unsplit_bps),
            pick(|f| f.residual_bps),
            pick(|f| f.landing_bps.unwrap_or(0.0)),
        );
        for s in &r.sandwiches {
            println!("  sandwich {} on {}: victims {:?}, loss {:?}", s.dex, s.pool, s.victims, s.victim_loss_usd);
            assert!(r.fills.iter().any(|f| f.sandwiched), "{name}: a sandwich but no victim fill marked");
        }
        match name.as_str() {
            // a real sandwich on a Meteora DAMM v2 pool: the same wallet buys before a $118 buy
            // and sells everything back after it for more SOL than it paid
            "477455532.ftb.gz" => {
                assert_eq!(r.sandwiches.len(), 1, "{name}");
                let s = &r.sandwiches[0];
                assert!(s.back_out > s.front_in && s.victims.len() == 1, "{s:?}");
                let move_bps = (s.front_move.unwrap() - 1.0) * 1e4;
                let v = r.fills.iter().find(|f| f.tx_index == s.victims[0].0).unwrap();
                assert!(v.sandwiched && v.role == Role::Trader);
                // the victim's sandwich loss is the front-run's price move, give or take the
                // difference between pool and reference prices
                assert!((v.sandwich_bps / move_bps - 1.0).abs() < 0.1, "victim {} bps vs move {move_bps} bps", v.sandwich_bps);
                let roles: Vec<Role> =
                    r.fills.iter().filter(|f| f.tx_index == s.front.0 || f.tx_index == s.back.0).map(|f| f.role).collect();
                assert_eq!(roles, vec![Role::SandwichFront, Role::SandwichBack]);
            }
            // volume bots: buy, others trade, sell the same amount back at a loss. Not sandwiches.
            "477455513.ftb.gz" | "477455528.ftb.gz" => assert!(r.sandwiches.is_empty(), "{name}: {:?}", r.sandwiches),
            _ => {}
        }
    }
}

#[test]
#[ignore = "prints details; run with --ignored --nocapture"]
fn print_fees_and_sandwiches() {
    for (name, txs) in blocks() {
        let prices = pool_implied_prices(&txs);
        let r = analyse_slot(&txs, &prices);
        let zero = r.fills.iter().filter(|f| f.priority_fee == 0 && f.tip_lamports == 0).count();
        println!("{name}: {} fills, {zero} with no priority fee and no tip", r.fills.len());
        for f in r.fills.iter().take(8) {
            println!(
                "  {} fee {} prio {} tip {} {} notional ${:.2} landing {:?}",
                &f.signature[..10],
                f.base_fee + f.priority_fee,
                f.priority_fee,
                f.tip_lamports,
                f.tip_service,
                f.notional_usd,
                f.landing_bps
            );
        }
        for s in &r.sandwiches {
            println!("  sandwich {s:#?}");
            for f in
                r.fills.iter().filter(|f| f.tx_index == s.front.0 || f.tx_index == s.back.0 || s.victims.iter().any(|v| v.0 == f.tx_index))
            {
                println!(
                    "    {:?} {} total {:.1} venue {:.1} fee+impact {:.1} sandwich {:.1} ${:.2}",
                    f.role, f.tx_index, f.total_bps, f.venue_gap_bps, f.fee_impact_bps, f.sandwich_bps, f.notional_usd
                );
            }
        }
    }
}

#[test]
fn raw_copies_follow_raw_keep() {
    let (mut swaps, mut all, mut unpriced) = (0, 0, 0);
    for p in block_files() {
        for blob in filltax_core::blockfile::read(&p).unwrap() {
            let view = compact::decode(&blob).unwrap();
            let d = decode(&view);
            let row = |raw| build(&view, &d, 0, 0, &Default::default(), raw);
            let Some(a) = row(RawKeep::All) else { continue };
            swaps += 1;
            let has_unpriced = a.legs.iter().any(|l| l.price_before.is_none());
            // arb-like transactions never get a raw copy; the rest do under `all`
            assert_eq!(a.raw.is_some(), !a.tx.arb_like, "{}", a.tx.signature);
            assert_eq!(a.tx.raw_stored, a.raw.is_some());
            let u = row(RawKeep::Unpriced).unwrap();
            assert_eq!(u.raw.is_some(), !u.tx.arb_like && has_unpriced, "{}", u.tx.signature);
            assert!(row(RawKeep::Off).unwrap().raw.is_none());
            // the decoded rows don't depend on the raw policy
            assert_eq!(u.legs.len(), a.legs.len());
            all += usize::from(a.raw.is_some());
            unpriced += usize::from(u.raw.is_some());
        }
    }
    println!("{swaps} swap transactions: raw copies {all} with RAW_KEEP=all, {unpriced} with RAW_KEEP=unpriced");
    assert!(unpriced < all);
}

#[test]
#[ignore = "prints which DEXes' legs have no pool price; run with --ignored --nocapture"]
fn print_unpriced_by_dex() {
    let mut by_dex: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut fills = (0usize, 0usize);
    for p in block_files() {
        for blob in filltax_core::blockfile::read(&p).unwrap() {
            let view = compact::decode(&blob).unwrap();
            let d = decode(&view);
            if d.legs.is_empty() {
                continue;
            }
            if !d.summary.arb_like {
                fills.0 += 1;
                fills.1 += usize::from(d.legs.iter().any(|l| l.price_before.is_none()));
            }
            for l in d.legs.iter().filter(|_| !d.summary.arb_like) {
                let e = by_dex.entry(l.dex.to_string()).or_default();
                e.0 += 1;
                e.1 += usize::from(l.price_before.is_none());
            }
        }
    }
    let total: usize = by_dex.values().map(|v| v.0).sum();
    println!("{} non-arb swap transactions, {} with an unpriced leg; {total} legs", fills.0, fills.1);
    let mut v: Vec<_> = by_dex.into_iter().collect();
    v.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
    for (dex, (n, u)) in v {
        println!("  {dex:<20} {n:>5} legs ({:>4.1}%), {u:>4} unpriced", 100.0 * n as f64 / total as f64);
    }
}
