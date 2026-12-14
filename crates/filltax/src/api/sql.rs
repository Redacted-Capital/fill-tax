//! Filters and aggregates over `fill_costs`, shared by every endpoint so that a number and the
//! list of fills behind it always use the same conditions.

use clickhouse::Row;
use clickhouse::query::Query;
use filltax_core::costs::OUTLIER_BPS;
use serde::{Deserialize, Serialize};

/// Notional size buckets: (key, label, low, high) in USD, low inclusive.
pub const SIZES: [(&str, &str, f64, f64); 6] = [
    ("lt10", "under $10", 0.0, 10.0),
    ("10", "$10 to $100", 10.0, 100.0),
    ("100", "$100 to $1k", 100.0, 1e3),
    ("1k", "$1k to $10k", 1e3, 1e4),
    ("10k", "$10k to $100k", 1e4, 1e5),
    ("100k", "$100k and up", 1e5, f64::INFINITY),
];

pub fn size_expr() -> String {
    let mut s = String::from("multiIf(");
    for (key, _, _, hi) in &SIZES[..SIZES.len() - 1] {
        s.push_str(&format!("notional_usd < {hi}, '{key}', "));
    }
    s.push_str(&format!("'{}')", SIZES[SIZES.len() - 1].0));
    s
}

/// How fills are grouped in a breakdown.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum By {
    Size,
    Route,
    Dex,
    Hour,
    Side,
    Day,
}

impl By {
    pub fn expr(self) -> String {
        match self {
            By::Size => size_expr(),
            By::Route => "toString(route)".into(),
            By::Dex => DEX_EXPR.into(),
            By::Hour => "toString(toHour(block_time))".into(),
            By::Side => "toString(side)".into(),
            By::Day => "toString(toDate(block_time))".into(),
        }
    }
}

/// The DEX of a fill whose legs all ran on one DEX, else "multi".
pub const DEX_EXPR: &str = "if(length(arrayDistinct(dexes)) = 1, toString(dexes[1]), 'multi')";
/// The DEXes a fill went through, in order.
pub const PATH_EXPR: &str = "arrayStringConcat(arrayDistinct(dexes), ' > ')";

/// Which fills to count: outliers (see [`OUTLIER_BPS`]) are left out unless asked for.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Outliers {
    #[default]
    Exclude,
    Only,
    Include,
}

/// Query-string filters for fills. Everything is validated before it reaches SQL; strings are
/// also bound as parameters.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Filter {
    pub days: Option<u32>,
    pub token: Option<String>,
    pub side: Option<String>,
    pub size: Option<String>,
    pub min_usd: Option<f64>,
    pub max_usd: Option<f64>,
    pub route: Option<String>,
    pub dex: Option<String>,
    pub hour: Option<u8>,
    pub sandwiched: Option<bool>,
    pub unsplit: Option<bool>,
    #[serde(default)]
    pub outliers: Outliers,
}

pub const MAX_DAYS: u32 = 30;
pub const DEFAULT_DAYS: u32 = 7;

pub fn is_mint(s: &str) -> bool {
    (32..=44).contains(&s.len()) && bs58::decode(s).into_vec().is_ok_and(|b| b.len() == 32)
}

fn is_ident(s: &str) -> bool {
    !s.is_empty() && s.len() <= 40 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A WHERE clause with its bound string parameters, in order.
pub struct Where {
    pub sql: String,
    binds: Vec<String>,
}

impl Where {
    pub fn and(&mut self, cond: &str) {
        self.sql.push_str(" AND ");
        self.sql.push_str(cond);
    }

    fn and_bound(&mut self, cond: &str, value: &str) {
        self.and(cond);
        self.binds.push(value.to_string());
    }

    pub fn bind(&self, mut q: Query) -> Query {
        for b in &self.binds {
            q = q.bind(b.as_str());
        }
        q
    }
}

pub fn outlier_free() -> String {
    format!("abs(total_bps) <= {OUTLIER_BPS} AND abs(venue_gap_bps) <= {OUTLIER_BPS} AND ifNull(landing_bps, 0) <= {OUTLIER_BPS}")
}

impl Filter {
    pub fn days(&self) -> u32 {
        self.days.unwrap_or(DEFAULT_DAYS)
    }

    /// The conditions, or a message saying which parameter is wrong.
    pub fn to_where(&self) -> Result<Where, String> {
        let days = self.days();
        if !(1..=MAX_DAYS).contains(&days) {
            return Err(format!("days must be 1 to {MAX_DAYS}"));
        }
        let mut w = Where { sql: format!("role = 'trader' AND block_time >= now() - INTERVAL {days} DAY"), binds: vec![] };
        match self.outliers {
            Outliers::Exclude => w.and(&outlier_free()),
            Outliers::Only => w.and(&format!("NOT ({})", outlier_free())),
            Outliers::Include => {}
        }
        if let Some(t) = &self.token {
            if !is_mint(t) {
                return Err("token must be a mint address".into());
            }
            w.and_bound("token = ?", t);
        }
        if let Some(s) = &self.side {
            if s != "buy" && s != "sell" {
                return Err("side must be buy or sell".into());
            }
            w.and_bound("side = ?", s);
        }
        if let Some(key) = &self.size {
            let (_, _, lo, hi) = SIZES.iter().find(|s| s.0 == key).ok_or("unknown size bucket")?;
            w.and(&format!("notional_usd >= {lo}"));
            if hi.is_finite() {
                w.and(&format!("notional_usd < {hi}"));
            }
        }
        for (v, op) in [(self.min_usd, ">="), (self.max_usd, "<=")] {
            if let Some(v) = v {
                if !(v.is_finite() && v >= 0.0) {
                    return Err("min_usd and max_usd must be non-negative numbers".into());
                }
                w.and(&format!("notional_usd {op} {v}"));
            }
        }
        if let Some(r) = &self.route {
            if !is_ident(r) {
                return Err("bad route".into());
            }
            w.and_bound("route = ?", r);
        }
        if let Some(d) = &self.dex {
            if !is_ident(d) {
                return Err("bad dex".into());
            }
            w.and_bound(&format!("{DEX_EXPR} = ?"), d);
        }
        if let Some(h) = self.hour {
            if h > 23 {
                return Err("hour must be 0 to 23".into());
            }
            w.and(&format!("toHour(block_time) = {h}"));
        }
        if let Some(s) = self.sandwiched {
            w.and(if s { "sandwiched" } else { "NOT sandwiched" });
        }
        if let Some(u) = self.unsplit {
            w.and(if u { "unpriced_legs > 0" } else { "unpriced_legs = 0" });
        }
        Ok(w)
    }
}

/// Cost statistics for a group of fills, in bps of notional (positive = cost).
///
/// Quantiles describe the distribution; the averages of the parts add up to the average total
/// (and the average all-in cost adds landing), which medians of parts would not.
#[derive(Clone, Debug, Row, Serialize, Deserialize)]
pub struct Agg {
    pub key: String,
    pub fills: u64,
    pub volume_usd: f64,
    pub traders: u64,
    /// total_bps at p50, p75, p90
    pub total_q: Vec<f64>,
    /// total_bps + landing_bps at p50, p75, p90
    pub all_in_q: Vec<f64>,
    pub avg_total: f64,
    pub avg_all_in: f64,
    pub avg_venue_gap: f64,
    pub avg_fee_impact: f64,
    pub avg_platform_fee: f64,
    pub avg_sandwich: f64,
    pub avg_unsplit: f64,
    pub avg_residual: f64,
    pub avg_landing: f64,
    pub median_notional_usd: f64,
    pub sandwiched_fills: u64,
    pub unsplit_fills: u64,
    pub first_fill: u32,
    pub last_fill: u32,
}

pub const ALL_IN: &str = "total_bps + ifNull(landing_bps, 0)";

pub fn agg_columns() -> String {
    format!(
        "count() AS fills, sum(notional_usd) AS volume_usd, uniq(trader) AS traders, \
         quantiles(0.5, 0.75, 0.9)(total_bps) AS total_q, \
         quantiles(0.5, 0.75, 0.9)({ALL_IN}) AS all_in_q, \
         avg(total_bps) AS avg_total, avg({ALL_IN}) AS avg_all_in, avg(venue_gap_bps) AS avg_venue_gap, \
         avg(fee_impact_bps) AS avg_fee_impact, avg(platform_fee_bps) AS avg_platform_fee, avg(sandwich_bps) AS avg_sandwich, \
         avg(unsplit_bps) AS avg_unsplit, avg(residual_bps) AS avg_residual, avg(ifNull(landing_bps, 0)) AS avg_landing, \
         median(notional_usd) AS median_notional_usd, \
         countIf(sandwiched) AS sandwiched_fills, countIf(unpriced_legs > 0) AS unsplit_fills, \
         toUInt32(min(block_time)) AS first_fill, toUInt32(max(block_time)) AS last_fill"
    )
}

/// `SELECT <key> AS key, <agg> FROM fill_costs FINAL WHERE ... GROUP BY key`.
pub fn agg_sql(key: &str, w: &Where) -> String {
    format!("SELECT {key} AS key, {} FROM fill_costs FINAL WHERE {} GROUP BY key ORDER BY key", agg_columns(), w.sql)
}

/// One fill, as listed.
#[derive(Clone, Debug, Row, Serialize, Deserialize)]
pub struct FillRow {
    pub block_time: u32,
    pub slot: u64,
    pub signature: String,
    pub trader: String,
    pub token: String,
    pub side: String,
    pub mint_given: String,
    pub mint_received: String,
    pub amount_given: f64,
    pub amount_received: f64,
    pub notional_usd: f64,
    pub route: String,
    pub dexes: Vec<String>,
    pub n_legs: u8,
    pub unpriced_legs: u8,
    pub sandwiched: bool,
    pub total_bps: f64,
    pub venue_gap_bps: f64,
    pub fee_impact_bps: f64,
    pub platform_fee_bps: f64,
    pub sandwich_bps: f64,
    pub unsplit_bps: f64,
    pub residual_bps: f64,
    pub landing_bps: Option<f64>,
    pub priority_fee: u64,
    pub tip_lamports: u64,
    pub tip_service: String,
    pub base_fee: u64,
    pub price_age_s: u32,
}

pub const FILL_COLUMNS: &str = "block_time, slot, signature, trader, token, side, mint_given, mint_received, amount_given, \
    amount_received, notional_usd, route, dexes, n_legs, unpriced_legs, sandwiched, total_bps, venue_gap_bps, fee_impact_bps, \
    platform_fee_bps, sandwich_bps, unsplit_bps, residual_bps, landing_bps, priority_fee, tip_lamports, tip_service, base_fee, \
    price_age_s";

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    #[default]
    Newest,
    Costliest,
    Cheapest,
    Largest,
}

impl Sort {
    pub fn order_by(self) -> String {
        match self {
            Sort::Newest => "block_time DESC, slot DESC, tx_index DESC".into(),
            Sort::Costliest => format!("{ALL_IN} DESC, slot DESC"),
            Sort::Cheapest => format!("{ALL_IN} ASC, slot DESC"),
            Sort::Largest => "notional_usd DESC, slot DESC".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_validate_and_bind() {
        let f = Filter { token: Some("not a mint".into()), ..Default::default() };
        assert!(f.to_where().is_err());
        let f = Filter { days: Some(31), ..Default::default() };
        assert!(f.to_where().is_err());
        let f = Filter { dex: Some("x'; DROP".into()), ..Default::default() };
        assert!(f.to_where().is_err());
        let f = Filter {
            token: Some("So11111111111111111111111111111111111111112".into()),
            side: Some("buy".into()),
            size: Some("1k".into()),
            dex: Some("pumpswap".into()),
            ..Default::default()
        };
        let w = f.to_where().unwrap();
        assert_eq!(w.binds, vec!["So11111111111111111111111111111111111111112", "buy", "pumpswap"]);
        assert!(w.sql.contains("notional_usd >= 1000 AND notional_usd < 10000"), "{}", w.sql);
        assert!(w.sql.contains(&outlier_free()));
        assert!(!Filter { outliers: Outliers::Include, ..Default::default() }.to_where().unwrap().sql.contains("abs("));
    }

    #[test]
    fn size_buckets_cover_every_size() {
        let e = size_expr();
        assert!(e.starts_with("multiIf(notional_usd < 10, 'lt10'") && e.ends_with("'100k')"), "{e}");
        for w in SIZES.windows(2) {
            assert_eq!(w[0].3, w[1].2);
        }
    }
}
