//! ClickHouse rows, one struct per table in `schema/`, and their construction from decoded
//! transactions. `DateTime` columns are Unix seconds (u32), `DateTime64(3)` columns Unix
//! milliseconds (i64). The ClickHouse client checks these against the live table schema on
//! the first insert, so a mismatch fails loudly rather than writing garbage.

use crate::config::RawKeep;
use clickhouse::Row;
use filltax_decode::{DECODER_VERSION, Decoded, Pubkey, TxView};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// A transaction signature, stored as its 64 raw bytes (`FixedString(64)`, 25 bytes less than
/// base58 text) and shown as base58.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sig(pub [u8; 64]);

impl Sig {
    /// The first 64 bytes of `b`, zero-padded.
    pub fn from_slice(b: &[u8]) -> Self {
        let mut s = [0u8; 64];
        let n = b.len().min(64);
        s[..n].copy_from_slice(&b[..n]);
        Sig(s)
    }

    pub fn from_b58(s: &str) -> Option<Self> {
        let v = bs58::decode(s).into_vec().ok()?;
        (v.len() == 64).then(|| Sig::from_slice(&v))
    }
}

impl std::fmt::Display for Sig {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&bs58::encode(self.0).into_string())
    }
}

impl std::fmt::Debug for Sig {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

// as a 64-tuple of bytes, the way the ClickHouse client maps `FixedString(64)` (serde's own
// array impls stop at 32)
impl Serialize for Sig {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let mut t = s.serialize_tuple(64)?;
        for b in &self.0 {
            t.serialize_element(b)?;
        }
        t.end()
    }
}

impl<'de> Deserialize<'de> for Sig {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Sig;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("64 signature bytes")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Sig, A::Error> {
                let mut s = [0u8; 64];
                for (i, b) in s.iter_mut().enumerate() {
                    *b = seq.next_element()?.ok_or_else(|| serde::de::Error::invalid_length(i, &self))?;
                }
                Ok(Sig(s))
            }
        }
        d.deserialize_tuple(64, V)
    }
}

#[derive(Row, Serialize, Deserialize, Clone, Debug)]
pub struct RawTxRow {
    pub block_time: u32,
    pub slot: u64,
    pub tx_index: u32,
    pub signature: Sig,
    pub received_at: i64,
    pub version: u8,
    pub format: u8,
    #[serde(with = "serde_bytes_as_string")]
    pub blob: Vec<u8>,
}

/// A `String` column holding arbitrary bytes.
mod serde_bytes_as_string {
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Vec<u8>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("bytes")
            }
            fn visit_bytes<E>(self, v: &[u8]) -> Result<Vec<u8>, E> {
                Ok(v.to_vec())
            }
            fn visit_byte_buf<E>(self, v: Vec<u8>) -> Result<Vec<u8>, E> {
                Ok(v)
            }
            fn visit_str<E>(self, v: &str) -> Result<Vec<u8>, E> {
                Ok(v.as_bytes().to_vec())
            }
        }
        d.deserialize_bytes(V)
    }
}

#[derive(Row, Serialize, Deserialize, Clone, Debug)]
pub struct TxRow {
    pub block_time: u32,
    pub slot: u64,
    pub tx_index: u32,
    pub signature: Sig,
    pub decoder_version: u16,
    pub version: u8,
    /// Empty when the fee payer is the trader (98% of transactions).
    pub fee_payer: String,
    pub trader: String,
    pub signatures: u16,
    pub fee: u64,
    pub priority_fee: u64,
    pub cu_limit: Option<u32>,
    pub cu_price_micro: Option<u64>,
    pub cu_used: Option<u64>,
    pub tip_lamports: u64,
    pub tip_service: String,
    pub sol_out_to: Vec<String>,
    pub sol_out_amount: Vec<u64>,
    pub platform_fee_mint: Vec<String>,
    pub platform_fee_to: Vec<String>,
    pub platform_fee_amount: Vec<u64>,
    pub top_program: String,
    pub route: String,
    pub n_legs: u8,
    pub delta_mints: Vec<String>,
    pub delta_amounts: Vec<i128>,
    pub sol_raw_delta: i64,
    pub rent_net: i64,
    pub watch_mints: Vec<String>,
    pub arb_like: bool,
    pub logs_truncated: bool,
    pub raw_stored: bool,
    pub received_at: i64,
}

#[derive(Row, Serialize, Deserialize, Clone, Debug)]
pub struct LegRow {
    pub block_time: u32,
    pub slot: u64,
    pub tx_index: u32,
    pub leg_idx: u8,
    pub decoder_version: u16,
    pub ord: u16,
    pub top: u8,
    pub depth: u8,
    pub program: String,
    pub caller: String,
    pub dex: String,
    pub pool: String,
    pub pool_is_authority: bool,
    pub user: String,
    pub mint_in: String,
    pub mint_out: String,
    pub amount_in: u64,
    pub amount_in_total: u64,
    pub amount_out: u64,
    pub fee_out: u64,
    pub decimals_in: u8,
    pub decimals_out: u8,
    pub vault_in: String,
    pub vault_out: String,
    pub vault_in_before: Option<u64>,
    pub vault_out_before: Option<u64>,
    pub price_before: Option<f64>,
    pub price_after: Option<f64>,
    pub price_source: String,
    pub implicit_sol: bool,
    pub arb_like: bool,
}

#[derive(Row, Serialize, Deserialize, Clone, Debug)]
pub struct BlockRow {
    pub slot: u64,
    pub block_time: u32,
    pub block_height: Option<u64>,
    pub parent_slot: u64,
    pub tx_count: u64,
}

#[derive(Row, Serialize, Deserialize, Clone, Debug)]
pub struct PriceRow {
    pub ts: u32,
    pub mint: String,
    pub cg_id: String,
    pub price_usd: f64,
    pub source: String,
}

#[derive(Row, Serialize, Deserialize, Clone, Debug)]
pub struct WatchRow {
    pub as_of: u32,
    pub mint: String,
    pub symbol: String,
    pub name: String,
    pub cg_id: String,
    pub grp: String,
    pub liquidity_usd: f64,
    pub volume_24h_usd: f64,
    pub gt_score: Option<f64>,
    pub top_pool: String,
    pub decimals: Option<u8>,
}

#[derive(Row, Serialize, Deserialize, Clone, Debug)]
pub struct WatchPoolRow {
    pub as_of: u32,
    pub pool: String,
    pub cg_dex: String,
    pub program: String,
    pub dex: String,
    pub base_mint: String,
    pub quote_mint: String,
    pub reserve_usd: f64,
    pub volume_24h_usd: f64,
    pub mint_in_ix: Option<bool>,
    pub subscribed: bool,
}

#[derive(Row, Serialize, Deserialize, Clone, Debug)]
pub struct CgCallRow {
    pub ts: i64,
    pub endpoint: String,
    pub status: u16,
    pub credits: u8,
    pub ms: u32,
    pub caller: String,
}

#[derive(Row, Serialize, Deserialize, Clone, Debug, Default)]
pub struct StatsRow {
    pub minute: u32,
    pub source: String,
    pub txs: u32,
    pub legs: u32,
    pub arb_like: u32,
    pub raw_rows: u32,
    pub raw_bytes: u64,
    pub decode_errors: u32,
    pub last_slot: u64,
    /// Seconds between the latest block time seen and the wall clock.
    pub lag_s: i64,
    pub filter_accounts: u16,
    pub reconnects: u16,
    pub raw_paused: bool,
    pub halted: bool,
}

#[derive(Row, Serialize, Deserialize, Clone, Debug)]
pub struct TipAccountRow {
    pub account: String,
    pub service: String,
    pub source_url: String,
}

/// Everything one captured transaction writes.
pub struct TxRows {
    pub tx: TxRow,
    pub legs: Vec<LegRow>,
    pub raw: Option<RawTxRow>,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn b58(p: &Pubkey) -> String {
    p.to_b58()
}

/// Build the rows for one decoded transaction. Returns `None` for transactions without swap
/// legs, which Fill Tax doesn't store. The raw blob is kept as `raw` says, and never for
/// arb-like transactions.
pub fn build(view: &TxView, decoded: &Decoded, block_time: u32, received_at: i64, watch: &HashSet<Pubkey>, raw: RawKeep) -> Option<TxRows> {
    if decoded.legs.is_empty() {
        return None;
    }
    let s = &decoded.summary;
    let signature = Sig::from_slice(&view.signature);
    let slot = view.slot;
    let tx_index = view.tx_index.unwrap_or(0);
    let mut watch_mints: Vec<String> = decoded
        .legs
        .iter()
        .flat_map(|l| [l.mint_in, l.mint_out])
        .filter(|m| watch.contains(m))
        .collect::<HashSet<_>>()
        .iter()
        .map(b58)
        .collect();
    watch_mints.sort();
    let keep_raw = !s.arb_like
        && match raw {
            RawKeep::All => true,
            RawKeep::Unpriced => decoded.legs.iter().any(|l| l.price_before.is_none()),
            RawKeep::Off => false,
        };
    let raw = keep_raw.then(|| RawTxRow {
        block_time,
        slot,
        tx_index,
        signature,
        received_at,
        version: view.version.as_u8(),
        format: filltax_decode::compact::FORMAT,
        blob: filltax_decode::compact::encode(view),
    });
    let tx = TxRow {
        block_time,
        slot,
        tx_index,
        signature,
        decoder_version: DECODER_VERSION,
        version: view.version.as_u8(),
        fee_payer: if s.fee_payer == s.trader { String::new() } else { b58(&s.fee_payer) },
        trader: b58(&s.trader),
        signatures: s.signatures.min(u32::from(u16::MAX)) as u16,
        fee: s.fee,
        priority_fee: s.priority_fee,
        cu_limit: s.cu_limit,
        cu_price_micro: s.cu_price_micro,
        cu_used: s.cu_used,
        tip_lamports: s.tip_lamports,
        tip_service: s.tip_service.unwrap_or("").to_string(),
        sol_out_to: s.sol_transfers_out.iter().map(|(k, _)| b58(k)).collect(),
        sol_out_amount: s.sol_transfers_out.iter().map(|(_, a)| *a).collect(),
        platform_fee_mint: s.platform_fees.iter().map(|(m, _, _)| b58(m)).collect(),
        platform_fee_to: s.platform_fees.iter().map(|(_, t, _)| b58(t)).collect(),
        platform_fee_amount: s.platform_fees.iter().map(|(_, _, a)| *a).collect(),
        top_program: s.top_program.as_ref().map(b58).unwrap_or_default(),
        route: s.route.to_string(),
        n_legs: decoded.legs.len().min(255) as u8,
        delta_mints: s.deltas.iter().map(|(m, _)| b58(m)).collect(),
        delta_amounts: s.deltas.iter().map(|(_, d)| *d).collect(),
        sol_raw_delta: s.sol_raw_delta,
        rent_net: s.rent_net,
        watch_mints,
        arb_like: s.arb_like,
        logs_truncated: view.logs_truncated,
        raw_stored: raw.is_some(),
        received_at,
    };
    let legs = decoded
        .legs
        .iter()
        .enumerate()
        .map(|(i, l)| LegRow {
            block_time,
            slot,
            tx_index,
            leg_idx: i.min(255) as u8,
            decoder_version: DECODER_VERSION,
            ord: l.ord,
            top: l.top.min(255) as u8,
            depth: l.depth.min(255) as u8,
            program: b58(&l.program),
            caller: l.caller.as_ref().map(b58).unwrap_or_default(),
            dex: l.dex.to_string(),
            pool: b58(&l.pool),
            pool_is_authority: l.pool_is_authority,
            user: l.user.as_ref().map(b58).unwrap_or_default(),
            mint_in: b58(&l.mint_in),
            mint_out: b58(&l.mint_out),
            amount_in: l.amount_in,
            amount_in_total: l.amount_in_total,
            amount_out: l.amount_out,
            fee_out: l.fee_out,
            decimals_in: l.decimals_in,
            decimals_out: l.decimals_out,
            vault_in: b58(&l.vault_in),
            vault_out: b58(&l.vault_out),
            vault_in_before: l.vault_in_before,
            vault_out_before: l.vault_out_before,
            price_before: l.price_before,
            price_after: l.price_after,
            price_source: l.price_source.as_str().to_string(),
            implicit_sol: l.implicit_sol,
            arb_like: s.arb_like,
        })
        .collect();
    Some(TxRows { tx, legs, raw })
}

#[derive(Row, Serialize, Deserialize, Clone, Debug)]
pub struct FillCostRow {
    pub block_time: u32,
    pub slot: u64,
    pub tx_index: u32,
    pub signature: String,
    pub cost_version: u16,
    pub computed_at: u32,
    pub trader: String,
    pub role: String,
    pub token: String,
    pub side: String,
    pub mint_given: String,
    pub mint_received: String,
    pub amount_given: f64,
    pub amount_received: f64,
    pub notional_usd: f64,
    pub route: String,
    pub dexes: Vec<String>,
    pub pools: Vec<String>,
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

impl FillCostRow {
    pub fn from_cost(f: &crate::costs::FillCost, computed_at: u32) -> Self {
        FillCostRow {
            block_time: f.block_time,
            slot: f.slot,
            tx_index: f.tx_index,
            signature: f.signature.clone(),
            cost_version: crate::costs::COST_VERSION,
            computed_at,
            trader: f.trader.clone(),
            role: f.role.as_str().to_string(),
            token: f.token.clone(),
            side: f.side.to_string(),
            mint_given: f.mint_given.clone(),
            mint_received: f.mint_received.clone(),
            amount_given: f.amount_given,
            amount_received: f.amount_received,
            notional_usd: f.notional_usd,
            route: f.route.clone(),
            dexes: f.dexes.clone(),
            pools: f.pools.clone(),
            n_legs: f.n_legs,
            unpriced_legs: f.unpriced_legs,
            sandwiched: f.sandwiched,
            total_bps: f.total_bps,
            venue_gap_bps: f.venue_gap_bps,
            fee_impact_bps: f.fee_impact_bps,
            platform_fee_bps: f.platform_fee_bps,
            sandwich_bps: f.sandwich_bps,
            unsplit_bps: f.unsplit_bps,
            residual_bps: f.residual_bps,
            landing_bps: f.landing_bps,
            priority_fee: f.priority_fee,
            tip_lamports: f.tip_lamports,
            tip_service: f.tip_service.clone(),
            base_fee: f.base_fee,
            price_age_s: f.price_age_s,
        }
    }
}

#[derive(Row, Serialize, Deserialize, Clone, Debug)]
pub struct SandwichRow {
    pub block_time: u32,
    pub slot: u64,
    pub pool: String,
    pub dex: String,
    pub attacker: String,
    pub front_tx_index: u32,
    pub front_signature: String,
    pub back_tx_index: u32,
    pub back_signature: String,
    pub victim_tx_index: Vec<u32>,
    pub victim_signatures: Vec<String>,
    pub mint_in: String,
    pub mint_out: String,
    pub front_in: u64,
    pub front_out: u64,
    pub back_in: u64,
    pub back_out: u64,
    pub front_move_bps: Option<f64>,
    pub victim_loss_usd: Option<f64>,
    pub computed_at: u32,
}

impl SandwichRow {
    pub fn from_sandwich(s: &crate::costs::Sandwich, computed_at: u32) -> Self {
        SandwichRow {
            block_time: s.block_time,
            slot: s.slot,
            pool: s.pool.clone(),
            dex: s.dex.clone(),
            attacker: s.attacker.clone(),
            front_tx_index: s.front.0,
            front_signature: s.front_signature.clone(),
            back_tx_index: s.back.0,
            back_signature: s.back_signature.clone(),
            victim_tx_index: s.victims.iter().map(|v| v.0).collect(),
            victim_signatures: s.victim_signatures.clone(),
            mint_in: s.mint_in.clone(),
            mint_out: s.mint_out.clone(),
            front_in: s.front_in,
            front_out: s.front_out,
            back_in: s.back_in,
            back_out: s.back_out,
            front_move_bps: s.front_move.map(|m| (1.0 - 1.0 / m) * 1e4),
            victim_loss_usd: s.victim_loss_usd,
            computed_at,
        }
    }
}

#[derive(Row, Serialize, Deserialize, Clone, Debug)]
pub struct CrossCheckRow {
    /// Days since 1970-01-01 (ClickHouse `Date`).
    pub day: u16,
    pub pool: String,
    pub dex: String,
    pub window_start: u32,
    pub window_end: u32,
    pub cg_trades: u32,
    pub cg_matched: u32,
    pub our_legs: u32,
    pub our_matched: u32,
    pub amount_gap_bps_median: Option<f64>,
    pub amount_gap_bps_p90: Option<f64>,
    pub plan: String,
    pub checked_at: u32,
}
