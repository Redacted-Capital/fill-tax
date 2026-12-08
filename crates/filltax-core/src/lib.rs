//! Shared plumbing for the Fill Tax binary: settings, ClickHouse rows and access, the
//! CoinGecko client and the watchlist filter.

pub mod ch;
pub mod coingecko;
pub mod config;
pub mod rows;
pub mod watch;

pub use config::Config;
