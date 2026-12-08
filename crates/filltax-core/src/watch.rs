//! The stream filter: the latest watchlist's mints plus the pools subscribed by address.

use anyhow::{Context, Result};
use clickhouse::Client;
use filltax_decode::Pubkey;
use std::collections::HashSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// `as_of` of the watchlist these came from (Unix seconds), 0 if none.
    pub as_of: u32,
    pub mints: Vec<String>,
    pub pools: Vec<String>,
}

impl Filter {
    pub fn accounts(&self) -> Vec<String> {
        let mut v: Vec<String> = self.mints.iter().chain(self.pools.iter()).cloned().collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn mint_set(&self) -> HashSet<Pubkey> {
        self.mints.iter().filter_map(|m| m.parse().ok()).collect()
    }
}

pub async fn latest(ch: &Client) -> Result<Filter> {
    let as_of: u32 = ch.query("SELECT toUInt32(max(as_of)) FROM watchlist").fetch_one().await.context("reading watchlist")?;
    if as_of == 0 {
        return Ok(Filter::default());
    }
    let mut mints: Vec<String> = ch.query("SELECT mint FROM watchlist WHERE as_of = toDateTime(?, 'UTC')").bind(as_of).fetch_all().await?;
    let pool_as_of: u32 = ch.query("SELECT toUInt32(max(as_of)) FROM watch_pools").fetch_one().await?;
    let mut pools: Vec<String> =
        ch.query("SELECT pool FROM watch_pools WHERE as_of = toDateTime(?, 'UTC') AND subscribed").bind(pool_as_of).fetch_all().await?;
    mints.sort();
    pools.sort();
    Ok(Filter { as_of, mints, pools })
}
