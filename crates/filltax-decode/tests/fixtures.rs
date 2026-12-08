//! Decoder checks on real mainnet transactions saved by `filltax fixture`.
//!
//! The assertions are invariants that hold for any correct decode, so they need no
//! hand-written expected values:
//! - the compact blob decodes back to the identical `TxView`;
//! - replaying every decoded token movement from the pre-balances reproduces every
//!   post-balance (so no transfer, mint or burn was missed);
//! - a standard AMM's pool account is owned by that DEX's program (owners fetched with the fixture);
//! - for a single-leg trade by the trader, their net balance changes equal the leg amounts;
//! - no leg is a mirror image of another (the user side mistaken for a pool).

use filltax_decode::movements::{self, Asset};
use filltax_decode::programs::{Curve, Registry};
use filltax_decode::rpc_json::from_rpc_json;
use filltax_decode::{compact, decode, tree};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

fn fixtures() -> Vec<(String, Value)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut out: Vec<(String, Value)> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let v: Value = serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap();
            (name, v)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!out.is_empty(), "no fixtures in {}", dir.display());
    out
}

#[test]
fn compact_roundtrip() {
    for (name, fx) in fixtures() {
        let view = from_rpc_json(&fx["rpc"], None, None, None).unwrap();
        let blob = compact::encode(&view);
        let back = compact::decode(&blob).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(back, view, "{name}: compact roundtrip differs");
    }
}

#[test]
fn token_replay_matches_post_balances() {
    let wsol = Registry::get().wsol;
    for (name, fx) in fixtures() {
        let view = from_rpc_json(&fx["rpc"], None, None, None).unwrap();
        let invs = tree::flatten(&view);
        let tokens = movements::token_accounts(&view);
        let mut moves = movements::extract(&view, &invs, &tokens);
        movements::infer_transfer_fees(&mut moves, &tokens);
        let mut bal: HashMap<u8, i128> = tokens.iter().map(|(i, t)| (*i, i128::from(t.pre.unwrap_or(0)))).collect();
        for m in &moves {
            if let Asset::Token(_) = m.asset {
                if let Some(f) = m.from {
                    *bal.entry(f).or_default() -= i128::from(m.amount);
                }
                if let Some(t) = m.to {
                    *bal.entry(t).or_default() += i128::from(m.amount - m.fee);
                }
            }
        }
        for (idx, t) in &tokens {
            if t.mint == Some(wsol) {
                continue; // native SOL accounts also change via lamports (wrap, sync, close)
            }
            if let Some(post) = t.post {
                assert_eq!(bal[idx], i128::from(post), "{name}: token account {idx} replayed balance != post");
            }
        }
    }
}

#[test]
fn legs_are_consistent() {
    let reg = Registry::get();
    for (name, fx) in fixtures() {
        let view = from_rpc_json(&fx["rpc"], None, None, None).unwrap();
        let d = decode(&view);
        let owners = fx["owners"].as_object().unwrap();
        println!("{name}: route={} trader={} legs={}", d.summary.route, d.summary.trader, d.legs.len());
        for l in &d.legs {
            println!(
                "  {:>16} prog={} pool={}{} {} {} -> {} {} price_before={:?}",
                l.dex,
                &l.program.to_b58()[..8],
                l.pool,
                if l.pool_is_authority { "(auth)" } else { "" },
                l.amount_in,
                &l.mint_in.to_b58()[..6],
                l.amount_out,
                &l.mint_out.to_b58()[..6],
                l.price_before
            );
            assert_ne!(l.mint_in, l.mint_out, "{name}: leg with same mint in and out");
            assert!(l.amount_in > 0 && l.amount_out > 0, "{name}: zero-amount leg");
            // standard AMM and bonding-curve designs keep the pool in an account the DEX
            // program owns; prop AMMs and order books may use companion programs
            let standard =
                reg.dex(&l.program).is_some_and(|d| matches!(d.curve, Curve::ConstantProduct | Curve::Concentrated | Curve::BondingCurve));
            if standard && !l.pool_is_authority {
                let owner = owners.get(&l.pool.to_b58()).and_then(Value::as_str);
                assert_eq!(owner, Some(l.program.to_b58().as_str()), "{name}: {} pool {} not owned by its program", l.dex, l.pool);
            }
        }
        for (i, a) in d.legs.iter().enumerate() {
            for b in &d.legs[i + 1..] {
                let mirror = a.ord == b.ord
                    && a.mint_in == b.mint_out
                    && a.mint_out == b.mint_in
                    && a.amount_in == b.amount_out
                    && a.amount_out == b.amount_in;
                assert!(!mirror, "{name}: mirrored legs at ord {}", a.ord);
            }
        }
        for (mint, to, amt) in &d.summary.platform_fees {
            println!("    platform fee {amt} {} -> {}", &mint.to_b58()[..6], &to.to_b58()[..8]);
        }
        if d.legs.len() == 1 && d.legs[0].user == Some(d.summary.trader) {
            let l = &d.legs[0];
            let delta = |m| d.summary.deltas.iter().find(|(k, _)| *k == m).map(|(_, v)| *v).unwrap_or(0);
            let fees = |m| d.summary.platform_fees.iter().filter(|(k, _, _)| *k == m).map(|(_, _, a)| i128::from(*a)).sum::<i128>();
            assert_eq!(delta(l.mint_out) + fees(l.mint_out), i128::from(l.amount_out), "{name}: trader gain != amount_out");
            assert_eq!(delta(l.mint_in) + fees(l.mint_in), -i128::from(l.amount_in_total), "{name}: trader cost != amount_in_total");
        }
    }
}

/// Pool prices before and after each swap, from vault balances or the pool's own event:
/// - every swap moves the pool's price against the trader (`after <= before`);
/// - the fill price (out per in) is no better than the price before (fees and impact are
///   costs), and no worse than the price after less the largest fee any of these pools charges.
#[test]
fn pool_prices_bracket_the_fill() {
    let mut priced = HashMap::<&'static str, usize>::new();
    for (name, fx) in fixtures() {
        let view = from_rpc_json(&fx["rpc"], None, None, None).unwrap();
        for leg in decode(&view).legs {
            let (Some(before), Some(after)) = (leg.price_before, leg.price_after) else { continue };
            *priced.entry(leg.dex).or_default() += 1;
            let ui = |a: u64, d: u8| a as f64 / 10f64.powi(i32::from(d));
            let fill = ui(leg.amount_out + leg.fee_out, leg.decimals_out) / ui(leg.amount_in, leg.decimals_in);
            let cost_bps = (1.0 - fill / before) * 1e4;
            let move_bps = (1.0 - after / before) * 1e4;
            println!(
                "{name:<36} {:<16} {:<17} before {before:<12.6e} after {after:<12.6e} fill {fill:<12.6e} cost {cost_bps:>8.2} bps, move {move_bps:>8.2} bps",
                leg.dex,
                leg.price_source.as_str()
            );
            assert!(after <= before * (1.0 + 1e-9), "{name} {}: price moved for the trader", leg.dex);
            // rounding of small amounts aside, the fill can't beat the pre-trade price
            let tol = 2.0 / (leg.amount_out.min(leg.amount_in).max(1) as f64);
            assert!(fill <= before * (1.0 + 1e-6 + tol), "{name} {}: fill {fill} better than pool price {before}", leg.dex);
            assert!(fill >= after * (1.0 - 0.1 - tol), "{name} {}: fill {fill} far below the price after {after}", leg.dex);
        }
    }
    println!("{priced:?}");
    for dex in
        ["orca_whirlpool", "raydium_clmm", "meteora_dlmm", "meteora_damm_v2", "raydium_cpmm", "raydium_amm_v4", "pumpfun", "pumpswap"]
    {
        assert!(priced.contains_key(dex), "no {dex} leg was priced");
    }
}
