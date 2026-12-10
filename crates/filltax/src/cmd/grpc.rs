//! The Yellowstone gRPC source: `collect --source grpc` and `check-grpc`.
//!
//! One subscription: successful non-vote transactions that touch any filter account, plus
//! block meta for block times, at Confirmed. Pings are answered, reconnects resume from a
//! little before the last slot written, and the filter is reloaded every 10 minutes and sent
//! on the open stream so there is no gap.

use super::pipeline::Pipeline;
use anyhow::{Context, Result, bail};
use filltax_core::Config;
use filltax_core::config::FilterMode;
use filltax_core::rows::{BlockRow, now_ms};
use filltax_core::watch::{self, Filter};
use filltax_decode::programs::Registry;
use filltax_decode::proto::from_proto;
use futures::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tonic::Code;
use yellowstone_grpc_client::{ClientTlsConfig, GeyserGrpcClient};
use yellowstone_grpc_proto::prelude::*;

/// What to subscribe to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Accounts {
    /// The latest watchlist (mints + subscribed pools).
    Watchlist(Filter),
    /// Every known DEX program (FILTER_MODE=programs).
    Programs(Vec<String>),
    /// A few busy DEX programs, to test the connection before there is a watchlist.
    Test(Vec<String>),
}

impl Accounts {
    pub fn list(&self) -> Vec<String> {
        match self {
            Accounts::Watchlist(f) => f.accounts(),
            Accounts::Programs(v) | Accounts::Test(v) => v.clone(),
        }
    }
}

pub fn test_accounts() -> Vec<String> {
    // PumpSwap and Orca Whirlpool: busy enough to see a transaction within seconds
    vec!["pAMMBay6oceH9fJKBRHGP5D4bD4sWpmSwMn52FMfXEA".into(), "whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc".into()]
}

pub fn program_accounts() -> Vec<String> {
    Registry::get().dex_programs().map(|p| p.to_b58()).collect()
}

pub async fn load_accounts(cfg: &Config, ch: &clickhouse::Client, test: bool) -> Result<Accounts> {
    if test {
        return Ok(Accounts::Test(test_accounts()));
    }
    if cfg.filter_mode == FilterMode::Programs {
        return Ok(Accounts::Programs(program_accounts()));
    }
    let f = watch::latest(ch).await?;
    if f.mints.is_empty() {
        bail!("no watchlist in ClickHouse yet: run `filltax refresh` first (it needs COINGECKO_API_KEY)");
    }
    Ok(Accounts::Watchlist(f))
}

/// The subscription: the accounts split into transaction filters of at most `per_filter` each
/// (providers cap `account_include` per filter). A transaction that matches several filters
/// still arrives once.
pub fn request(accounts: &[String], per_filter: usize, from_slot: Option<u64>) -> SubscribeRequest {
    let mut transactions = HashMap::new();
    for (i, chunk) in accounts.chunks(per_filter.max(1)).enumerate() {
        transactions.insert(
            if i == 0 { "filltax".to_string() } else { format!("filltax-{i}") },
            SubscribeRequestFilterTransactions {
                vote: Some(false),
                failed: Some(false),
                account_include: chunk.to_vec(),
                ..Default::default()
            },
        );
    }
    let mut blocks_meta = HashMap::new();
    blocks_meta.insert("filltax".to_string(), SubscribeRequestFilterBlocksMeta {});
    SubscribeRequest { transactions, blocks_meta, commitment: Some(CommitmentLevel::Confirmed as i32), from_slot, ..Default::default() }
}

fn ping() -> SubscribeRequest {
    SubscribeRequest { ping: Some(SubscribeRequestPing { id: 1 }), ..Default::default() }
}

pub async fn connect(cfg: &Config) -> Result<GeyserGrpcClient> {
    let (endpoint, token) = cfg.grpc()?;
    let mut b = GeyserGrpcClient::build_from_shared(endpoint)
        .context("GRPC_ENDPOINT is not a valid URL")?
        .x_token(token)
        .context("GRPC_X_TOKEN is not a valid header value")?
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(10))
        .max_decoding_message_size(64 * 1024 * 1024)
        .http2_keep_alive_interval(Duration::from_secs(15))
        .keep_alive_while_idle(true);
    if cfg.grpc_endpoint.as_deref().is_some_and(|e| e.starts_with("https://")) {
        b = b.tls_config(ClientTlsConfig::new().with_native_roots())?;
    }
    b.connect().await.context("could not connect to GRPC_ENDPOINT")
}

/// Status codes that mean the provider refused the subscription itself.
fn is_rejection(code: Code) -> bool {
    matches!(
        code,
        Code::InvalidArgument | Code::ResourceExhausted | Code::PermissionDenied | Code::Unauthenticated | Code::FailedPrecondition
    )
}

fn filters_for(n: usize, per_filter: usize) -> usize {
    n.div_ceil(per_filter.max(1)).max(1)
}

fn rejection(n: usize, per_filter: usize, s: &tonic::Status) -> anyhow::Error {
    let filters = filters_for(n, per_filter);
    let hint = if s.message().contains("filters") {
        format!(
            " (the provider allows fewer transaction filters than the {filters} this needs: set FILTER_MAX_ACCOUNTS to the per-filter limit and run `filltax refresh`)"
        )
    } else if s.message().contains("Pubkeys") {
        " (set FILTER_ACCOUNTS_PER_FILTER to the limit it names)".to_string()
    } else {
        String::new()
    };
    anyhow::anyhow!("provider rejected filter of {n} accounts in {filters} filters: {:?}: {}{hint}", s.code(), s.message())
}

fn status_of(e: &yellowstone_grpc_client::GeyserGrpcClientError) -> Option<&tonic::Status> {
    match e {
        yellowstone_grpc_client::GeyserGrpcClientError::TonicStatus(s) => Some(s),
        _ => None,
    }
}

/// `check-grpc`: connect with the .env settings, subscribe with the real filter (or the test
/// filter), print the first transaction update and exit.
pub async fn check(cfg: &Config, ch: &clickhouse::Client, test: bool) -> Result<()> {
    let accounts = load_accounts(cfg, ch, test).await?;
    let list = accounts.list();
    let n = list.len();
    let per = cfg.filter_accounts_per_filter;
    println!(
        "filter: {n} accounts in {} transaction filters ({})",
        filters_for(n, per),
        match &accounts {
            Accounts::Watchlist(f) => format!("{} mints + {} pools", f.mints.len(), f.pools.len()),
            Accounts::Programs(_) => "DEX programs".into(),
            Accounts::Test(_) => "test: PumpSwap + Orca Whirlpool programs".into(),
        }
    );
    if n > cfg.filter_max_accounts {
        bail!("filter has {n} accounts, more than FILTER_MAX_ACCOUNTS={}", cfg.filter_max_accounts);
    }
    let mut client = connect(cfg).await?;
    println!("connected");
    let t0 = Instant::now();
    let (mut sink, mut stream) = client.subscribe_with_request(Some(request(&list, per, None))).await.map_err(|e| match status_of(&e) {
        Some(s) if is_rejection(s.code()) => rejection(n, per, s),
        _ => anyhow::Error::from(e).context("subscribe failed"),
    })?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let msg = tokio::time::timeout_at(deadline, stream.next())
            .await
            .map_err(|_| anyhow::anyhow!("no transaction update within 60 s (filter of {n} accounts)"))?;
        let update = match msg {
            None => bail!("the provider closed the stream before any transaction arrived"),
            Some(Err(s)) if is_rejection(s.code()) => return Err(rejection(n, per, &s)),
            Some(Err(s)) => bail!("stream error: {:?}: {}", s.code(), s.message()),
            Some(Ok(u)) => u,
        };
        match update.update_oneof {
            Some(subscribe_update::UpdateOneof::Ping(_)) => {
                sink.send(ping()).await.ok();
            }
            Some(subscribe_update::UpdateOneof::Transaction(t)) => {
                let info = t.transaction.context("transaction update without transaction")?;
                let size = yellowstone_grpc_proto::prost::Message::encoded_len(&info);
                let view = from_proto(&info, t.slot)?;
                let d = filltax_decode::decode(&view);
                println!(
                    "first transaction after {:.1}s: slot={} signature={} version={:?} proto_bytes={} legs={}",
                    t0.elapsed().as_secs_f64(),
                    t.slot,
                    view.signature_b58(),
                    view.version,
                    size,
                    d.legs.len()
                );
                return Ok(());
            }
            _ => {}
        }
    }
}

/// `collect --source grpc`: runs until an unrecoverable error.
pub async fn collect(cfg: &Config, ch: clickhouse::Client, test: bool) -> Result<()> {
    let mut accounts = load_accounts(cfg, &ch, test).await?;
    let watch_set = match &accounts {
        Accounts::Watchlist(f) => f.mint_set(),
        _ => Default::default(),
    };
    let mut p = Pipeline::new(cfg, ch.clone(), "grpc", watch_set);
    // resume a little before the last slot written, if the provider still holds it
    let last: u64 = ch.query("SELECT max(slot) FROM txs WHERE block_time > now() - INTERVAL 10 MINUTE").fetch_one().await.unwrap_or(0);
    let mut from_slot = (last > 0).then(|| last.saturating_sub(32));
    let mut backoff = 1u64;
    let mut ever_connected = false;
    loop {
        let list = accounts.list();
        let n = list.len();
        if n > cfg.filter_max_accounts {
            bail!("filter has {n} accounts, more than FILTER_MAX_ACCOUNTS={}", cfg.filter_max_accounts);
        }
        p.filter_accounts = n;
        let per = cfg.filter_accounts_per_filter;
        tracing::info!(accounts = n, filters = filters_for(n, per), ?from_slot, "subscribing");
        let mut client = match connect(cfg).await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(error = %e, backoff, "connect failed");
                tokio::time::sleep(Duration::from_secs(backoff)).await;
                backoff = (backoff * 2).min(60);
                continue;
            }
        };
        let sub = client.subscribe_with_request(Some(request(&list, per, from_slot))).await;
        let (mut sink, mut stream) = match sub {
            Ok(x) => x,
            Err(e) => {
                if let Some(s) = status_of(&e) {
                    if from_slot.is_some() && is_rejection(s.code()) {
                        tracing::warn!(code = ?s.code(), msg = s.message(), "subscribe with from_slot refused; retrying without it");
                        from_slot = None;
                        continue;
                    }
                    if is_rejection(s.code()) {
                        return Err(rejection(n, per, s));
                    }
                }
                tracing::warn!(error = %e, backoff, "subscribe failed");
                tokio::time::sleep(Duration::from_secs(backoff)).await;
                backoff = (backoff * 2).min(60);
                continue;
            }
        };
        let mut got_update = false;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut reload = tokio::time::interval(Duration::from_secs(600));
        reload.tick().await;
        let err: anyhow::Error = loop {
            tokio::select! {
                msg = stream.next() => {
                    let update = match msg {
                        None => break anyhow::anyhow!("stream closed by provider"),
                        Some(Err(s)) => {
                            if !got_update && is_rejection(s.code()) {
                                if from_slot.is_some() {
                                    tracing::warn!(code = ?s.code(), msg = s.message(), "from_slot refused; retrying without it");
                                    from_slot = None;
                                    break anyhow::anyhow!("retry without from_slot");
                                }
                                return Err(rejection(n, per, &s));
                            }
                            break anyhow::anyhow!("stream error: {:?}: {}", s.code(), s.message());
                        }
                        Some(Ok(u)) => u,
                    };
                    if !got_update {
                        got_update = true;
                        backoff = 1;
                        if ever_connected {
                            p.reconnects += 1;
                        }
                        ever_connected = true;
                    }
                    match update.update_oneof {
                        Some(subscribe_update::UpdateOneof::Transaction(t)) => {
                            let Some(info) = t.transaction else { continue };
                            match from_proto(&info, t.slot) {
                                Ok(view) => p.on_tx(view, now_ms()).await?,
                                Err(e) => {
                                    tracing::warn!(error = %e, slot = t.slot, "could not read transaction update");
                                    p.decode_error();
                                }
                            }
                        }
                        Some(subscribe_update::UpdateOneof::BlockMeta(b)) => {
                            let Some(t) = b.block_time.map(|t| t.timestamp) else { continue };
                            p.on_block(BlockRow {
                                slot: b.slot,
                                block_time: t.max(0) as u32,
                                block_height: b.block_height.map(|h| h.block_height),
                                parent_slot: b.parent_slot,
                                tx_count: b.executed_transaction_count,
                            })
                            .await?;
                        }
                        Some(subscribe_update::UpdateOneof::Ping(_)) => {
                            if let Err(e) = sink.send(ping()).await {
                                break anyhow::anyhow!("could not answer ping: {e}");
                            }
                        }
                        _ => {}
                    }
                }
                _ = tick.tick() => {
                    p.tick().await?;
                }
                _ = reload.tick() => {
                    if let Accounts::Watchlist(old) = &accounts {
                        match watch::latest(&ch).await {
                            Ok(f) if f != *old && !f.mints.is_empty() => {
                                let n_new = f.accounts().len();
                                if n_new > cfg.filter_max_accounts {
                                    tracing::error!(accounts = n_new, "new watchlist exceeds FILTER_MAX_ACCOUNTS; keeping the old filter");
                                } else if let Err(e) = sink.send(request(&f.accounts(), per, None)).await {
                                    break anyhow::anyhow!("could not update filter: {e}");
                                } else {
                                    tracing::info!(accounts = n_new, "filter updated on the open stream");
                                    p.set_watch(f.mint_set());
                                    p.filter_accounts = n_new;
                                    accounts = Accounts::Watchlist(f);
                                }
                            }
                            Ok(_) => {}
                            Err(e) => tracing::warn!(error = %e, "could not reload watchlist"),
                        }
                    }
                }
            }
        };
        tracing::warn!(error = %err, backoff, "stream ended; reconnecting");
        if p.last_slot > 0 {
            from_slot = Some(p.last_slot.saturating_sub(32));
        }
        tokio::time::sleep(Duration::from_secs(backoff)).await;
        backoff = (backoff * 2).min(60);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_splits_accounts_across_filters() {
        let accounts: Vec<String> = (0..1000).map(|i| format!("acct{i:04}")).collect();
        let r = request(&accounts, 600, Some(7));
        assert_eq!(r.transactions.len(), 2);
        assert_eq!(r.transactions["filltax"].account_include.len(), 600);
        assert_eq!(r.transactions["filltax-1"].account_include.len(), 400);
        let mut all: Vec<String> = r.transactions.values().flat_map(|f| f.account_include.clone()).collect();
        all.sort();
        assert_eq!(all, accounts);
        assert!(r.transactions.values().all(|f| f.vote == Some(false) && f.failed == Some(false)));
        assert_eq!(r.from_slot, Some(7));
        assert_eq!(filters_for(1000, 600), 2);

        let small = request(&accounts[..2], 600, None);
        assert_eq!(small.transactions.len(), 1);
        assert_eq!(small.transactions["filltax"].account_include.len(), 2);
        assert_eq!(filters_for(0, 600), 1);
    }
}
