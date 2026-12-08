//! Pool prices from swap events, for pools whose price isn't the ratio of their vault balances
//! (concentrated liquidity, bins, bonding curves), and exact reserves for constant-product pools
//! whose vaults also hold unclaimed fees.
//!
//! An event is tied to the invocation that emitted it: a `Program data:` log line (Anchor
//! `emit!`), a `ray_log` line, or a self-CPI whose data starts with Anchor's event tag
//! (`emit_cpi!`). Layouts are from each program's published source or IDL; every parser checks
//! the length and the discriminator, so an unknown layout yields no price rather than a wrong
//! one.
//!
//! Prices are units of `mint_out` per unit of `mint_in`, in UI units (decimals applied), the
//! same convention as [`crate::Leg::price_before`].

use crate::legs::{Leg, PriceSource};
use crate::tree::Invocation;
use crate::view::{LogKind, TxView};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

/// Prefix of an Anchor `emit_cpi!` instruction: Anchor's `EVENT_IX_TAG`, 0x1d9acb512ea545e4,
/// as little-endian bytes.
pub const EVENT_IX_TAG: [u8; 8] = [0xe4, 0x45, 0xa5, 0x2e, 0x51, 0xcb, 0x9a, 0x1d];

/// Anchor event discriminator: sha256("event:<Name>")[..8].
pub fn discriminator(name: &str) -> [u8; 8] {
    let h = Sha256::digest(format!("event:{name}").as_bytes());
    h[..8].try_into().unwrap()
}

struct Discs {
    traded: [u8; 8],
    swap_event: [u8; 8],
    swap: [u8; 8],
    evt_swap2: [u8; 8],
    trade_event: [u8; 8],
    buy_event: [u8; 8],
    sell_event: [u8; 8],
}

fn discs() -> &'static Discs {
    static D: OnceLock<Discs> = OnceLock::new();
    D.get_or_init(|| Discs {
        traded: discriminator("Traded"),
        swap_event: discriminator("SwapEvent"),
        swap: discriminator("Swap"),
        evt_swap2: discriminator("EvtSwap2"),
        trade_event: discriminator("TradeEvent"),
        buy_event: discriminator("BuyEvent"),
        sell_event: discriminator("SellEvent"),
    })
}

fn u64_at(d: &[u8], o: usize) -> Option<u64> {
    d.get(o..o + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()))
}
fn u128_at(d: &[u8], o: usize) -> Option<u128> {
    d.get(o..o + 16).map(|b| u128::from_le_bytes(b.try_into().unwrap()))
}
fn i32_at(d: &[u8], o: usize) -> Option<i32> {
    d.get(o..o + 4).map(|b| i32::from_le_bytes(b.try_into().unwrap()))
}

/// A swap event's pool state, as decoded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PoolEvent {
    /// Orca Whirlpool `Traded`: sqrt prices (Q64.64, token B per token A) before and after.
    Whirlpool { a_to_b: bool, pre_sqrt: u128, post_sqrt: u128, input: u64, output: u64 },
    /// Raydium CLMM `SwapEvent` (and its forks: PancakeSwap v3, Byreal): sqrt price and
    /// liquidity after the swap. `amount_0`/`amount_1` are what the user paid and got; the
    /// newer layout adds the trade fee in each token (a fee charged on the output is on top
    /// of what the user got).
    Clmm { zero_for_one: bool, amount_0: u64, amount_1: u64, sqrt_after: u128, liquidity: u128, tick: i32, fee_0: u64, fee_1: u64 },
    /// Meteora DLMM `Swap`: the active bin before and after, and amounts (input includes fee).
    Dlmm { swap_for_y: bool, start_bin: i32, end_bin: i32, amount_in: u64, amount_out: u64, fee: u64 },
    /// Meteora DAMM v2 `EvtSwap2`: sqrt price after (Q64.64, B per A) and the pool-side amounts.
    DammV2 { a_to_b: bool, input_excl_fee: u64, input_incl_fee: u64, output: u64, fees: u64, next_sqrt: u128 },
    /// Raydium CPMM `SwapEvent`: the curve's reserves just before the swap.
    Cpmm { input_vault_before: u64, output_vault_before: u64, input: u64, output: u64 },
    /// Raydium AMM v4 `ray_log` swap: reserves before the swap (vaults minus pending PnL), and
    /// the swap's amounts.
    RayLog { coin_to_pc: bool, pool_coin: u64, pool_pc: u64, amount_in: u64, amount_out: u64 },
    /// PumpSwap `BuyEvent` / `SellEvent`: the pool's vault reserves before the trade, and the
    /// trade's base and quote amounts before fees.
    PumpSwap { is_buy: bool, base_amount: u64, quote_amount: u64, pool_base: u64, pool_quote: u64 },
    /// Pump.fun `TradeEvent`: virtual reserves after the trade.
    PumpTrade { is_buy: bool, sol_amount: u64, token_amount: u64, virtual_sol_after: u64, virtual_token_after: u64 },
}

impl PoolEvent {
    /// The DEXes that emit this event. Anchor discriminators hash only the event's name, so
    /// another program's `TradeEvent` or `SwapEvent` would otherwise be read with this layout.
    fn emitted_by(&self, dex: &str) -> bool {
        match self {
            PoolEvent::Whirlpool { .. } => dex == "orca_whirlpool",
            PoolEvent::Clmm { .. } => matches!(dex, "raydium_clmm" | "pancakeswap_v3" | "byreal"),
            PoolEvent::Dlmm { .. } => dex == "meteora_dlmm",
            PoolEvent::DammV2 { .. } => dex == "meteora_damm_v2",
            PoolEvent::Cpmm { .. } => dex == "raydium_cpmm",
            PoolEvent::RayLog { .. } => dex == "raydium_amm_v4",
            PoolEvent::PumpSwap { .. } => dex == "pumpswap",
            PoolEvent::PumpTrade { .. } => dex == "pumpfun",
        }
    }

    /// Amounts in and out the event reports, with and without fees where it gives both.
    fn amounts(&self) -> Vec<(u64, u64)> {
        match *self {
            PoolEvent::Whirlpool { input, output, .. } => vec![(input, output)],
            PoolEvent::Clmm { zero_for_one, amount_0, amount_1, .. } => {
                vec![if zero_for_one { (amount_0, amount_1) } else { (amount_1, amount_0) }]
            }
            PoolEvent::Dlmm { amount_in, amount_out, .. } => vec![(amount_in, amount_out)],
            PoolEvent::DammV2 { input_excl_fee, input_incl_fee, output, .. } => vec![(input_incl_fee, output), (input_excl_fee, output)],
            PoolEvent::Cpmm { input, output, .. } => vec![(input, output)],
            PoolEvent::RayLog { amount_in, amount_out, .. } => vec![(amount_in, amount_out)],
            PoolEvent::PumpSwap { is_buy, base_amount, quote_amount, .. } => {
                vec![if is_buy { (quote_amount, base_amount) } else { (base_amount, quote_amount) }]
            }
            PoolEvent::PumpTrade { is_buy, sol_amount, token_amount, .. } => {
                vec![if is_buy { (sol_amount, token_amount) } else { (token_amount, sol_amount) }]
            }
        }
    }

    /// Whether the event reports this leg's input or output amount.
    fn matches(&self, leg: &Leg) -> bool {
        self.amounts()
            .iter()
            .any(|&(i, o)| i == leg.amount_in || i == leg.amount_in_total || o == leg.amount_out || o == leg.amount_out + leg.fee_out)
    }
}

/// The event for a leg: of the events its invocation emitted that its DEX emits, the one whose
/// amounts match the leg's; or the only one, when there's just one (fee accounting can make
/// its amounts differ from the token transfers).
fn event_for(view: &TxView, invs: &[Invocation<'_>], leg: &Leg) -> Option<PoolEvent> {
    let evs: Vec<PoolEvent> = events_of(view, invs, leg.ord).into_iter().filter(|e| e.emitted_by(leg.dex)).collect();
    if let Some(e) = evs.iter().find(|e| e.matches(leg)) {
        return Some(*e);
    }
    match evs.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

/// The pool can't fill better than its own price before the swap (rounding aside), and the
/// fill's shortfall from it (fee and impact) stays under half. A price outside that is not the
/// pool's, so it is dropped rather than shown.
fn brackets_fill(before: f64, after: Option<f64>, leg: &Leg) -> bool {
    if leg.amount_in == 0 || leg.amount_out == 0 {
        return false;
    }
    let fill = leg.amount_out as f64 / leg.amount_in as f64 * scale(leg.decimals_in, leg.decimals_out);
    let ratio = fill / before;
    let after_ok = after.is_none_or(|a| a <= before * (1.0 + 1e-6) && fill >= a * 0.5);
    ratio.is_finite() && (0.5..=1.0 + 1e-3).contains(&ratio) && after_ok
}

/// Decodes one event payload (discriminator first), if it is a layout we know.
pub fn parse(kind: LogKind, d: &[u8]) -> Option<PoolEvent> {
    if kind == LogKind::RayLog {
        // log_type 3 = SwapBaseIn, 4 = SwapBaseOut; both are 57 bytes with direction at 17 and
        // reserves at 33 and 41. direction 1 = PC to coin, 2 = coin to PC. SwapBaseIn has the
        // amount in at 1 and the amount out at 49; SwapBaseOut the amount out at 9 and the
        // amount in at 49.
        if d.len() != 57 || !matches!(d[0], 3 | 4) {
            return None;
        }
        let dir = u64_at(d, 17)?;
        if !matches!(dir, 1 | 2) {
            return None;
        }
        let (amount_in, amount_out) = if d[0] == 3 { (u64_at(d, 1)?, u64_at(d, 49)?) } else { (u64_at(d, 49)?, u64_at(d, 9)?) };
        return Some(PoolEvent::RayLog { coin_to_pc: dir == 2, pool_coin: u64_at(d, 33)?, pool_pc: u64_at(d, 41)?, amount_in, amount_out });
    }
    let disc: [u8; 8] = d.get(..8)?.try_into().ok()?;
    let k = discs();
    if disc == k.traded && d.len() == 121 {
        return Some(PoolEvent::Whirlpool {
            a_to_b: d[40] != 0,
            pre_sqrt: u128_at(d, 41)?,
            post_sqrt: u128_at(d, 57)?,
            input: u64_at(d, 73)?,
            output: u64_at(d, 81)?,
        });
    }
    if disc == k.swap_event && (d.len() == 205 || d.len() == 221) {
        return Some(PoolEvent::Clmm {
            amount_0: u64_at(d, 136)?,
            amount_1: u64_at(d, 152)?,
            zero_for_one: d[168] != 0,
            sqrt_after: u128_at(d, 169)?,
            liquidity: u128_at(d, 185)?,
            tick: i32_at(d, 201)?,
            fee_0: u64_at(d, 205).unwrap_or(0),
            fee_1: u64_at(d, 213).unwrap_or(0),
        });
    }
    if disc == k.swap_event && (d.len() == 89 || d.len() == 170) {
        return Some(PoolEvent::Cpmm {
            input_vault_before: u64_at(d, 40)?,
            output_vault_before: u64_at(d, 48)?,
            input: u64_at(d, 56)?,
            output: u64_at(d, 64)?,
        });
    }
    if disc == k.swap && d.len() == 137 {
        return Some(PoolEvent::Dlmm {
            start_bin: i32_at(d, 72)?,
            end_bin: i32_at(d, 76)?,
            amount_in: u64_at(d, 80)?,
            amount_out: u64_at(d, 88)?,
            swap_for_y: d[96] != 0,
            fee: u64_at(d, 97)?,
        });
    }
    if disc == k.evt_swap2 && d.len() == 188 {
        let fees = [108, 116, 124, 132].iter().map(|&o| u64_at(d, o)).sum::<Option<u64>>()?;
        return Some(PoolEvent::DammV2 {
            a_to_b: d[40] == 0,
            input_incl_fee: u64_at(d, 60)?,
            input_excl_fee: u64_at(d, 68)?,
            output: u64_at(d, 84)?,
            next_sqrt: u128_at(d, 92)?,
            fees,
        });
    }
    if (disc == k.buy_event || disc == k.sell_event) && d.len() >= 72 {
        // timestamp, base amount, quote limit, user reserves (2), pool base, pool quote, quote
        // amount, LP fee bps, LP fee, protocol fee bps, protocol fee, quote with LP fee, ...
        let is_buy = disc == k.buy_event;
        // A buy's amount on the curve is the quote with LP fee less the LP fee. In `buy` events
        // that equals the quote amount field, but `buy_exact_quote_in` puts the user's whole
        // spend (fees included) there instead.
        let curve_quote = || u64_at(d, 104)?.checked_sub(u64_at(d, 80)?).filter(|q| *q > 0);
        let quote_amount = if is_buy { curve_quote().or(u64_at(d, 64))? } else { u64_at(d, 64)? };
        return Some(PoolEvent::PumpSwap {
            is_buy,
            base_amount: u64_at(d, 16)?,
            pool_base: u64_at(d, 48)?,
            pool_quote: u64_at(d, 56)?,
            quote_amount,
        });
    }
    if disc == k.trade_event && d.len() >= 129 {
        return Some(PoolEvent::PumpTrade {
            sol_amount: u64_at(d, 40)?,
            token_amount: u64_at(d, 48)?,
            is_buy: d[56] != 0,
            virtual_sol_after: u64_at(d, 97)?,
            virtual_token_after: u64_at(d, 105)?,
        });
    }
    None
}

/// Events emitted by invocation `ord`: its log lines, and self-CPIs carrying Anchor's event tag.
pub fn events_of(view: &TxView, invs: &[Invocation<'_>], ord: u16) -> Vec<PoolEvent> {
    let mut out: Vec<PoolEvent> = view.logs.iter().filter(|l| l.invocation == ord).filter_map(|l| parse(l.kind, &l.data)).collect();
    let Some(me) = invs.get(ord as usize) else { return out };
    for inv in invs.iter().filter(|i| i.parent == Some(ord) && i.program_idx == me.program_idx) {
        if inv.data.len() > 8 && inv.data[..8] == EVENT_IX_TAG {
            // the same event often appears both as a log line and as a self-CPI
            if let Some(e) = parse(LogKind::ProgramData, &inv.data[8..])
                && !out.contains(&e)
            {
                out.push(e);
            }
        }
    }
    out
}

const Q64: f64 = 18_446_744_073_709_551_616.0;

fn scale(decimals_in: u8, decimals_out: u8) -> f64 {
    10f64.powi(i32::from(decimals_in) - i32::from(decimals_out))
}

/// Price of token B (or 1) per token A (or 0) in raw units, from a Q64.64 sqrt price.
fn raw_from_sqrt(sqrt: f64) -> f64 {
    let s = sqrt / Q64;
    s * s
}

/// (price before, price after, source) for a leg, in `mint_out` per `mint_in` UI units.
/// `in_is_a`: whether `mint_in` is the pool's token A / 0 / X (from the event's direction).
fn oriented(raw_b_per_a_before: f64, raw_b_per_a_after: Option<f64>, in_is_a: bool, leg: &Leg) -> (Option<f64>, Option<f64>) {
    let k = scale(leg.decimals_in, leg.decimals_out);
    let orient = |raw: f64| {
        let p = if in_is_a { raw } else { 1.0 / raw };
        let p = p * k;
        (p.is_finite() && p > 0.0).then_some(p)
    };
    (orient(raw_b_per_a_before), raw_b_per_a_after.and_then(orient))
}

/// Meteora DLMM bin steps (basis points) offered when pools are created.
const DLMM_BIN_STEPS: &[u32] = &[1, 2, 4, 5, 8, 10, 15, 16, 20, 25, 30, 40, 50, 60, 75, 80, 100, 125, 150, 200, 250, 300, 400];

/// A DLMM bin's price is `(1 + bin_step / 10_000) ^ bin_id` (Y per X, raw). The event gives the
/// start and end bins but not the pool's bin step. Each bin fills at its own fixed price, so
/// the average fill price lies between the start and end bin prices; only one bin step puts it
/// there when bin ids are far from 0. Returns (bin step, Y-per-X raw price at the start bin).
pub fn dlmm_start_price(start_bin: i32, end_bin: i32, x_in_or_out: f64, y_in_or_out: f64) -> Option<(u32, f64)> {
    let avg = y_in_or_out / x_in_or_out; // Y per X
    if !(avg.is_finite() && avg > 0.0) {
        return None;
    }
    let fits: Vec<(u32, f64)> = DLMM_BIN_STEPS
        .iter()
        .filter_map(|&s| {
            let base = 1.0 + f64::from(s) / 10_000.0;
            let p_start = base.powi(start_bin);
            let p_end = base.powi(end_bin);
            let (lo, hi) = if p_start < p_end { (p_start, p_end) } else { (p_end, p_start) };
            // single-bin swaps fill at exactly the bin price, up to rounding of the amounts
            let tol = 1e-6 + 1.0 / x_in_or_out.min(y_in_or_out).max(1.0);
            (avg >= lo * (1.0 - tol) && avg <= hi * (1.0 + tol)).then_some((s, p_start))
        })
        .collect();
    match fits.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

/// Sets `price_before`, `price_after` and `price_source` on every leg that has a pool event.
pub fn enrich(view: &TxView, invs: &[Invocation<'_>], legs: &mut [Leg]) {
    for leg in legs.iter_mut() {
        let Some(event) = event_for(view, invs, leg) else { continue };
        let (before, after, source) = match event {
            PoolEvent::Whirlpool { a_to_b, pre_sqrt, post_sqrt, .. } => {
                let (b, a) = oriented(raw_from_sqrt(pre_sqrt as f64), Some(raw_from_sqrt(post_sqrt as f64)), a_to_b, leg);
                (b, a, PriceSource::Event)
            }
            PoolEvent::Clmm { zero_for_one, amount_0, amount_1, sqrt_after, liquidity, fee_0, fee_1, .. } => {
                // Within one tick range, sqrt(P) moves by dy/L and 1/sqrt(P) by dx/L. The
                // output side, plus any fee charged on it, is what left the curve, so it gives
                // the sqrt price before exactly unless the swap crossed an initialised tick
                // (then L changed on the way).
                let (amount_0, amount_1) = if zero_for_one { (amount_0, amount_1 + fee_1) } else { (amount_0 + fee_0, amount_1) };
                let l = liquidity as f64;
                let sa = sqrt_after as f64 / Q64;
                let sb = if l <= 0.0 {
                    None
                } else if zero_for_one {
                    Some(sa + amount_1 as f64 / l)
                } else {
                    let inv = 1.0 / sa + amount_0 as f64 / l;
                    (inv > 0.0).then(|| 1.0 / inv)
                };
                match sb {
                    Some(sb) => {
                        let (b, a) = oriented(sb * sb, Some(sa * sa), zero_for_one, leg);
                        (b, a, PriceSource::EventBacksolved)
                    }
                    None => continue,
                }
            }
            PoolEvent::DammV2 { a_to_b, input_excl_fee, input_incl_fee, output, fees, next_sqrt } => {
                // DAMM v2 is one liquidity range, so (pool B delta) / (pool A delta) =
                // sqrt(P_before) * sqrt(P_after) exactly; fees are left out of both deltas.
                let fee_on_input = input_incl_fee > input_excl_fee;
                let d_in = input_excl_fee as f64;
                let d_out = if fee_on_input { output as f64 } else { (output + fees) as f64 };
                let (da, db) = if a_to_b { (d_in, d_out) } else { (d_out, d_in) };
                let sa = next_sqrt as f64 / Q64;
                if da <= 0.0 || sa <= 0.0 {
                    continue;
                }
                let sb = (db / da) / sa;
                let (b, a) = oriented(sb * sb, Some(sa * sa), a_to_b, leg);
                (b, a, PriceSource::EventBacksolved)
            }
            PoolEvent::Dlmm { swap_for_y, start_bin, end_bin, amount_in, amount_out, fee } => {
                let net_in = amount_in.saturating_sub(fee) as f64;
                let (x, y) = if swap_for_y { (net_in, amount_out as f64) } else { (amount_out as f64, net_in) };
                match dlmm_start_price(start_bin, end_bin, x, y) {
                    Some((step, p_start)) => {
                        let p_end = (1.0 + f64::from(step) / 10_000.0).powi(end_bin);
                        let (b, a) = oriented(p_start, Some(p_end), swap_for_y, leg);
                        (b, a, PriceSource::Event)
                    }
                    None => continue,
                }
            }
            PoolEvent::Cpmm { input_vault_before, output_vault_before, input, output } => {
                let k = scale(leg.decimals_in, leg.decimals_out);
                let b = (input_vault_before > 0).then(|| output_vault_before as f64 / input_vault_before as f64 * k);
                let a = (input_vault_before + input > 0)
                    .then(|| output_vault_before.saturating_sub(output) as f64 / (input_vault_before + input) as f64 * k);
                (b, a, PriceSource::Event)
            }
            PoolEvent::RayLog { coin_to_pc, pool_coin, pool_pc, .. } => {
                let (r_in, r_out) = if coin_to_pc { (pool_coin, pool_pc) } else { (pool_pc, pool_coin) };
                let k = scale(leg.decimals_in, leg.decimals_out);
                let b = (r_in > 0).then(|| r_out as f64 / r_in as f64 * k);
                let a = (r_in + leg.amount_in > 0)
                    .then(|| r_out.saturating_sub(leg.amount_out + leg.fee_out) as f64 / (r_in + leg.amount_in) as f64 * k);
                (b, a, PriceSource::Event)
            }
            PoolEvent::PumpSwap { is_buy, base_amount, quote_amount, pool_base, pool_quote } => {
                // Many PumpSwap pools trade on a larger quote reserve than their vault holds:
                // buys pay more and sells get more than x*y=k on the vaults gives. So take the
                // constant-product curve through the trade itself: its quote reserve Q' solves
                // quote = Q' * base / (B -/+ base). For pools without the extra reserve Q' is the
                // vault balance, up to rounding.
                let (b, base, quote) = (pool_base as f64, base_amount as f64, quote_amount as f64);
                if base <= 0.0 || b <= base {
                    continue;
                }
                let q_eff = if is_buy { quote * (b - base) / base } else { quote * (b + base) / base };
                if !(q_eff.is_finite() && q_eff > 0.5 * pool_quote as f64 && q_eff < 4.0 * pool_quote as f64) {
                    continue;
                }
                // raw base per quote, before and after
                let (before, after) =
                    if is_buy { (b / q_eff, (b - base) / (q_eff + quote)) } else { (b / q_eff, (b + base) / (q_eff - quote)) };
                // a buy has quote in, so out-per-in is base per quote; a sell is the inverse
                let (b, a) = oriented(before, Some(after), is_buy, leg);
                (b, a, PriceSource::EventBacksolved)
            }
            PoolEvent::PumpTrade { is_buy, sol_amount, token_amount, virtual_sol_after, virtual_token_after } => {
                // reserves after the trade, rolled back by the trade itself
                let (vs_b, vt_b) = if is_buy {
                    (virtual_sol_after.checked_sub(sol_amount), virtual_token_after.checked_add(token_amount))
                } else {
                    (virtual_sol_after.checked_add(sol_amount), virtual_token_after.checked_sub(token_amount))
                };
                let (Some(vs_b), Some(vt_b)) = (vs_b, vt_b) else { continue };
                // raw tokens per lamport; a buy has SOL in
                let raw = |vs: u64, vt: u64| vt as f64 / vs as f64;
                let (b, a) = oriented(raw(vs_b, vt_b), Some(raw(virtual_sol_after, virtual_token_after)), is_buy, leg);
                (b, a, PriceSource::Event)
            }
        };
        if let Some(b) = before
            && brackets_fill(b, after, leg)
        {
            leg.price_before = before;
            leg.price_after = after;
            leg.price_source = source;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discriminators_match_anchor() {
        assert_eq!(EVENT_IX_TAG, 0x1d9a_cb51_2ea5_45e4u64.to_le_bytes());
        // the Raydium CLMM SwapEvent discriminator, as it starts the event's log data
        assert_eq!(discriminator("SwapEvent"), [0x40, 0xc6, 0xcd, 0xe8, 0x26, 0x08, 0x71, 0xe2]);
    }

    #[test]
    fn dlmm_bin_step_is_inferred() {
        // bin step 25, X in: bins -3000 down to -3002, average price between their prices
        let base: f64 = 1.0025;
        let p = |b: i32| base.powi(b);
        let avg = (p(-3000) + p(-3001) + p(-3002)) / 3.0;
        let (step, start) = dlmm_start_price(-3000, -3002, 1e9, 1e9 * avg).unwrap();
        assert_eq!(step, 25);
        assert!((start / p(-3000) - 1.0).abs() < 1e-12);
        // bins near 0 fit several steps: no answer rather than a guess
        assert!(dlmm_start_price(1, 0, 1e9, 1e9 * 1.0001).is_none());
    }
}
