//! `filltax fixture fetch`: saves real transactions from a public RPC as decoder test fixtures.
//!
//! Each fixture holds the `getTransaction` result plus the owner program of every account key,
//! so tests can check that a decoded pool account really belongs to the DEX program.

use crate::rpc::Rpc;
use anyhow::{Context, Result};
use filltax_decode::{decode, rpc_json::from_rpc_json};
use serde_json::{Value, json};
use std::path::PathBuf;

pub struct FetchArgs {
    pub rpc_url: String,
    pub sigs: Vec<String>,
    pub program: Option<String>,
    pub n: usize,
    pub label: String,
    pub out_dir: PathBuf,
    /// How many recent signatures of the program to look through.
    pub scan: usize,
    /// Keep only this transaction version: legacy, v0 or v1.
    pub version: Option<String>,
    /// Keep only trader fills (not arb-like round trips).
    pub fills_only: bool,
}

pub async fn fetch(a: FetchArgs) -> Result<()> {
    let rpc = Rpc::new(&a.rpc_url)?;
    let mut sigs = a.sigs.clone();
    if let Some(p) = &a.program {
        // recent successful transactions that invoke the program and decode to at least one leg
        let cands = rpc.signatures_for(p, a.scan).await?;
        let mut found = 0;
        for (sig, ok) in cands {
            if !ok || found >= a.n {
                continue;
            }
            let Ok(tx) = rpc.get_transaction(&sig).await else { continue };
            let Ok(view) = from_rpc_json(&tx, None, None, None) else { continue };
            if a.version.as_deref().is_some_and(|v| !format!("{:?}", view.version).eq_ignore_ascii_case(v)) {
                continue;
            }
            let d = decode(&view);
            if a.fills_only && d.summary.arb_like {
                continue;
            }
            if d.legs.iter().any(|l| l.program.to_b58() == *p || l.caller.is_some_and(|c| c.to_b58() == *p)) {
                sigs.push(sig);
                found += 1;
            }
        }
        if found < a.n {
            tracing::warn!(program = %p, found, wanted = a.n, "fewer matching transactions than asked");
        }
    }
    std::fs::create_dir_all(&a.out_dir)?;
    for sig in sigs {
        let tx = rpc.get_transaction(&sig).await.with_context(|| format!("getTransaction {sig}"))?;
        anyhow::ensure!(!tx.is_null(), "transaction {sig} not found");
        let view = from_rpc_json(&tx, None, None, None)?;
        let keys: Vec<String> = view.keys.iter().map(|k| k.to_b58()).collect();
        let owners = rpc.owners(&keys).await?;
        let owners: serde_json::Map<String, Value> =
            keys.iter().zip(owners).filter_map(|(k, o)| o.map(|o| (k.clone(), Value::String(o)))).collect();
        let path = a.out_dir.join(format!("{}-{}.json", a.label, &sig[..12]));
        std::fs::write(&path, serde_json::to_vec_pretty(&json!({"signature": sig, "rpc": tx, "owners": owners}))?)?;
        let d = decode(&view);
        println!(
            "{}  version={:?} legs={} route={} arb_like={} -> {}",
            sig,
            view.version,
            d.legs.len(),
            d.summary.route,
            d.summary.arb_like,
            path.display()
        );
        for l in &d.legs {
            println!(
                "    {} pool={} {} {} -> {} {} (price_before={:?})",
                l.dex, l.pool, l.amount_in, l.mint_in, l.amount_out, l.mint_out, l.price_before
            );
        }
    }
    Ok(())
}
