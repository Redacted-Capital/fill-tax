//! Generic swap legs.
//!
//! A leg is one program invocation whose direct-child token movements show a pool taking one
//! asset in and paying another out. The pool is recognised by identity: the owner of the
//! vault token accounts (or, for native SOL, the account itself). This works for every DEX,
//! prop AMMs included, without knowing its account layout. Known DEXes then get a better pool
//! account and, for constant-product pools, the price before the swap from vault balances.

use crate::movements::{Asset, Movement, Replay, TokenAcct};
use crate::programs::{Curve, Registry};
use crate::pubkey::Pubkey;
use crate::tree::Invocation;
use crate::view::TxView;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriceSource {
    None,
    /// Constant-product pool: vault balances just before the swap.
    VaultReserves,
    /// The pool's own swap event gives the state before the swap (Whirlpool sqrt price, CPMM
    /// and AMM v4 reserves, DLMM start bin, Pump.fun virtual reserves).
    Event,
    /// Derived from the event's state after the swap and the swap's amounts (CLMM and its
    /// forks; DAMM v2). Exact unless a CLMM swap crossed an initialised tick.
    EventBacksolved,
}

impl PriceSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::VaultReserves => "vault_reserves",
            Self::Event => "event",
            Self::EventBacksolved => "event_backsolved",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Leg {
    pub ord: u16,
    pub top: u16,
    pub depth: u32,
    pub program: Pubkey,
    pub caller: Option<Pubkey>,
    pub dex: &'static str,
    pub pool: Pubkey,
    /// True when `pool` is only the vault owner (a program-wide authority), not the pool account.
    pub pool_is_authority: bool,
    pub user: Option<Pubkey>,
    pub mint_in: Pubkey,
    pub mint_out: Pubkey,
    /// Amount the pool received.
    pub amount_in: u64,
    /// Amount the user side paid in `mint_in` under this invocation, fees to third parties included.
    pub amount_in_total: u64,
    /// What the recipient got from the pool.
    pub amount_out: u64,
    /// Out-asset the pool paid to third parties in the same swap (protocol, creator or LP
    /// fees taken from the output), on top of `amount_out`.
    pub fee_out: u64,
    pub decimals_in: u8,
    pub decimals_out: u8,
    pub vault_in: Pubkey,
    pub vault_out: Pubkey,
    pub vault_in_before: Option<u64>,
    pub vault_out_before: Option<u64>,
    /// Pool price before the swap, as units of `mint_out` per unit of `mint_in` (UI units).
    pub price_before: Option<f64>,
    /// Pool price just after the swap, same units.
    pub price_after: Option<f64>,
    pub price_source: PriceSource,
    /// The SOL side was read from a lamport change, not a transfer (Pump.fun sells).
    pub implicit_sol: bool,
}

/// The largest fee a constant-product pool we price from its vaults charges, with room to spare.
const MAX_CP_FEE: f64 = 0.05;

/// Whether a fill price (out per in) fits a constant-product swap between `before` and `after`.
pub fn vault_ratio_fits(before: f64, after: f64, fill: f64, smaller_amount: u64) -> bool {
    let tol = 1e-6 + 2.0 / smaller_amount.max(1) as f64;
    fill <= before * (1.0 + tol) && fill >= after * (1.0 - MAX_CP_FEE - tol)
}

fn asset_mint(a: Asset, wsol: Pubkey) -> Pubkey {
    match a {
        Asset::Token(m) => m,
        Asset::Sol => wsol,
    }
}

pub fn detect(view: &TxView, invs: &[Invocation<'_>], moves: &[Movement], rep: &Replay, tokens: &HashMap<u8, TokenAcct>) -> Vec<Leg> {
    let reg = Registry::get();
    let signers: HashSet<Pubkey> = view.keys.iter().take(view.header.num_required_signatures as usize).copied().collect();
    let program_keys: HashSet<u8> = invs.iter().map(|i| i.program_idx).collect();
    let key = |i: u8| view.key(i).copied();
    // identity of an account in a movement: vault owner for token accounts, the account for SOL
    let ident = |acct: Option<u8>, asset: Asset| -> Option<Pubkey> {
        let a = acct?;
        match asset {
            Asset::Sol => key(a),
            Asset::Token(_) => tokens.get(&a).and_then(|t| t.owner),
        }
    };
    let decimals = |acct: u8, asset: Asset| -> u8 {
        match asset {
            Asset::Sol => 9,
            Asset::Token(_) => tokens.get(&acct).map(|t| t.decimals).unwrap_or(0),
        }
    };

    // movements grouped by the invocation that made them
    let mut by_parent: HashMap<u16, Vec<usize>> = HashMap::new();
    for (i, m) in moves.iter().enumerate() {
        if let Some(p) = m.parent {
            by_parent.entry(p).or_default().push(i);
        }
    }

    // Which programs move funds in or out of each identity. A pool's vaults are only moved by
    // its own DEX program; the user side (a wallet, a router's or bot's PDA) is also touched by
    // the caller, so an identity moved by two or more programs is never treated as a pool.
    // This stops every routed swap from also appearing as a mirrored leg.
    let mover = |m: &Movement| -> Option<Pubkey> {
        match m.parent {
            Some(p) => invs.get(p as usize).and_then(|i| key(i.program_idx)),
            None => invs.get(m.ord as usize).and_then(|i| key(i.program_idx)),
        }
    };
    let mut ident_programs: HashMap<Pubkey, HashSet<Pubkey>> = HashMap::new();
    for m in moves {
        let Some(prog) = mover(m) else { continue };
        for x in [ident(m.from, m.asset), ident(m.to, m.asset)].into_iter().flatten() {
            ident_programs.entry(x).or_default().insert(prog);
        }
    }
    let user_side: HashSet<Pubkey> =
        ident_programs.iter().filter(|(_, ps)| ps.len() >= 2).map(|(x, _)| *x).chain(signers.iter().copied()).collect();

    let mut legs = Vec::new();
    for inv in invs {
        let Some(program) = key(inv.program_idx) else { continue };
        if reg.is_plumbing(&program) {
            continue;
        }
        let Some(children) = by_parent.get(&inv.ord) else { continue };

        // candidate pools: identities that both receive and pay out under this invocation
        let mut ins: HashMap<Pubkey, Vec<usize>> = HashMap::new();
        let mut outs: HashMap<Pubkey, Vec<usize>> = HashMap::new();
        for &i in children {
            let m = &moves[i];
            if let Some(x) = ident(m.to, m.asset) {
                ins.entry(x).or_default().push(i);
            }
            if let Some(x) = ident(m.from, m.asset) {
                outs.entry(x).or_default().push(i);
            }
        }
        let dex = reg.dex(&program);
        let mut pools: Vec<Pubkey> = ins.keys().filter(|x| outs.contains_key(*x) || dex.is_some()).copied().collect();
        pools.sort_by_key(|x| ins[x].first().copied());

        // Split vaults: some venues pay out of a vault with a different owner than the one
        // that receives. If no single identity both receives and pays, but the user side pays
        // exactly one asset to one outside identity and receives exactly one other asset from
        // a different outside identity, treat that pair as one pool.
        let mut split = false;
        if pools.iter().all(|x| user_side.contains(x)) && reg.aggregator(&program).is_none() {
            let outside = |a: Option<u8>, asset: Asset| ident(a, asset).is_some_and(|x| !user_side.contains(&x));
            let inside = |a: Option<u8>, asset: Asset| ident(a, asset).is_some_and(|x| user_side.contains(&x));
            let pays: Vec<usize> = children
                .iter()
                .copied()
                .filter(|&i| inside(moves[i].from, moves[i].asset) && outside(moves[i].to, moves[i].asset))
                .collect();
            let gets: Vec<usize> = children
                .iter()
                .copied()
                .filter(|&i| outside(moves[i].from, moves[i].asset) && inside(moves[i].to, moves[i].asset))
                .collect();
            let one = |v: &[usize], f: &dyn Fn(usize) -> Option<(Asset, Pubkey)>| -> Option<(Asset, Pubkey)> {
                let set: HashSet<(Asset, Pubkey)> = v.iter().filter_map(|&i| f(i)).collect();
                if set.len() == 1 { set.into_iter().next() } else { None }
            };
            let paid = one(&pays, &|i| ident(moves[i].to, moves[i].asset).map(|x| (moves[i].asset, x)));
            let got = one(&gets, &|i| ident(moves[i].from, moves[i].asset).map(|x| (moves[i].asset, x)));
            if let (Some((a_in, x_in)), Some((a_out, x_out))) = (paid, got)
                && a_in != a_out
                && x_in != x_out
            {
                outs.entry(x_in).or_default().extend(gets.iter().copied());
                pools = vec![x_in];
                split = true;
            }
        }

        for x in pools {
            if user_side.contains(&x) {
                continue;
            }
            // largest inbound movement defines mint_in; outbound in a different asset defines mint_out
            let Some(&in_i) = ins[&x].iter().max_by_key(|&&i| moves[i].amount) else { continue };
            let m_in = moves[in_i];
            let out_i =
                outs.get(&x).and_then(|v| v.iter().filter(|&&i| moves[i].asset != m_in.asset).max_by_key(|&&i| moves[i].amount).copied());

            let wsol = reg.wsol;
            let mint_in = asset_mint(m_in.asset, wsol);
            let (amount_in, amount_in_total) = {
                // what the pool actually received (after any Token-2022 transfer fee)
                let to_pool: u64 = ins[&x].iter().filter(|&&i| moves[i].asset == m_in.asset).map(|&i| moves[i].amount - moves[i].fee).sum();
                let total: u64 = children
                    .iter()
                    .filter(|&&i| moves[i].asset == m_in.asset && moves[i].from == m_in.from && m_in.from.is_some())
                    .map(|&i| moves[i].amount)
                    .sum();
                (to_pool, total.max(to_pool))
            };
            let vault_in_idx = m_in.to.unwrap_or(0);

            let mut fee_out = 0u64;
            let (mint_out, amount_out, vault_out_idx, user_dst, decimals_out, implicit_sol, vault_out_before) = match out_i {
                Some(oi) => {
                    // the largest payout names the recipient; other payouts in that asset are fees
                    let m = moves[oi];
                    let recipient = ident(m.to, m.asset);
                    let (mut amt, mut fee) = (0u64, 0u64);
                    for &i in outs[&x].iter().filter(|&&i| moves[i].asset == m.asset) {
                        if ident(moves[i].to, moves[i].asset) == recipient {
                            amt += moves[i].amount;
                        } else {
                            fee += moves[i].amount;
                        }
                    }
                    fee_out = fee;
                    let vb = rep.before[oi].0;
                    (asset_mint(m.asset, wsol), amt, m.from.unwrap_or(0), m.to, decimals(m.from.unwrap_or(0), m.asset), false, vb)
                }
                None => {
                    // Only for known DEXes: a token-in with no transfer out, where the pool account
                    // lost lamports (Pump.fun sells pay SOL by debiting the curve directly).
                    if dex.is_none() || m_in.asset == Asset::Sol {
                        continue;
                    }
                    let Some(pool_idx) = view.keys.iter().position(|k| *k == x).map(|p| p as u8) else { continue };
                    let Some(c) = view.sol_change(pool_idx) else { continue };
                    if c.post >= c.pre {
                        continue;
                    }
                    let explicit_out: u64 =
                        moves.iter().filter(|m| m.asset == Asset::Sol && m.from == Some(pool_idx)).map(|m| m.amount).sum();
                    // The program also pays its fees straight out of the pool's lamports: count
                    // lamports gained by accounts passed to this instruction that got no explicit
                    // SOL transfer and aren't signers, token accounts or the pool, and take them
                    // off the user's amount.
                    let implicit_fees: u64 = view
                        .sol
                        .iter()
                        .filter(|s| {
                            s.post > s.pre
                                && s.idx != pool_idx
                                && inv.accounts.contains(&s.idx)
                                && !view.is_signer(s.idx)
                                && !tokens.contains_key(&s.idx)
                                && !moves.iter().any(|m| m.asset == Asset::Sol && m.to == Some(s.idx))
                        })
                        .map(|s| s.post - s.pre)
                        .sum();
                    let amt = (c.pre - c.post).saturating_sub(explicit_out).saturating_sub(implicit_fees);
                    if amt == 0 {
                        continue;
                    }
                    (wsol, amt, pool_idx, Some(0u8), 9, true, Some(c.pre))
                }
            };
            if mint_in == mint_out {
                continue;
            }
            let decimals_in = decimals(vault_in_idx, m_in.asset);
            let vault_in_before = if m_in.asset == Asset::Sol { view.sol_change(vault_in_idx).map(|c| c.pre) } else { rep.before[in_i].1 };

            // pool account
            let writable_x = inv.accounts.iter().any(|&a| key(a) == Some(x) && view.is_writable(a));
            let first_writable = inv.accounts.iter().copied().find(|&a| {
                view.is_writable(a)
                    && !view.is_signer(a)
                    && !tokens.contains_key(&a)
                    && !program_keys.contains(&a)
                    && key(a) != Some(x)
                    && key(a).is_some_and(|k| !user_side.contains(&k))
            });
            let fixed = dex.and_then(|d| d.pool_index).and_then(|i| inv.accounts.get(i as usize)).and_then(|&a| key(a));
            let (pool, pool_is_authority) = match dex.and_then(|d| d.vault_owner_is_pool) {
                _ if fixed.is_some() => (fixed.unwrap(), false),
                _ if split => match first_writable.and_then(key) {
                    Some(p) => (p, false),
                    None => (x, true),
                },
                Some(true) => (x, false),
                Some(false) => match first_writable.and_then(key) {
                    Some(p) => (p, false),
                    None => (x, true),
                },
                None if writable_x => (x, false),
                None => match first_writable.and_then(key) {
                    Some(p) => (p, false),
                    None => (x, true),
                },
            };

            let mut price_source = match dex.map(|d| d.curve) {
                Some(Curve::ConstantProduct) if !implicit_sol => PriceSource::VaultReserves,
                _ => PriceSource::None,
            };
            let ratio = |vi: u64, vo: u64| {
                let vi = vi as f64 / 10f64.powi(i32::from(decimals_in));
                let vo = vo as f64 / 10f64.powi(i32::from(decimals_out));
                (vi > 0.0).then(|| vo / vi)
            };
            let (price_before, price_after) = match (price_source, vault_in_before, vault_out_before) {
                (PriceSource::VaultReserves, Some(vi), Some(vo)) => {
                    let (b, a) = (ratio(vi, vo), ratio(vi + amount_in, vo.saturating_sub(amount_out + fee_out)));
                    // On a constant-product curve the fill lies between the prices before and
                    // after, less the fee. Where it doesn't, the vault balances aren't the
                    // curve's reserves (some pools hold more than they trade on), so the
                    // ratio would be a wrong price: leave it unknown.
                    let fill = ratio(amount_in, amount_out + fee_out);
                    match (b, a, fill) {
                        (Some(b), Some(a), Some(f)) if vault_ratio_fits(b, a, f, amount_in.min(amount_out)) => (Some(b), Some(a)),
                        _ => (None, None),
                    }
                }
                _ => (None, None),
            };
            if price_before.is_none() {
                price_source = PriceSource::None;
            }
            let user = m_in
                .from
                .and_then(|a| tokens.get(&a).and_then(|t| t.owner))
                .or_else(|| m_in.authority.and_then(key))
                .or_else(|| user_dst.and_then(|a| tokens.get(&a).and_then(|t| t.owner)));

            legs.push(Leg {
                ord: inv.ord,
                top: inv.top,
                depth: inv.depth,
                program,
                caller: inv.parent.and_then(|p| invs.get(p as usize)).and_then(|p| key(p.program_idx)),
                dex: dex.map(|d| d.id).unwrap_or("unknown"),
                pool,
                pool_is_authority,
                user,
                mint_in,
                mint_out,
                amount_in,
                amount_in_total,
                amount_out,
                fee_out,
                decimals_in,
                decimals_out,
                vault_in: key(vault_in_idx).unwrap_or_default(),
                vault_out: key(vault_out_idx).unwrap_or_default(),
                vault_in_before,
                vault_out_before,
                price_before,
                price_after,
                price_source,
                implicit_sol,
            });
        }
    }
    legs.sort_by_key(|l| l.ord);
    legs
}
