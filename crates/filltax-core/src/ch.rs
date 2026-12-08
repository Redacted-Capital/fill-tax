//! ClickHouse access: client, migrations, the collector's batched sink and the disk guard.

use crate::config::Config;
use crate::rows::*;
use anyhow::{Context, Result};
use clickhouse::Client;
use clickhouse::inserter::Inserter;
use std::time::Duration;

/// Schema files, compiled in so `migrate` works from any directory.
pub const SCHEMA: &[(&str, &str)] = &[
    ("001_collect.sql", include_str!("../../../schema/001_collect.sql")),
    ("002_costs.sql", include_str!("../../../schema/002_costs.sql")),
];

pub fn client(cfg: &Config) -> Client {
    Client::default()
        .with_url(&cfg.clickhouse_url)
        .with_user(&cfg.clickhouse_user)
        .with_password(&cfg.clickhouse_password)
        .with_database(&cfg.clickhouse_database)
}

/// A line without its `--` comment, if any (outside single-quoted strings).
fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    let b = line.as_bytes();
    for i in 0..b.len() {
        match b[i] {
            b'\'' => quoted = !quoted,
            b'-' if !quoted && b.get(i + 1) == Some(&b'-') => return &line[..i],
            _ => {}
        }
    }
    line
}

/// Statements of one schema file, with `{raw_ttl_days}` filled in. Comments are dropped first
/// so a `;` inside a comment can't split a statement.
pub fn statements(sql: &str, raw_ttl_days: u32) -> Vec<String> {
    let body: String = sql
        .lines()
        .map(strip_comment)
        .filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .replace("{raw_ttl_days}", &raw_ttl_days.to_string());
    body.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

/// Create or update every table, set the raw TTL and reload the tip accounts. Safe to rerun.
pub async fn migrate(cfg: &Config) -> Result<()> {
    let db = &cfg.clickhouse_database;
    anyhow::ensure!(
        !db.is_empty() && db.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
        "CLICKHOUSE_DATABASE must be letters, digits and underscores"
    );
    // the database may not exist yet, so connect without selecting it
    Client::default()
        .with_url(&cfg.clickhouse_url)
        .with_user(&cfg.clickhouse_user)
        .with_password(&cfg.clickhouse_password)
        .query(&format!("CREATE DATABASE IF NOT EXISTS {db}"))
        .execute()
        .await
        .with_context(|| format!("creating database {db}"))?;
    let ch = client(cfg);
    for (name, sql) in SCHEMA {
        for stmt in statements(sql, cfg.raw_ttl_days) {
            ch.query(&stmt).execute().await.with_context(|| format!("{name}: {}", first_line(&stmt)))?;
        }
        tracing::info!(file = name, "schema applied");
    }

    // CREATE ... IF NOT EXISTS leaves an existing TTL alone, so change it here when it differs
    let ttl = format!("block_time + toIntervalDay({})", cfg.raw_ttl_days);
    let current: String =
        ch.query("SELECT create_table_query FROM system.tables WHERE database = currentDatabase() AND name = 'raw_tx'").fetch_one().await?;
    if !current.contains(&ttl) {
        ch.query(&format!("ALTER TABLE raw_tx MODIFY TTL block_time + INTERVAL {} DAY", cfg.raw_ttl_days))
            .execute()
            .await
            .context("setting the raw_tx TTL")?;
        tracing::info!(days = cfg.raw_ttl_days, "raw_tx TTL changed");
    }

    // tip accounts: replace the table's contents with the compiled-in list
    let rows: Vec<TipAccountRow> = filltax_decode::landing::TIP_ACCOUNTS_CSV
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut it = l.splitn(3, ',');
            Some(TipAccountRow {
                service: it.next()?.trim().to_string(),
                account: it.next()?.trim().to_string(),
                source_url: it.next().unwrap_or("").trim().to_string(),
            })
        })
        .collect();
    ch.query("TRUNCATE TABLE tip_accounts").execute().await?;
    let mut ins = ch.insert::<TipAccountRow>("tip_accounts").await?;
    for r in &rows {
        ins.write(r).await?;
    }
    ins.end().await?;
    tracing::info!(n = rows.len(), "tip accounts loaded");
    Ok(())
}

fn first_line(s: &str) -> &str {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or("")
}

/// Batched inserts for the collector: each table flushes after 1 s or 10,000 rows.
pub struct Sink {
    raw: Inserter<RawTxRow>,
    txs: Inserter<TxRow>,
    legs: Inserter<LegRow>,
    blocks: Inserter<BlockRow>,
    pub raw_bytes: u64,
}

fn inserter<T: clickhouse::Row>(ch: &Client, table: &str) -> Inserter<T> {
    ch.inserter::<T>(table).with_period(Some(Duration::from_secs(1))).with_max_rows(10_000)
}

impl Sink {
    pub fn new(ch: &Client) -> Self {
        Sink {
            raw: inserter(ch, "raw_tx"),
            txs: inserter(ch, "txs"),
            legs: inserter(ch, "swap_legs"),
            blocks: inserter(ch, "blocks"),
            raw_bytes: 0,
        }
    }

    pub async fn tx(&mut self, rows: &TxRows) -> Result<()> {
        if let Some(r) = &rows.raw {
            self.raw_bytes += r.blob.len() as u64;
            self.raw.write(r).await.context("raw_tx")?;
        }
        self.txs.write(&rows.tx).await.context("txs")?;
        for l in &rows.legs {
            self.legs.write(l).await.context("swap_legs")?;
        }
        Ok(())
    }

    pub async fn block(&mut self, row: &BlockRow) -> Result<()> {
        self.blocks.write(row).await.context("blocks")
    }

    /// Flush every table whose period or row limit is reached.
    pub async fn commit(&mut self) -> Result<()> {
        self.raw.commit().await.context("raw_tx commit")?;
        self.txs.commit().await.context("txs commit")?;
        self.legs.commit().await.context("swap_legs commit")?;
        self.blocks.commit().await.context("blocks commit")?;
        Ok(())
    }

    /// End every open `INSERT` now. For sources that can go quiet for longer than
    /// ClickHouse's receive timeout (30 s) between calls to `commit`.
    pub async fn flush(&mut self) -> Result<()> {
        self.raw.force_commit().await.context("raw_tx flush")?;
        self.txs.force_commit().await.context("txs flush")?;
        self.legs.force_commit().await.context("swap_legs flush")?;
        self.blocks.force_commit().await.context("blocks flush")?;
        Ok(())
    }

    pub async fn end(self) -> Result<()> {
        self.raw.end().await?;
        self.txs.end().await?;
        self.legs.end().await?;
        self.blocks.end().await?;
        Ok(())
    }
}

/// Free bytes on ClickHouse's default disk.
pub async fn free_bytes(ch: &Client) -> Result<u64> {
    ch.query("SELECT free_space FROM system.disks WHERE name = 'default'")
        .fetch_one::<u64>()
        .await
        .context("reading system.disks (the writer user needs SELECT on system.disks)")
}

pub async fn insert_rows<T>(ch: &Client, table: &str, rows: &[T]) -> Result<()>
where
    T: clickhouse::RowOwned + clickhouse::RowWrite,
{
    if rows.is_empty() {
        return Ok(());
    }
    let mut ins = ch.insert::<T>(table).await.with_context(|| format!("insert into {table}"))?;
    for r in rows {
        ins.write(r).await?;
    }
    ins.end().await.with_context(|| format!("insert into {table}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_splits_into_statements() {
        let stmts = statements(SCHEMA[0].1, 30);
        assert!(stmts.iter().all(|s| s.starts_with("CREATE TABLE IF NOT EXISTS")), "{stmts:#?}");
        assert!(stmts.iter().any(|s| s.contains("INTERVAL 30 DAY")));
        assert_eq!(stmts.len(), 10);
        let two = statements(SCHEMA[1].1, 30);
        assert!(two.iter().all(|s| s.starts_with("CREATE TABLE IF NOT EXISTS") || s.contains("ADD COLUMN IF NOT EXISTS")), "{two:#?}");
        assert_eq!(two.len(), 4);
    }

    #[test]
    fn comments_with_semicolons_dont_split() {
        // (a `;` inside a quoted string would still split; the schema has none)
        let sql = "-- a; b\nCREATE TABLE t (x String DEFAULT '--', y UInt8) -- c; d\nENGINE = Memory;\n";
        assert_eq!(statements(sql, 1), ["CREATE TABLE t (x String DEFAULT '--', y UInt8) \nENGINE = Memory"]);
    }
}

#[cfg(test)]
mod deploy_config_tests {
    /// ClickHouse refuses to start on malformed config XML, and `--` inside an XML comment is
    /// the easy mistake (e.g. writing a command-line flag in a comment).
    #[test]
    fn deploy_xml_comments_are_well_formed() {
        let files = [
            include_str!("../../../deploy/clickhouse/config.d/filltax.xml"),
            include_str!("../../../deploy/clickhouse/config.d/filltax-listen.xml"),
            include_str!("../../../deploy/clickhouse/make-users.sh"),
        ];
        for f in files {
            let mut rest = f;
            while let Some(i) = rest.find("<!--") {
                let after = &rest[i + 4..];
                let end = after.find("-->").expect("unterminated XML comment");
                assert!(!after[..end].contains("--"), "`--` inside an XML comment: {}", &after[..end]);
                rest = &after[end + 3..];
            }
        }
    }
}
