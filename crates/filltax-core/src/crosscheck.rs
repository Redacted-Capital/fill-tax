//! Checks our capture against CoinGecko's trade feed for a pool
//! (`/onchain/networks/solana/pools/{pool}/trades`): how many of CoinGecko's trades we caught,
//! how many of ours CoinGecko lists, and how far the amounts differ where both have a trade.
//!
//! Trades are compared per (transaction, direction), summing several swaps of one
//! transaction in the same direction on the pool, since either side may split or merge them.
//! Only CoinGecko trades in slots we captured count (`block_number` is the slot on Solana), so
//! a gap in our stream, or a short local capture, isn't mistaken for missed trades.

use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug, PartialEq)]
pub struct CgTrade {
    pub tx_hash: String,
    /// The slot, on Solana.
    pub block_number: Option<u64>,
    pub ts: u32,
    pub from_token: String,
    pub to_token: String,
    /// UI units (decimals applied), as CoinGecko gives them.
    pub from_amount: f64,
    pub to_amount: f64,
    pub volume_usd: Option<f64>,
}

fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// Trades from a pool trades response. Entries missing a hash, time, token or amount are
/// dropped.
pub fn parse_trades(v: &Value) -> Vec<CgTrade> {
    v.get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let a = t.get("attributes")?;
            let ts = chrono::DateTime::parse_from_rfc3339(a.get("block_timestamp")?.as_str()?).ok()?.timestamp();
            Some(CgTrade {
                tx_hash: a.get("tx_hash")?.as_str()?.to_string(),
                block_number: a.get("block_number").and_then(Value::as_u64),
                ts: u32::try_from(ts).ok()?,
                from_token: a.get("from_token_address")?.as_str()?.to_string(),
                to_token: a.get("to_token_address")?.as_str()?.to_string(),
                from_amount: num(a.get("from_token_amount"))?,
                to_amount: num(a.get("to_token_amount"))?,
                volume_usd: num(a.get("volume_in_usd")),
            })
        })
        .collect()
}

/// One of our swap legs on the pool, in UI units.
#[derive(Clone, Debug, PartialEq)]
pub struct OurLeg {
    pub signature: String,
    pub block_time: u32,
    pub mint_in: String,
    pub mint_out: String,
    pub amount_in: f64,
    pub amount_out: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparison {
    pub window_start: u32,
    pub window_end: u32,
    /// CoinGecko trades left out because they're in slots we didn't capture.
    pub cg_outside: u32,
    pub cg_trades: u32,
    pub cg_matched: u32,
    pub our_legs: u32,
    pub our_matched: u32,
    /// |CoinGecko's out-per-in / ours − 1| in bps, per matched trade.
    pub gaps_bps: Vec<f64>,
}

impl Comparison {
    pub fn gap_quantile(&self, q: f64) -> Option<f64> {
        if self.gaps_bps.is_empty() {
            return None;
        }
        let mut g = self.gaps_bps.clone();
        g.sort_by(f64::total_cmp);
        let i = ((g.len() - 1) as f64 * q).round() as usize;
        Some(g[i])
    }
}

/// Compares CoinGecko's trades in slots we captured with our legs over the span those trades
/// cover.
/// The span of CoinGecko's trades in slots we captured: [`compare`] counts only our legs inside
/// it, so a query for our legs needs no more than this span.
pub fn window(cg: &[CgTrade], captured: impl Fn(u64) -> bool) -> Option<(u32, u32)> {
    let ts: Vec<u32> = cg.iter().filter(|t| t.block_number.is_none_or(&captured)).map(|t| t.ts).collect();
    Some((*ts.iter().min()?, *ts.iter().max()?))
}

pub fn compare(cg: &[CgTrade], ours: &[OurLeg], captured: impl Fn(u64) -> bool) -> Comparison {
    let (cg, outside): (Vec<&CgTrade>, Vec<&CgTrade>) = cg.iter().partition(|t| t.block_number.is_none_or(&captured));
    let (Some(start), Some(end)) = (cg.iter().map(|t| t.ts).min(), cg.iter().map(|t| t.ts).max()) else {
        return Comparison { cg_outside: outside.len() as u32, ..Default::default() };
    };
    let mut theirs: BTreeMap<(&str, &str, &str), (f64, f64)> = BTreeMap::new();
    for t in &cg {
        let e = theirs.entry((t.tx_hash.as_str(), t.from_token.as_str(), t.to_token.as_str())).or_default();
        e.0 += t.from_amount;
        e.1 += t.to_amount;
    }
    let mut mine: HashMap<(&str, &str, &str), (f64, f64)> = HashMap::new();
    for l in ours.iter().filter(|l| l.block_time >= start && l.block_time <= end) {
        let e = mine.entry((l.signature.as_str(), l.mint_in.as_str(), l.mint_out.as_str())).or_default();
        e.0 += l.amount_in;
        e.1 += l.amount_out;
    }
    let mut c = Comparison {
        window_start: start,
        window_end: end,
        cg_outside: outside.len() as u32,
        cg_trades: theirs.len() as u32,
        our_legs: mine.len() as u32,
        ..Default::default()
    };
    for (k, (t_in, t_out)) in &theirs {
        if let Some((m_in, m_out)) = mine.get(k) {
            c.cg_matched += 1;
            if *t_in > 0.0 && *m_in > 0.0 && *m_out > 0.0 {
                let gap = ((t_out / t_in) / (m_out / m_in) - 1.0).abs() * 1e4;
                if gap.is_finite() {
                    c.gaps_bps.push(gap);
                }
            }
        }
    }
    c.our_matched = mine.keys().filter(|k| theirs.contains_key(*k)).count() as u32;
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example response from CoinGecko's API reference for pool trades (an Ethereum pool;
    /// Solana responses have the same shape, with signatures as `tx_hash`).
    const EXAMPLE: &str = r#"{"data":[{"id":"eth_25191329_0x90a746e28f4db27b2595b8ac55ef999914ed09453d5924b1424b2c050fd053c3_99_1779941075","type":"trade","attributes":{"block_number":25191329,"tx_hash":"0x90a746e28f4db27b2595b8ac55ef999914ed09453d5924b1424b2c050fd053c3","tx_from_address":"0x0b0d1579b739b1996d28c53c4ff11e2c541a1188","from_token_amount":"0.106968578509495","to_token_amount":"211.331589","price_from_in_currency_token":"1.0","price_to_in_currency_token":"0.000506164643987487","price_from_in_usd":"1976.18881048696","price_to_in_usd":"1.00027690571219","block_timestamp":"2026-05-28T04:04:11Z","kind":"buy","volume_in_usd":"211.39010792416","from_token_address":"0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2","to_token_address":"0xdac17f958d2ee523a2206206994597c13d831ec7","is_anomalous":false}},{"id":"eth_25191103_0x8c7d19881344e94e69f69f44a3910a32183652b84156537ec23313bfa01ff054_804_1779938350","type":"trade","attributes":{"block_number":25191103,"tx_hash":"0x8c7d19881344e94e69f69f44a3910a32183652b84156537ec23313bfa01ff054","tx_from_address":"0x39b9a705f5aa2fdf315bf5cc8ecd71dc821f45b1","from_token_amount":"192.459164","to_token_amount":"0.096413761161719","price_from_in_currency_token":"0.000500956977874636","price_to_in_currency_token":"1.0","price_from_in_usd":"0.992388076121959","price_to_in_usd":"1980.98463531194","block_timestamp":"2026-05-28T03:18:47Z","kind":"sell","volume_in_usd":"190.994179494001","from_token_address":"0xdac17f958d2ee523a2206206994597c13d831ec7","to_token_address":"0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2","is_anomalous":false}}],"meta":{"next_cursor":null}}"#;

    #[test]
    fn window_is_the_span_compare_counts() {
        let t = parse_trades(&serde_json::from_str(EXAMPLE).unwrap());
        let c = compare(&t, &[], |_| true);
        assert_eq!(window(&t, |_| true), Some((c.window_start, c.window_end)));
        assert_eq!(window(&t, |slot| slot == 25191103), Some((t[1].ts, t[1].ts)));
        assert_eq!(window(&t, |_| false), None);
    }

    #[test]
    fn trades_parse_like_the_documented_response() {
        let t = parse_trades(&serde_json::from_str(EXAMPLE).unwrap());
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].tx_hash, "0x90a746e28f4db27b2595b8ac55ef999914ed09453d5924b1424b2c050fd053c3");
        assert_eq!(t[0].ts, 1_779_941_051);
        assert_eq!(t[0].block_number, Some(25191329));
        assert_eq!(t[0].from_amount, 0.106968578509495);
        assert_eq!(t[1].to_token, "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2");
        assert_eq!(t[1].volume_usd, Some(190.994179494001));
    }

    #[test]
    fn comparison_matches_by_transaction_and_direction() {
        let t = parse_trades(&serde_json::from_str(EXAMPLE).unwrap());
        // ours: the first trade with a slightly different output, and one CoinGecko lacks
        let ours = vec![
            OurLeg {
                signature: t[0].tx_hash.clone(),
                block_time: t[0].ts,
                mint_in: t[0].from_token.clone(),
                mint_out: t[0].to_token.clone(),
                amount_in: t[0].from_amount,
                amount_out: t[0].to_amount * (1.0 - 0.0001),
            },
            OurLeg {
                signature: "other".into(),
                block_time: t[1].ts + 60,
                mint_in: "a".into(),
                mint_out: "b".into(),
                amount_in: 1.0,
                amount_out: 1.0,
            },
        ];
        let c = compare(&t, &ours, |_| true);
        assert_eq!((c.cg_trades, c.cg_matched, c.our_legs, c.our_matched, c.cg_outside), (2, 1, 2, 1, 0));
        assert!((c.gaps_bps[0] - 1.0).abs() < 0.01, "{:?}", c.gaps_bps);
        assert_eq!((c.window_start, c.window_end), (t[1].ts, t[0].ts));

        // a CoinGecko trade in a slot we didn't capture is left out, and so is its time span
        let c = compare(&t, &ours, |slot| slot == 25191329);
        assert_eq!((c.cg_trades, c.cg_matched, c.cg_outside), (1, 1, 1));
        assert_eq!((c.window_start, c.window_end), (t[0].ts, t[0].ts));
    }
}
