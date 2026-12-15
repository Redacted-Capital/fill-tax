mod api;
mod cmd;
mod rpc;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use filltax_core::{Config, ch};
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "filltax", version, about = "Fill Tax: what traders really pay on long-tail Solana swaps")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum Source {
    /// Yellowstone gRPC (GRPC_ENDPOINT, GRPC_X_TOKEN).
    Grpc,
    /// JSON-RPC getBlock (SOLANA_RPC_URL), for testing the write path without gRPC.
    RpcBlocks,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create or update the ClickHouse tables, set the raw TTL, reload tip accounts.
    Migrate,
    /// Capture watchlist swaps into ClickHouse.
    Collect {
        #[arg(long, value_enum, default_value = "grpc")]
        source: Source,
        /// Subscribe to two busy DEX programs instead of the watchlist.
        #[arg(long)]
        test_filter: bool,
        /// rpc-blocks: how many blocks to read.
        #[arg(long, default_value_t = 20)]
        slots: u64,
        /// rpc-blocks: first slot (default: just behind the tip).
        #[arg(long)]
        from_slot: Option<u64>,
        /// rpc-blocks: keep every transaction with a swap, no account filter.
        #[arg(long)]
        all: bool,
    },
    /// Connect to the gRPC endpoint, receive one transaction update and exit.
    CheckGrpc {
        /// Subscribe to two busy DEX programs instead of the watchlist.
        #[arg(long)]
        test_filter: bool,
    },
    /// Check the ClickHouse connection, tables and free disk.
    CheckClickhouse,
    /// Check the CoinGecko key and plan (uses 2 credits).
    CheckCoingecko,
    /// Build the watchlist and pool list from CoinGecko.
    Refresh {
        #[arg(long, default_value_t = 400)]
        tokens: usize,
        #[arg(long, default_value_t = 25_000.0)]
        min_liquidity_usd: f64,
        #[arg(long, default_value_t = 25_000.0)]
        min_volume_usd: f64,
        /// Liquidity and volume floor for pools quoted in tokenized stocks.
        #[arg(long, default_value_t = 10_000.0)]
        stock_min_usd: f64,
        /// CoinGecko exchange ids for the CEX-listed group (comma-separated; empty to skip).
        #[arg(long, default_value = "binance,coinbase-exchange,bybit_spot,okx,upbit,kraken", value_delimiter = ',')]
        exchanges: Vec<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Poll CoinGecko prices for the watchlist every POLL_INTERVAL_S (60 s paid, 1 h Demo).
    Poll {
        #[arg(long)]
        once: bool,
        /// Also price this many of the most-swapped tokens in the last 2 h of captured swaps
        /// that aren't on the watchlist (route hops; or everything, without a watchlist).
        #[arg(long, default_value_t = 0)]
        captured: usize,
    },
    /// Share of watchlist swaps in recent blocks that the stream filter catches.
    Coverage {
        #[arg(long, default_value_t = 30)]
        blocks: u64,
    },
    /// Price captured fills against CoinGecko, split the cost four ways, find sandwiches.
    Costs {
        /// Start of the span, unix seconds (default: --minutes before now).
        #[arg(long)]
        from: Option<u32>,
        /// Length of the span.
        #[arg(long, default_value_t = 60)]
        minutes: u32,
    },
    /// Compare our capture with CoinGecko's trade feed for the busiest pools (one call each).
    Crosscheck {
        #[arg(long, default_value_t = 20)]
        pools: usize,
    },
    /// CoinGecko credits used this month.
    Credits {
        /// Also ask CoinGecko (`/key`).
        #[arg(long)]
        remote: bool,
    },
    /// Disk used per table and a projection to judging day.
    Storage,
    /// Serve the read-only API and the web app (web/dist).
    Api {
        /// Address to listen on; loopback only unless --allow-non-loopback.
        #[arg(long, env = "API_LISTEN", default_value = "127.0.0.1:8095")]
        listen: SocketAddr,
        /// The built web app.
        #[arg(long, env = "WEB_DIR", default_value = "web/dist")]
        web_dir: PathBuf,
        /// Seconds an API answer counts as fresh; the API refreshes answers in the background.
        #[arg(long, env = "API_CACHE_S", default_value_t = 900)]
        cache_s: u64,
        #[arg(long)]
        allow_non_loopback: bool,
    },
    /// Save whole blocks' swap transactions as test blocks (by slot, or recent ones with a sandwich).
    FixtureBlock {
        #[arg(long = "slot")]
        slots: Vec<u64>,
        /// Without --slot: how many recent blocks to look through.
        #[arg(long, default_value_t = 50)]
        scan: u64,
        /// Stop after saving this many blocks.
        #[arg(long, default_value_t = 3)]
        keep: usize,
        #[arg(long, default_value = "crates/filltax-core/tests/blocks")]
        out_dir: PathBuf,
        #[arg(long, env = "SOLANA_RPC_URL", default_value = "https://api.mainnet-beta.solana.com")]
        rpc_url: String,
    },
    /// Save real transactions from a public RPC as decoder test fixtures.
    Fixture {
        /// Transaction signatures to fetch.
        #[arg(long = "sig")]
        sigs: Vec<String>,
        /// Fetch recent transactions that swap through this program instead.
        #[arg(long)]
        program: Option<String>,
        #[arg(long, default_value_t = 2)]
        n: usize,
        /// File name prefix, e.g. the DEX name.
        #[arg(long, default_value = "tx")]
        label: String,
        #[arg(long, default_value = "crates/filltax-decode/tests/fixtures")]
        out_dir: PathBuf,
        #[arg(long, env = "SOLANA_RPC_URL", default_value = "https://api.mainnet-beta.solana.com")]
        rpc_url: String,
        /// How many recent signatures of --program to look through.
        #[arg(long, default_value_t = 60)]
        scan: usize,
        /// Keep only this transaction version: legacy, v0 or v1.
        #[arg(long)]
        version: Option<String>,
        /// Keep only trader fills, not arb-like round trips.
        #[arg(long)]
        fills_only: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let cli = Cli::parse();
    if let Cmd::Fixture { sigs, program, n, label, out_dir, rpc_url, scan, version, fills_only } = cli.cmd {
        return cmd::fixture::fetch(cmd::fixture::FetchArgs { rpc_url, sigs, program, n, label, out_dir, scan, version, fills_only }).await;
    }
    if let Cmd::FixtureBlock { slots, scan, keep, out_dir, rpc_url } = cli.cmd {
        return cmd::fixture::block(cmd::fixture::BlockArgs { rpc_url, slots, scan, keep, out_dir }).await;
    }
    let cfg = Config::from_env()?;
    let db = ch::client(&cfg);
    match cli.cmd {
        Cmd::Migrate => ch::migrate(&cfg).await,
        Cmd::Collect { source: Source::Grpc, test_filter, .. } => cmd::grpc::collect(&cfg, db, test_filter).await,
        Cmd::Collect { source: Source::RpcBlocks, test_filter, slots, from_slot, all } => {
            cmd::rpc_blocks::collect(&cfg, db, cmd::rpc_blocks::Args { slots, from_slot, all, test_filter }).await
        }
        Cmd::CheckGrpc { test_filter } => cmd::grpc::check(&cfg, &db, test_filter).await,
        Cmd::CheckClickhouse => cmd::report::check_clickhouse(&cfg, &db).await,
        Cmd::CheckCoingecko => {
            // record the calls if ClickHouse is reachable, but don't require it
            let reachable = db.query("SELECT 1").fetch_one::<u8>().await.is_ok();
            cmd::report::check_coingecko(&cfg, reachable.then_some(db)).await
        }
        Cmd::Refresh { tokens, min_liquidity_usd, min_volume_usd, stock_min_usd, exchanges, dry_run } => {
            let exchanges = exchanges.into_iter().filter(|e| !e.trim().is_empty()).collect();
            let args = cmd::refresh::Args { tokens, min_liquidity_usd, min_volume_usd, stock_min_usd, exchanges, dry_run };
            cmd::refresh::run(&cfg, db, args).await
        }
        Cmd::Poll { once, captured } => cmd::poll::run(&cfg, db, once, captured).await,
        Cmd::Coverage { blocks } => cmd::report::coverage(&cfg, &db, blocks).await,
        Cmd::Costs { from, minutes } => cmd::costs::run(&cfg, db, cmd::costs::Args { from, minutes }).await,
        Cmd::Crosscheck { pools } => cmd::crosscheck::run(&cfg, db, pools).await,
        Cmd::Credits { remote } => cmd::report::credits(&cfg, &db, remote).await,
        Cmd::Storage => cmd::report::storage(&cfg, &db).await,
        Cmd::Api { listen, web_dir, cache_s, allow_non_loopback } => {
            api::run(&cfg, api::Args { listen, web_dir, cache_s, allow_non_loopback }).await
        }
        Cmd::Fixture { .. } | Cmd::FixtureBlock { .. } => unreachable!(),
    }
}
