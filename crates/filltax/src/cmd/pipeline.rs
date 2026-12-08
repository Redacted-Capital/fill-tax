//! What the collector does with each transaction and block, whatever the source: decode,
//! attach the block time, build rows, write them in batches, watch the disk and report stats.

use anyhow::Result;
use clickhouse::Client;
use filltax_core::Config;
use filltax_core::ch::{Sink, free_bytes};
use filltax_core::config::RawKeep;
use filltax_core::rows::{BlockRow, StatsRow, build, now_ms};
use filltax_decode::{Pubkey, TxView, decode};
use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

const GB: u64 = 1 << 30;
/// Transactions wait this many slots for their block's time before we fall back to the
/// time they were received.
const MAX_WAIT_SLOTS: u64 = 150;

pub struct Pipeline {
    cfg: Config,
    ch: Client,
    sink: Sink,
    source: &'static str,
    watch: HashSet<Pubkey>,
    block_times: BTreeMap<u64, u32>,
    pending: BTreeMap<u64, Vec<(TxView, i64)>>,
    stats: StatsRow,
    minute_started: Instant,
    last_disk_check: Option<Instant>,
    keep_raw: bool,
    halted: bool,
    pub last_slot: u64,
    pub filter_accounts: usize,
    pub reconnects: u16,
    latest_block_time: u32,
}

impl Pipeline {
    pub fn new(cfg: &Config, ch: Client, source: &'static str, watch: HashSet<Pubkey>) -> Self {
        Pipeline {
            cfg: cfg.clone(),
            sink: Sink::new(&ch),
            ch,
            source,
            watch,
            block_times: BTreeMap::new(),
            pending: BTreeMap::new(),
            stats: StatsRow::default(),
            minute_started: Instant::now(),
            last_disk_check: None,
            keep_raw: true,
            halted: false,
            last_slot: 0,
            filter_accounts: 0,
            reconnects: 0,
            latest_block_time: 0,
        }
    }

    pub fn set_watch(&mut self, watch: HashSet<Pubkey>) {
        self.watch = watch;
    }

    pub async fn on_tx(&mut self, view: TxView, received_at: i64) -> Result<()> {
        if view.failed {
            return Ok(());
        }
        self.last_slot = self.last_slot.max(view.slot);
        match self.block_times.get(&view.slot) {
            Some(&t) => self.write_tx(&view, t, received_at).await,
            None => {
                self.pending.entry(view.slot).or_default().push((view, received_at));
                Ok(())
            }
        }
    }

    pub async fn on_block(&mut self, b: BlockRow) -> Result<()> {
        self.block_times.insert(b.slot, b.block_time);
        self.latest_block_time = self.latest_block_time.max(b.block_time);
        while self.block_times.len() > 2000 {
            self.block_times.pop_first();
        }
        if let Some(txs) = self.pending.remove(&b.slot) {
            for (view, rx) in txs {
                self.write_tx(&view, b.block_time, rx).await?;
            }
        }
        // blocks whose meta never came: use the receive time
        let stale: Vec<u64> = self.pending.range(..b.slot.saturating_sub(MAX_WAIT_SLOTS)).map(|(s, _)| *s).collect();
        for s in stale {
            for (view, rx) in self.pending.remove(&s).unwrap_or_default() {
                self.write_tx(&view, (rx / 1000) as u32, rx).await?;
            }
        }
        if !self.halted {
            self.sink.block(&b).await?;
        }
        Ok(())
    }

    async fn write_tx(&mut self, view: &TxView, block_time: u32, received_at: i64) -> Result<()> {
        let decoded = decode(view);
        let raw = if self.keep_raw { self.cfg.raw_keep } else { RawKeep::Off };
        let Some(rows) = build(view, &decoded, block_time, received_at, &self.watch, raw) else {
            return Ok(());
        };
        self.stats.txs += 1;
        self.stats.legs += rows.legs.len() as u32;
        self.stats.arb_like += u32::from(rows.tx.arb_like);
        self.stats.raw_rows += u32::from(rows.raw.is_some());
        if !self.halted {
            self.sink.tx(&rows).await?;
        }
        Ok(())
    }

    pub fn decode_error(&mut self) {
        self.stats.decode_errors += 1;
    }

    /// Call about once a second: flushes batches, checks the disk each minute and writes the
    /// minute's stats row.
    pub async fn tick(&mut self) -> Result<()> {
        if self.last_disk_check.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            self.last_disk_check = Some(Instant::now());
            match free_bytes(&self.ch).await {
                Ok(free) => {
                    let keep_raw = free > self.cfg.raw_pause_free_gb * GB;
                    let halted = free < self.cfg.halt_free_gb * GB;
                    if keep_raw != self.keep_raw {
                        tracing::warn!(free_gb = free / GB, keep_raw, "disk guard: raw blob storage changed");
                    }
                    if halted != self.halted {
                        tracing::error!(free_gb = free / GB, halted, "disk guard: inserts halted/resumed");
                    }
                    self.keep_raw = keep_raw;
                    self.halted = halted;
                }
                Err(e) => tracing::warn!(error = %e, "disk check failed"),
            }
        }
        self.sink.commit().await?;
        if self.minute_started.elapsed() >= Duration::from_secs(60) {
            self.flush_stats().await?;
        }
        Ok(())
    }

    /// Write everything buffered now (see `Sink::flush`).
    pub async fn flush(&mut self) -> Result<()> {
        self.tick().await?;
        self.sink.flush().await
    }

    async fn flush_stats(&mut self) -> Result<()> {
        let now_s = now_ms() / 1000;
        let mut row = std::mem::take(&mut self.stats);
        row.minute = (now_s - now_s % 60) as u32;
        row.source = self.source.to_string();
        row.raw_bytes = std::mem::take(&mut self.sink.raw_bytes);
        row.last_slot = self.last_slot;
        row.lag_s = if self.latest_block_time > 0 { now_s - i64::from(self.latest_block_time) } else { 0 };
        row.filter_accounts = self.filter_accounts.min(usize::from(u16::MAX)) as u16;
        row.reconnects = std::mem::take(&mut self.reconnects);
        row.raw_paused = !self.keep_raw;
        row.halted = self.halted;
        tracing::info!(
            txs = row.txs,
            legs = row.legs,
            arb_like = row.arb_like,
            raw_kb = row.raw_bytes / 1024,
            decode_errors = row.decode_errors,
            last_slot = row.last_slot,
            lag_s = row.lag_s,
            "minute"
        );
        filltax_core::ch::insert_rows(&self.ch, "collector_stats", &[row]).await?;
        self.minute_started = Instant::now();
        Ok(())
    }

    /// Write whatever is buffered (pending transactions use their receive time).
    pub async fn finish(mut self) -> Result<()> {
        let pending = std::mem::take(&mut self.pending);
        for (_, txs) in pending {
            for (view, rx) in txs {
                self.write_tx(&view, (rx / 1000) as u32, rx).await?;
            }
        }
        self.flush_stats().await?;
        self.sink.end().await
    }
}
