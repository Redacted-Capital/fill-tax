//! `collect --source rpc-blocks`: the collector pipeline fed by JSON-RPC `getBlock`, so the
//! whole write path can be tested without gRPC access. It applies the same account filter as
//! the stream (any filter account among the transaction's keys), or none with `--all`.

use super::grpc::Accounts;
use super::pipeline::Pipeline;
use crate::rpc::Rpc;
use anyhow::Result;
use filltax_core::Config;
use filltax_core::rows::{BlockRow, now_ms};
use filltax_decode::rpc_json::from_rpc_json;
use serde_json::Value;
use std::collections::HashSet;

pub struct Args {
    pub slots: u64,
    pub from_slot: Option<u64>,
    pub all: bool,
    pub test_filter: bool,
}

fn tx_keys(tx: &Value) -> impl Iterator<Item = &str> {
    let msg_keys = tx.pointer("/transaction/message/accountKeys").and_then(Value::as_array).into_iter().flatten();
    let loaded = ["writable", "readonly"]
        .into_iter()
        .filter_map(move |k| tx.pointer(&format!("/meta/loadedAddresses/{k}")).and_then(Value::as_array))
        .flatten();
    msg_keys.chain(loaded).filter_map(Value::as_str)
}

pub async fn collect(cfg: &Config, ch: clickhouse::Client, a: Args) -> Result<()> {
    let rpc = Rpc::new(&cfg.solana_rpc_url)?;
    let accounts: Option<HashSet<String>> =
        if a.all { None } else { Some(super::grpc::load_accounts(cfg, &ch, a.test_filter).await?.list().into_iter().collect()) };
    let watch = match (&accounts, a.all || a.test_filter) {
        (Some(_), false) => match super::grpc::load_accounts(cfg, &ch, false).await? {
            Accounts::Watchlist(f) => f.mint_set(),
            _ => Default::default(),
        },
        _ => Default::default(),
    };
    let mut p = Pipeline::new(cfg, ch, "rpc-blocks", watch);
    p.filter_accounts = accounts.as_ref().map_or(0, HashSet::len);
    let start = match a.from_slot {
        Some(s) => s,
        None => rpc.get_slot().await?.saturating_sub(a.slots + 5),
    };
    let (mut seen, mut kept, mut slot) = (0usize, 0usize, start);
    let (mut done, mut failures) = (0u64, 0u32);
    while done < a.slots {
        let block = match rpc.get_block(slot).await {
            Ok(b) if b.is_object() => b,
            // the node answered: skipped slot, or no block there (yet)
            Ok(_) => {
                slot += 1;
                continue;
            }
            Err(e) if e.to_string().contains("rpc error") => {
                slot += 1;
                continue;
            }
            // no answer (rate limit, timeout): retry the slot, but don't walk on forever
            Err(e) => {
                failures += 1;
                anyhow::ensure!(failures < 3, "getBlock failed {failures} times in a row at slot {slot}: {e}");
                tracing::warn!(slot, error = %e, "getBlock failed; retrying");
                continue;
            }
        };
        failures = 0;
        let block_time = block.get("blockTime").and_then(Value::as_i64).unwrap_or(now_ms() / 1000);
        let txs = block.get("transactions").and_then(Value::as_array).cloned().unwrap_or_default();
        p.on_block(BlockRow {
            slot,
            block_time: block_time.max(0) as u32,
            block_height: block.get("blockHeight").and_then(Value::as_u64),
            parent_slot: block.get("parentSlot").and_then(Value::as_u64).unwrap_or(0),
            tx_count: txs.len() as u64,
        })
        .await?;
        for (i, tx) in txs.iter().enumerate() {
            seen += 1;
            if tx.pointer("/meta/err").is_some_and(|e| !e.is_null()) {
                continue;
            }
            if let Some(acc) = &accounts
                && !tx_keys(tx).any(|k| acc.contains(k))
            {
                continue;
            }
            match from_rpc_json(tx, Some(slot), Some(block_time), Some(i as u32)) {
                Ok(view) => {
                    kept += 1;
                    p.on_tx(view, now_ms()).await?;
                }
                Err(e) => {
                    tracing::warn!(error = %e, slot, index = i, "could not read transaction");
                    p.decode_error();
                }
            }
        }
        // the next getBlock can take longer than ClickHouse waits on an open insert
        p.flush().await?;
        tracing::info!(slot, txs = txs.len(), "block");
        done += 1;
        slot += 1;
    }
    println!("{done} blocks from slot {start}: {seen} transactions, {kept} passed the filter");
    p.finish().await
}
