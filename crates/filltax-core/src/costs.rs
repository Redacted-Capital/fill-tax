//! What a fill cost, against CoinGecko's price, split four ways. Pure: no network or database,
//! so the same code runs on stored rows (`filltax costs`) and on decoded test blocks.
//!
//! For a trader fill (the trader gives one asset and receives another), valued at CoinGecko's
//! USD prices at block time, in basis points of the given side's value:
//!
//! - **total**: value given minus value received.
//! - per swap leg, with the pool's price before the swap `p` (out per in):
//!   - **venue gap**: the leg's input valued at CoinGecko minus the same input at the pool's
//!     price (`p_ref`, the price before any front-run);
//!   - **sandwich loss**: the pool's price before the front-run vs after it (`p_ref` vs `p`);
//!   - **fee and price impact**: the pool's price before the swap vs what the leg paid out,
//!     plus fees the swap sent to third parties (protocol, creator);
//!   - legs on pools whose price before the swap we can't read go to **unsplit** (venue gap and
//!     fee+impact together).
//! - **platform fees** (aggregator, bot and referral fees the trader paid) are added to fee and
//!   impact, and also shown on their own.
//! - **residual**: whatever the legs don't explain (dust left in intermediate tokens, legs
//!   that weren't the trader's). Shown, not hidden.
//! - **landing**: priority fee plus tip, in SOL at CoinGecko's price, on top of the swap cost.
//!
//! Sandwiches are found per slot: on one pool, a front-run and a back-run in opposite
//! directions by the same actor, the back-run returning more than the front-run spent, with at
//! least one other trader's swap in the front-run's direction between them.

use crate::rows::{LegRow, TxRow};
use filltax_decode::programs::{MAJORS, WSOL};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Bumped whenever the cost maths changes.
pub const COST_VERSION: u16 = 1;

/// Fills whose total cost or venue gap is beyond this many bps either way, or whose landing
/// cost is above it, are left out of medians and rankings and listed as outliers. That far from
/// CoinGecko's price, the reference itself is the likely problem (a stale or thin-pool price, a
/// token quoted in another token whose own price is off), not what the trader paid. Landing
/// above it is a dust fill: a normal priority fee on a swap worth fractions of a cent comes to
/// millions of bps and would swamp every average it is in.
pub const OUTLIER_BPS: f64 = 2000.0;

/// Whether a fill is an outlier in the sense of [`OUTLIER_BPS`].
pub fn is_outlier(total_bps: f64, venue_gap_bps: f64, landing_bps: Option<f64>) -> bool {
    !(total_bps.abs() <= OUTLIER_BPS && venue_gap_bps.abs() <= OUTLIER_BPS && landing_bps.unwrap_or(0.0) <= OUTLIER_BPS)
}

/// A fill's other balance changes are dust if worth less than this share of the given side.
const DUST_SHARE: f64 = 0.01;
/// SOL sent outside the swaps (bot and router fees) counts as a fee up to this share of the
/// fill; more than that is a transfer, not a fee.
const MAX_SOL_FEE_SHARE: f64 = 0.10;

#[derive(Clone, Debug)]
pub struct LegIn {
    pub ord: u16,
    pub dex: String,
    pub pool: String,
    pub pool_is_authority: bool,
    pub user: String,
    pub mint_in: String,
    pub mint_out: String,
    /// What the pool received.
    pub amount_in: u64,
    /// What the user side paid under the swap, fees to third parties (protocol, creator)
    /// included.
    pub amount_in_total: u64,
    pub amount_out: u64,
    pub decimals_in: u8,
    pub decimals_out: u8,
    pub vault_in: String,
    pub vault_out: String,
    pub price_before: Option<f64>,
    pub price_after: Option<f64>,
}

impl LegIn {
    /// Identifies the pool: its account, plus its vaults where the account is a program-wide
    /// authority shared by many pools (Raydium AMM v4).
    pub fn pool_key(&self) -> String {
        if self.pool_is_authority {
            let (a, b) = if self.vault_in < self.vault_out { (&self.vault_in, &self.vault_out) } else { (&self.vault_out, &self.vault_in) };
            format!("{}:{a}:{b}", self.pool)
        } else {
            self.pool.clone()
        }
    }
}

#[derive(Clone, Debug)]
pub struct TxIn {
    pub slot: u64,
    pub tx_index: u32,
    pub block_time: u32,
    pub signature: String,
    pub trader: String,
    pub route: String,
    pub fee: u64,
    pub signatures: u32,
    pub priority_fee: u64,
    pub tip_lamports: u64,
    pub tip_service: String,
    /// SOL the trader sent outside the swaps that wasn't a known tip (bot and router fees).
    pub other_sol_out: u64,
    pub platform_fees: Vec<(String, u64)>,
    pub deltas: Vec<(String, i128)>,
    pub arb_like: bool,
    pub legs: Vec<LegIn>,
}

impl TxIn {
    /// From stored rows: one `txs` row and its `swap_legs` rows.
    pub fn from_rows(tx: &TxRow, legs: &[LegRow]) -> Self {
        let sol_out: u64 = tx.sol_out_amount.iter().sum();
        let mut legs: Vec<LegIn> = legs
            .iter()
            .map(|l| LegIn {
                ord: l.ord,
                dex: l.dex.clone(),
                pool: l.pool.clone(),
                pool_is_authority: l.pool_is_authority,
                user: l.user.clone(),
                mint_in: l.mint_in.clone(),
                mint_out: l.mint_out.clone(),
                amount_in: l.amount_in,
                amount_in_total: l.amount_in_total.max(l.amount_in),
                amount_out: l.amount_out,
                decimals_in: l.decimals_in,
                decimals_out: l.decimals_out,
                vault_in: l.vault_in.clone(),
                vault_out: l.vault_out.clone(),
                price_before: l.price_before,
                price_after: l.price_after,
            })
            .collect();
        legs.sort_by_key(|l| l.ord);
        TxIn {
            slot: tx.slot,
            tx_index: tx.tx_index,
            block_time: tx.block_time,
            signature: tx.signature.to_string(),
            trader: tx.trader.clone(),
            route: tx.route.clone(),
            fee: tx.fee,
            signatures: u32::from(tx.signatures),
            priority_fee: tx.priority_fee,
            tip_lamports: tx.tip_lamports,
            tip_service: tx.tip_service.clone(),
            other_sol_out: sol_out.saturating_sub(tx.tip_lamports),
            platform_fees: tx.platform_fee_mint.iter().cloned().zip(tx.platform_fee_amount.iter().copied()).collect(),
            deltas: tx.delta_mints.iter().cloned().zip(tx.delta_amounts.iter().copied()).collect(),
            arb_like: tx.arb_like,
            legs,
        }
    }
}

/// CoinGecko USD prices by mint and time.
pub trait PriceBook {
    /// The price at `ts` (unix seconds) and how far from `ts` the nearest price point is.
    fn usd(&self, mint: &str, ts: u32) -> Option<Quote>;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quote {
    pub usd: f64,
    pub age_s: u32,
}

/// Price points per mint, linearly interpolated between the points either side of `ts` when
/// both are within `max_gap_s`, else the nearest point within `max_gap_s`.
#[derive(Default)]
pub struct SeriesBook {
    pub series: HashMap<String, Vec<(u32, f64)>>,
    pub max_gap_s: u32,
}

impl SeriesBook {
    pub fn new(max_gap_s: u32) -> Self {
        SeriesBook { series: HashMap::new(), max_gap_s }
    }

    pub fn push(&mut self, mint: &str, ts: u32, usd: f64) {
        if usd.is_finite() && usd > 0.0 {
            self.series.entry(mint.to_string()).or_default().push((ts, usd));
        }
    }

    /// Sorts each series; call once after the last `push`.
    pub fn finish(&mut self) {
        for s in self.series.values_mut() {
            s.sort_by_key(|p| p.0);
            s.dedup_by_key(|p| p.0);
        }
    }
}

impl PriceBook for SeriesBook {
    fn usd(&self, mint: &str, ts: u32) -> Option<Quote> {
        let s = self.series.get(mint)?;
        let i = s.partition_point(|p| p.0 <= ts);
        let before = i.checked_sub(1).map(|j| s[j]);
        let after = s.get(i).copied();
        let near = |p: (u32, f64)| (p.0.abs_diff(ts) <= self.max_gap_s).then_some(p);
        match (before.and_then(near), after.and_then(near)) {
            (Some(a), Some(b)) if b.0 > a.0 => {
                let w = f64::from(ts - a.0) / f64::from(b.0 - a.0);
                Some(Quote { usd: a.1 + (b.1 - a.1) * w, age_s: (ts - a.0).min(b.0 - ts) })
            }
            (Some(a), _) => Some(Quote { usd: a.1, age_s: ts - a.0 }),
            (None, Some(b)) => Some(Quote { usd: b.1, age_s: b.0 - ts }),
            (None, None) => None,
        }
    }
}

/// Fixed prices, the same at every time.
pub struct FixedBook(pub HashMap<String, f64>);

impl PriceBook for FixedBook {
    fn usd(&self, mint: &str, _ts: u32) -> Option<Quote> {
        self.0.get(mint).map(|&usd| Quote { usd, age_s: 0 })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sandwich {
    pub slot: u64,
    pub block_time: u32,
    pub pool: String,
    pub dex: String,
    pub attacker: String,
    pub front: (u32, u16),
    pub back: (u32, u16),
    pub front_signature: String,
    pub back_signature: String,
    /// (tx_index, leg ord) of each victim leg.
    pub victims: Vec<(u32, u16)>,
    pub victim_signatures: Vec<String>,
    pub mint_in: String,
    pub mint_out: String,
    pub front_in: u64,
    pub front_out: u64,
    pub back_in: u64,
    pub back_out: u64,
    /// The front-run's price move, before / after (at least 1), where the pool is priced.
    pub front_move: Option<f64>,
    pub victim_loss_usd: Option<f64>,
}

/// Finds same-slot sandwiches among the transactions of one slot.
pub fn find_sandwiches(txs: &[TxIn]) -> Vec<Sandwich> {
    // (tx position, leg position) per pool, in block order
    let mut by_pool: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
    for (ti, tx) in txs.iter().enumerate() {
        for (li, l) in tx.legs.iter().enumerate() {
            by_pool.entry(l.pool_key()).or_default().push((ti, li));
        }
    }
    let mut out = Vec::new();
    for entries in by_pool.values_mut() {
        entries.sort_by_key(|&(ti, li)| (txs[ti].tx_index, txs[ti].legs[li].ord));
        let mut used: HashSet<(usize, usize)> = HashSet::new();
        for i in 0..entries.len() {
            let (ta, la) = entries[i];
            if used.contains(&(ta, la)) {
                continue;
            }
            let (txa, a) = (&txs[ta], &txs[ta].legs[la]);
            let actor_a = (txa.trader.as_str(), a.user.as_str());
            for j in i + 1..entries.len() {
                let (tb, lb) = entries[j];
                let (txb, b) = (&txs[tb], &txs[tb].legs[lb]);
                if txb.tx_index == txa.tx_index || used.contains(&(tb, lb)) {
                    continue;
                }
                if b.mint_in != a.mint_out || b.mint_out != a.mint_in {
                    continue;
                }
                let same_actor = txb.trader == actor_a.0 || (!b.user.is_empty() && b.user == actor_a.1);
                if !same_actor {
                    continue;
                }
                // the back-run sells (most of) what the front-run bought, for more than the
                // front-run paid; volume bots that buy and sell back at a loss aren't sandwiches
                let ratio = b.amount_in as f64 / a.amount_out.max(1) as f64;
                if !(0.5..=1.05).contains(&ratio) || (b.amount_out as f64) <= a.amount_in as f64 * ratio {
                    continue;
                }
                let victims: Vec<(usize, usize)> = entries[i + 1..j]
                    .iter()
                    .copied()
                    .filter(|&(tv, lv)| {
                        let (txv, v) = (&txs[tv], &txs[tv].legs[lv]);
                        txv.tx_index > txa.tx_index
                            && txv.tx_index < txb.tx_index
                            && v.mint_in == a.mint_in
                            && v.mint_out == a.mint_out
                            && txv.trader != actor_a.0
                            && txv.trader != txb.trader
                    })
                    .collect();
                if victims.is_empty() {
                    continue;
                }
                let front_move = match (a.price_before, a.price_after) {
                    (Some(pb), Some(pa)) if pa > 0.0 && pb >= pa => Some(pb / pa),
                    _ => None,
                };
                used.insert((ta, la));
                used.insert((tb, lb));
                out.push(Sandwich {
                    slot: txa.slot,
                    block_time: txa.block_time,
                    pool: a.pool_key(),
                    dex: a.dex.clone(),
                    attacker: txa.trader.clone(),
                    front: (txa.tx_index, a.ord),
                    back: (txb.tx_index, b.ord),
                    front_signature: txa.signature.clone(),
                    back_signature: txb.signature.clone(),
                    victims: victims.iter().map(|&(tv, lv)| (txs[tv].tx_index, txs[tv].legs[lv].ord)).collect(),
                    victim_signatures: victims.iter().map(|&(tv, _)| txs[tv].signature.clone()).collect(),
                    mint_in: a.mint_in.clone(),
                    mint_out: a.mint_out.clone(),
                    front_in: a.amount_in,
                    front_out: a.amount_out,
                    back_in: b.amount_in,
                    back_out: b.amount_out,
                    front_move,
                    victim_loss_usd: None,
                });
                break;
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Trader,
    SandwichFront,
    SandwichBack,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Trader => "trader",
            Role::SandwichFront => "sandwich_front",
            Role::SandwichBack => "sandwich_back",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Skip {
    /// The trader ended with no net change in the long-tail token (arbitrage, round trips).
    ArbLike,
    /// Not one asset given for one asset received.
    NotSimple,
    /// Both sides are majors (SOL, stables, LSTs): not a long-tail fill.
    NoLongTail,
    /// A CoinGecko price is missing for one of the fill's or legs' mints.
    Unpriced,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FillCost {
    pub slot: u64,
    pub tx_index: u32,
    pub block_time: u32,
    pub signature: String,
    pub trader: String,
    pub role: Role,
    pub token: String,
    pub side: &'static str,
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
    /// Sandwich loss in USD, for the sandwich's total.
    pub sandwich_usd: f64,
}

/// The most valuable entry (unpriced ones count as 0).
fn by_value<'a>(v: &[(&'a str, f64, Option<f64>)]) -> Option<(&'a str, f64, Option<f64>)> {
    v.iter().copied().max_by(|a, b| a.2.unwrap_or(0.0).total_cmp(&b.2.unwrap_or(0.0)))
}

fn ui(raw: f64, decimals: u8) -> f64 {
    raw / 10f64.powi(i32::from(decimals))
}

/// The cost of one transaction's fill. `front_moves` maps a victim leg (tx_index, ord) to the
/// price move of the front-run before it.
pub fn fill_cost(tx: &TxIn, prices: &dyn PriceBook, front_moves: &HashMap<(u32, u16), f64>, role: Role) -> Result<FillCost, Skip> {
    if tx.arb_like && role == Role::Trader {
        return Err(Skip::ArbLike);
    }
    let majors: HashSet<&str> = MAJORS.iter().copied().collect();
    let ts = tx.block_time;
    let mut age = 0u32;
    let mut price = |mint: &str| -> Option<f64> {
        let q = prices.usd(mint, ts)?;
        age = age.max(q.age_s);
        Some(q.usd)
    };
    // decimals of every mint the legs touch; deltas in other mints can't be valued
    let mut decimals: HashMap<&str, u8> = HashMap::new();
    for l in &tx.legs {
        decimals.insert(&l.mint_in, l.decimals_in);
        decimals.insert(&l.mint_out, l.decimals_out);
    }
    // (mint, ui amount, usd value if priced)
    let mut given: Vec<(&str, f64, Option<f64>)> = Vec::new();
    let mut received: Vec<(&str, f64, Option<f64>)> = Vec::new();
    for (mint, d) in &tx.deltas {
        let Some(&dec) = decimals.get(mint.as_str()) else { continue };
        let amt = ui(d.unsigned_abs() as f64, dec);
        let usd = price(mint).map(|p| p * amt);
        if *d < 0 {
            given.push((mint, amt, usd));
        } else if *d > 0 {
            received.push((mint, amt, usd));
        }
    }
    let (Some(g), Some(r)) = (by_value(&given), by_value(&received)) else { return Err(Skip::NotSimple) };
    if g.0 == r.0 {
        return Err(Skip::NotSimple);
    }
    let (Some(given_usd), Some(received_usd)) = (g.2, r.2) else { return Err(Skip::Unpriced) };
    if given_usd <= 0.0 {
        return Err(Skip::Unpriced);
    }
    // anything else must be dust
    for x in given.iter().chain(received.iter()) {
        if x.0 != g.0 && x.0 != r.0 && x.2.is_none_or(|v| v > DUST_SHARE * given_usd) {
            return Err(Skip::NotSimple);
        }
    }
    let token = match (majors.contains(g.0), majors.contains(r.0)) {
        (true, true) => return Err(Skip::NoLongTail),
        (true, false) | (false, false) => r.0,
        (false, true) => g.0,
    };
    let n = given_usd;
    let sol = price(WSOL);
    let mut total = given_usd - received_usd;

    let (mut venue, mut sandwich, mut fee_impact, mut unsplit) = (0.0, 0.0, 0.0, 0.0);
    let mut unpriced_legs = 0u8;
    let mut sandwiched = false;
    // a leg through a token without a CoinGecko price can't be valued on its own, but the
    // fill's total still can (from what the trader gave and received)
    let mut unvalued = false;
    for l in &tx.legs {
        let (Some(p_in), Some(p_out)) = (price(&l.mint_in), price(&l.mint_out)) else {
            unpriced_legs = unpriced_legs.saturating_add(1);
            unvalued = true;
            continue;
        };
        let a_in = ui(l.amount_in as f64, l.decimals_in);
        // fees the swap paid to third parties on the input side (protocol, creator)
        let side_fees = ui(l.amount_in_total.saturating_sub(l.amount_in) as f64, l.decimals_in) * p_in;
        let in_usd = a_in * p_in;
        let out_usd = ui(l.amount_out as f64, l.decimals_out) * p_out;
        match l.price_before {
            Some(pb) => {
                let mv = front_moves.get(&(tx.tx_index, l.ord)).copied();
                sandwiched |= mv.is_some();
                let p_ref = pb * mv.unwrap_or(1.0);
                let mid_ref = a_in * p_ref * p_out;
                let mid = a_in * pb * p_out;
                venue += in_usd - mid_ref;
                sandwich += mid_ref - mid;
                fee_impact += mid - out_usd + side_fees;
            }
            None => {
                unpriced_legs = unpriced_legs.saturating_add(1);
                unsplit += in_usd - out_usd + side_fees;
            }
        }
    }
    // fees the trader paid outside the swaps: token platform fees (already in the deltas) and
    // SOL bot fees (taken out of the deltas, so added to the total here)
    let mut platform = 0.0;
    for (mint, amt) in &tx.platform_fees {
        if let (Some(&dec), Some(p)) = (decimals.get(mint.as_str()), price(mint)) {
            platform += ui(*amt as f64, dec) * p;
        }
    }
    if let Some(p) = sol {
        let bot = ui(tx.other_sol_out as f64, 9) * p;
        if bot > 0.0 && bot <= MAX_SOL_FEE_SHARE * n {
            platform += bot;
            total += bot;
        }
    }
    let fee_impact = fee_impact + platform;
    let residual = total - venue - sandwich - fee_impact - unsplit;
    // with an unvalued leg, what the valued legs don't explain is unsplit, not residual
    let (unsplit, residual) = if unvalued { (unsplit + residual, 0.0) } else { (unsplit, residual) };
    let bps = |usd: f64| usd / n * 1e4;
    let landing = sol.map(|p| bps(ui((tx.priority_fee + tx.tip_lamports) as f64, 9) * p));
    let base_fee = tx.fee.saturating_sub(tx.priority_fee);
    Ok(FillCost {
        slot: tx.slot,
        tx_index: tx.tx_index,
        block_time: tx.block_time,
        signature: tx.signature.clone(),
        trader: tx.trader.clone(),
        role,
        token: token.to_string(),
        side: if token == r.0 { "buy" } else { "sell" },
        mint_given: g.0.to_string(),
        mint_received: r.0.to_string(),
        amount_given: g.1,
        amount_received: r.1,
        notional_usd: n,
        route: tx.route.clone(),
        dexes: tx.legs.iter().map(|l| l.dex.clone()).collect(),
        pools: tx.legs.iter().map(|l| l.pool.clone()).collect(),
        n_legs: tx.legs.len().min(255) as u8,
        unpriced_legs,
        sandwiched,
        total_bps: bps(total),
        venue_gap_bps: bps(venue),
        fee_impact_bps: bps(fee_impact),
        platform_fee_bps: bps(platform),
        sandwich_bps: bps(sandwich),
        unsplit_bps: bps(unsplit),
        residual_bps: bps(residual),
        landing_bps: landing,
        priority_fee: tx.priority_fee,
        tip_lamports: tx.tip_lamports,
        tip_service: tx.tip_service.clone(),
        base_fee,
        price_age_s: age,
        sandwich_usd: sandwich,
    })
}

#[derive(Debug, Default)]
pub struct BlockCosts {
    pub fills: Vec<FillCost>,
    pub sandwiches: Vec<Sandwich>,
    pub skipped: HashMap<Skip, usize>,
}

/// Sandwiches and fill costs for the transactions of one slot.
pub fn analyse_slot(txs: &[TxIn], prices: &dyn PriceBook) -> BlockCosts {
    let mut sandwiches = find_sandwiches(txs);
    let mut roles: HashMap<u32, Role> = HashMap::new();
    let mut front_moves: HashMap<(u32, u16), f64> = HashMap::new();
    for s in &sandwiches {
        roles.insert(s.front.0, Role::SandwichFront);
        roles.insert(s.back.0, Role::SandwichBack);
        if let Some(m) = s.front_move {
            for v in &s.victims {
                front_moves.insert(*v, m);
            }
        }
    }
    let mut out = BlockCosts::default();
    for tx in txs {
        let role = roles.get(&tx.tx_index).copied().unwrap_or(Role::Trader);
        match fill_cost(tx, prices, &front_moves, role) {
            Ok(f) => out.fills.push(f),
            Err(e) => *out.skipped.entry(e).or_default() += 1,
        }
    }
    for s in &mut sandwiches {
        let victims: HashSet<u32> = s.victims.iter().map(|v| v.0).collect();
        let loss: Vec<f64> = out.fills.iter().filter(|f| victims.contains(&f.tx_index) && f.sandwiched).map(|f| f.sandwich_usd).collect();
        if s.front_move.is_some() && !loss.is_empty() {
            s.victim_loss_usd = Some(loss.iter().sum());
        }
    }
    out.sandwiches = sandwiches;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outliers_include_dust_landing() {
        assert!(!is_outlier(150.0, -40.0, Some(12.0)));
        assert!(!is_outlier(150.0, -40.0, None));
        assert!(!is_outlier(-2000.0, 2000.0, Some(2000.0)));
        assert!(is_outlier(2500.0, 0.0, None));
        assert!(is_outlier(0.0, -2500.0, Some(0.0)));
        // a 75,000-lamport priority fee on a swap worth a hundredth of a cent
        assert!(is_outlier(100.0, 10.0, Some(72_535_571_892.0)));
    }

    /// A leg on pool `P`: (mint, amount) in, (mint, amount) out, (price before, price after).
    fn leg(user: &str, (mint_in, a_in): (&str, u64), (mint_out, a_out): (&str, u64), (pb, pa): (f64, f64)) -> LegIn {
        LegIn {
            ord: 0,
            dex: "test".into(),
            pool: "P".into(),
            pool_is_authority: false,
            user: user.into(),
            mint_in: mint_in.into(),
            mint_out: mint_out.into(),
            amount_in: a_in,
            amount_in_total: a_in,
            amount_out: a_out,
            decimals_in: 6,
            decimals_out: 6,
            vault_in: String::new(),
            vault_out: String::new(),
            price_before: Some(pb),
            price_after: Some(pa),
        }
    }

    fn tx(tx_index: u32, trader: &str, legs: Vec<LegIn>, deltas: Vec<(&str, i128)>) -> TxIn {
        TxIn {
            slot: 1,
            tx_index,
            block_time: 100,
            signature: format!("sig{tx_index}"),
            trader: trader.into(),
            route: "direct".into(),
            fee: 5000,
            signatures: 1,
            priority_fee: 0,
            tip_lamports: 0,
            tip_service: String::new(),
            other_sol_out: 0,
            platform_fees: vec![],
            deltas: deltas.into_iter().map(|(m, d)| (m.to_string(), d)).collect(),
            arb_like: false,
            legs,
        }
    }

    const USDC: &str = filltax_decode::programs::USDC;

    #[test]
    fn split_adds_up_and_sandwich_is_found() {
        // a made-up pool for the arithmetic: TOK at $0.5 on CoinGecko; the pool sells TOK at
        // 2.0 TOK per USDC before the front-run, which moves it to 1.98
        let prices = FixedBook(HashMap::from([(USDC.to_string(), 1.0), ("TOK".to_string(), 0.5)]));
        let front = tx(
            1,
            "attacker",
            vec![leg("attacker", (USDC, 100_000_000), ("TOK", 199_000_000), (2.0, 1.98))],
            vec![(USDC, -100_000_000), ("TOK", 199_000_000)],
        );
        let victim = tx(
            2,
            "victim",
            vec![leg("victim", (USDC, 10_000_000), ("TOK", 19_700_000), (1.98, 1.978))],
            vec![(USDC, -10_000_000), ("TOK", 19_700_000)],
        );
        let back = tx(
            3,
            "attacker",
            vec![leg("attacker", ("TOK", 199_000_000), (USDC, 100_400_000), (0.5051, 0.5))],
            vec![("TOK", -199_000_000), (USDC, 100_400_000)],
        );
        let r = analyse_slot(&[front, victim, back], &prices);
        assert_eq!(r.sandwiches.len(), 1);
        let s = &r.sandwiches[0];
        assert_eq!((s.front.0, s.back.0, s.victims.as_slice()), (1, 3, &[(2u32, 0u16)][..]));
        let v = r.fills.iter().find(|f| f.tx_index == 2).unwrap();
        assert!(v.sandwiched && v.role == Role::Trader);
        // victim: gave $10, got 19.7 TOK = $9.85: 150 bps in total
        assert!((v.total_bps - 150.0).abs() < 1e-9);
        // venue gap: CoinGecko 2.0 TOK per USDC vs pool 2.0 before the front-run: 0
        assert!(v.venue_gap_bps.abs() < 1e-9);
        // sandwich: 2.0 -> 1.98 is 100 bps
        assert!((v.sandwich_bps - 100.0).abs() < 1e-6);
        // fee and impact: 1.98 -> 1.97 filled is 50 bps
        assert!((v.fee_impact_bps - 50.0).abs() < 1e-6);
        assert!(v.residual_bps.abs() < 1e-9);
        let roles: Vec<Role> = r.fills.iter().map(|f| f.role).collect();
        assert!(roles.contains(&Role::SandwichFront) && roles.contains(&Role::SandwichBack));
        assert!(s.victim_loss_usd.unwrap() > 0.0);
    }

    #[test]
    fn a_hop_through_an_unpriced_token_is_unsplit() {
        // USDC -> MID -> TOK, where MID has no CoinGecko price: the total is known, the first
        // leg can't be valued, the second can
        let prices = FixedBook(HashMap::from([(USDC.to_string(), 1.0), ("TOK".to_string(), 0.5)]));
        let mut l2 = leg("t", ("MID", 50_000_000), ("TOK", 19_800_000), (0.4, 0.399));
        l2.ord = 1;
        let t = tx(
            1,
            "t",
            vec![leg("t", (USDC, 10_000_000), ("MID", 50_000_000), (5.0, 4.99)), l2],
            vec![(USDC, -10_000_000), ("TOK", 19_800_000)],
        );
        let r = analyse_slot(&[t], &prices);
        let f = &r.fills[0];
        // gave $10, got 19.8 TOK = $9.90: 100 bps; no price for MID, so all of it is unsplit
        assert_eq!(f.unpriced_legs, 2);
        assert!((f.total_bps - 100.0).abs() < 1e-9);
        assert!((f.unsplit_bps - 100.0).abs() < 1e-9 && f.residual_bps == 0.0);
        let parts = f.venue_gap_bps + f.fee_impact_bps + f.sandwich_bps + f.unsplit_bps + f.residual_bps;
        assert!((parts - f.total_bps).abs() < 1e-9);
    }

    #[test]
    fn buying_and_selling_back_at_a_loss_is_not_a_sandwich() {
        // a volume bot: buys, someone else buys, the bot sells everything back for less
        let a = tx(1, "bot", vec![leg("bot", (USDC, 100_000_000), ("TOK", 199_000_000), (2.0, 1.98))], vec![]);
        let v = tx(2, "victim", vec![leg("victim", (USDC, 10_000_000), ("TOK", 19_700_000), (1.98, 1.978))], vec![]);
        let b = tx(3, "bot", vec![leg("bot", ("TOK", 199_000_000), (USDC, 99_500_000), (0.5051, 0.5))], vec![]);
        assert!(find_sandwiches(&[a, v, b]).is_empty());
    }

    #[test]
    fn series_book_interpolates_within_the_gap() {
        let mut b = SeriesBook::new(120);
        b.push("M", 100, 1.0);
        b.push("M", 160, 2.0);
        b.finish();
        assert_eq!(b.usd("M", 130), Some(Quote { usd: 1.5, age_s: 30 }));
        assert_eq!(b.usd("M", 200), Some(Quote { usd: 2.0, age_s: 40 }));
        assert_eq!(b.usd("M", 1000), None);
        assert_eq!(b.usd("X", 130), None);
    }
}
