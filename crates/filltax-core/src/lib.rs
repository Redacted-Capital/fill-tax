//! Shared plumbing for the Fill Tax binary: settings, ClickHouse rows and access, the
//! CoinGecko client and the watchlist filter.

pub mod blockfile;
pub mod ch;
pub mod coingecko;
pub mod config;
pub mod costs;
pub mod crosscheck;
pub mod rows;
pub mod watch;

pub use config::Config;
