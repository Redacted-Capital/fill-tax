//! `filltax costs`: prices every captured fill against CoinGecko, splits the cost four ways
//! and finds sandwiches, from the stored `txs`, `swap_legs` and `prices` rows. Writes
//! `fill_costs` and `sandwiches`; rerunning a span replaces its rows.

use anyhow::Result;
use filltax_core::Config;
use filltax_core::costs::{SeriesBook, Skip, TxIn, analyse_slot};
use filltax_core::rows::{FillCostRow, LegRow, SandwichRow, TxRow, now_ms};
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};

pub struct Args {
    /// Start of the span (unix seconds); default: `minutes` before now.
    pub from: Option<u32>,
    pub minutes: u32,
}

/// Rows are read and priced this many seconds at a time, to bound memory.
const CHUNK_S: u32 = 300;

#[derive(clickhouse::Row, serde::Deserialize)]
struct PricePoint {
    mint: String,
    ts: u32,
    price_usd: f64,
}

/// The rows `FINAL` would return, without it: of the rows sharing a sorting key, the one with the
/// highest `decoder_version` (`txs` and `swap_legs` are `ReplacingMergeTree(decoder_version)`).
/// Neither table is sorted by time, so `FINAL` merged the whole day's partition in key order to
/// return a few minutes of rows, and on a busy day that went over the per-query memory limit. A
/// plain read streams and holds only the chunk.
fn latest<T, K: std::hash::Hash + Eq>(rows: Vec<T>, key: impl Fn(&T) -> K, version: impl Fn(&T) -> u16) -> Vec<T> {
    let mut best: HashMap<K, T> = HashMap::with_capacity(rows.len());
    for r in rows {
        match best.entry(key(&r)) {
            Entry::Occupied(mut e) => {
                if version(&r) >= version(e.get()) {
                    e.insert(r);
                }
            }
            Entry::Vacant(e) => {
                e.insert(r);
            }
        }
    }
    best.into_values().collect()
}

/// CoinGecko onchain prices around [from, to), allowing `gap` either side.
async fn price_book(ch: &clickhouse::Client, from: u32, to: u32, gap: u32) -> Result<SeriesBook> {
    let rows: Vec<PricePoint> = ch
        .query("SELECT mint, toUInt32(ts) AS ts, price_usd FROM prices WHERE source = 'onchain' AND ts >= ? AND ts < ?")
        .bind(from.saturating_sub(gap))
        .bind(to.saturating_add(gap))
        .fetch_all()
        .await?;
    let mut book = SeriesBook::new(gap);
    for p in &rows {
        book.push(&p.mint, p.ts, p.price_usd);
    }
    book.finish();
    Ok(book)
}

pub async fn run(cfg: &Config, ch: clickhouse::Client, a: Args) -> Result<()> {
    let now = (now_ms() / 1000) as u32;
    let from = a.from.unwrap_or(now.saturating_sub(a.minutes * 60));
    let to = from.saturating_add(a.minutes * 60).min(now);
    // prices further than three poll intervals from a fill are too stale to use
    let gap = (cfg.poll_interval_s * 3).min(u64::from(u32::MAX)) as u32;
    // only fills in watchlist tokens, once there is a watchlist
    let watch: HashSet<String> = filltax_core::watch::latest(&ch).await?.mints.into_iter().collect();

    let (mut fills, mut sandwiches, mut skipped) = (0usize, 0usize, HashMap::<Skip, usize>::new());
    let mut totals: Vec<f64> = Vec::new();
    let mut outliers = 0usize;
    let mut t = from;
    while t < to {
        let t2 = (t + CHUNK_S).min(to);
        let txs: Vec<TxRow> =
            ch.query("SELECT ?fields FROM txs WHERE block_time >= ? AND block_time < ?").bind(t).bind(t2).fetch_all().await?;
        let txs = latest(txs, |r| (r.slot, r.tx_index), |r| r.decoder_version);
        let legs: Vec<LegRow> =
            ch.query("SELECT ?fields FROM swap_legs WHERE block_time >= ? AND block_time < ?").bind(t).bind(t2).fetch_all().await?;
        let legs = latest(legs, |r| (r.pool.clone(), r.slot, r.tx_index, r.leg_idx), |r| r.decoder_version);
        let book = price_book(&ch, t, t2, gap).await?;
        let mut legs_of: HashMap<(u64, u32), Vec<LegRow>> = HashMap::new();
        for l in legs {
            legs_of.entry((l.slot, l.tx_index)).or_default().push(l);
        }
        let mut by_slot: BTreeMap<u64, Vec<TxIn>> = BTreeMap::new();
        for tx in &txs {
            let legs = legs_of.get(&(tx.slot, tx.tx_index)).map(Vec::as_slice).unwrap_or(&[]);
            if !legs.is_empty() {
                by_slot.entry(tx.slot).or_default().push(TxIn::from_rows(tx, legs));
            }
        }
        let computed_at = (now_ms() / 1000) as u32;
        let (mut fill_rows, mut sandwich_rows) = (Vec::new(), Vec::new());
        for (_, mut slot_txs) in by_slot {
            slot_txs.sort_by_key(|t| t.tx_index);
            let r = analyse_slot(&slot_txs, &book);
            for (k, n) in r.skipped {
                *skipped.entry(k).or_default() += n;
            }
            for f in r.fills.iter().filter(|f| watch.is_empty() || watch.contains(&f.token)) {
                if filltax_core::costs::is_outlier(f.total_bps, f.venue_gap_bps, f.landing_bps) {
                    outliers += 1;
                } else {
                    totals.push(f.total_bps);
                }
                fill_rows.push(FillCostRow::from_cost(f, computed_at));
            }
            sandwich_rows.extend(r.sandwiches.iter().map(|s| SandwichRow::from_sandwich(s, computed_at)));
        }
        filltax_core::ch::insert_rows(&ch, "fill_costs", &fill_rows).await?;
        filltax_core::ch::insert_rows(&ch, "sandwiches", &sandwich_rows).await?;
        fills += fill_rows.len();
        sandwiches += sandwich_rows.len();
        tracing::debug!(from = t, fills = fill_rows.len(), sandwiches = sandwich_rows.len(), "costs");
        t = t2;
    }
    totals.sort_by(f64::total_cmp);
    let median = totals.get(totals.len() / 2).map_or("n/a".to_string(), |m| format!("{m:.1} bps"));
    let bound = filltax_core::costs::OUTLIER_BPS;
    println!(
        "{fills} fills priced, {sandwiches} sandwiches, median total cost {median} ({outliers} outliers beyond ±{bound} bps left out)"
    );
    let mut sk: Vec<_> = skipped.into_iter().collect();
    sk.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (k, n) in sk {
        println!("  skipped {n:>8}  {k:?}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::latest;

    #[test]
    fn latest_keeps_the_highest_version_per_key_like_final() {
        // (key, decoder_version, tag)
        let rows = vec![(1, 3, "a"), (2, 1, "b"), (1, 5, "c"), (1, 4, "d"), (3, 2, "e"), (2, 1, "f")];
        let mut out = latest(rows, |r| r.0, |r| r.1);
        out.sort();
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], (1, 5, "c"));
        assert_eq!((out[1].0, out[1].1), (2, 1)); // either copy: a replayed row is identical
        assert_eq!(out[2], (3, 2, "e"));
    }
}
