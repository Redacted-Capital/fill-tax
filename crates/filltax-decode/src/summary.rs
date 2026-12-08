//! Per-transaction facts: who traded, their net balance changes, fees, tips and route.

use crate::landing::tip_book;
use crate::legs::Leg;
use crate::movements::{Asset, Movement, TokenAcct, u64_at};
use crate::programs::Registry;
use crate::pubkey::Pubkey;
use crate::tree::Invocation;
use crate::view::TxView;
use std::collections::{BTreeMap, HashMap};

pub const BASE_FEE_PER_SIGNATURE: u64 = 5000;

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub fee_payer: Pubkey,
    /// The signer whose token balances changed (usually the fee payer).
    pub trader: Pubkey,
    pub signatures: u32,
    pub fee: u64,
    pub priority_fee: u64,
    pub cu_limit: Option<u32>,
    pub cu_price_micro: Option<u64>,
    pub cu_used: Option<u64>,
    pub tip_lamports: u64,
    pub tip_service: Option<&'static str>,
    /// SOL sent by a signer outside any swap invocation: tips and bot/router fees, known or not.
    /// Taken out of `deltas`; the known tip accounts among them make up `tip_lamports`.
    pub sol_transfers_out: Vec<(Pubkey, u64)>,
    /// Tokens paid outside any swap invocation to an account that keeps them: platform and
    /// referral fees (Jupiter's, a bot's). As (mint, recipient owner, amount). They stay in
    /// `deltas`, since the trader did pay them.
    pub platform_fees: Vec<(Pubkey, Pubkey, u64)>,
    pub top_program: Option<Pubkey>,
    /// "direct", an aggregator id, "other" (a custom program) or "none" (no legs).
    pub route: &'static str,
    /// Trader's net change per mint; native SOL is merged into wSOL with fees, tips and
    /// rent for accounts the trader opens (token accounts, a DEX's per-user account) taken out,
    /// so it shows only what was traded.
    pub deltas: Vec<(Pubkey, i128)>,
    pub sol_raw_delta: i64,
    pub rent_net: i64,
    pub arb_like: bool,
}

pub fn summarize(view: &TxView, invs: &[Invocation<'_>], moves: &[Movement], tokens: &HashMap<u8, TokenAcct>, legs: &[Leg]) -> Summary {
    let reg = Registry::get();
    let key = |i: u8| view.key(i).copied();
    let fee_payer = view.fee_payer().copied().unwrap_or_default();
    let n_sig = view.header.num_required_signatures;

    // per-owner token deltas
    let mut owner_deltas: HashMap<Pubkey, BTreeMap<Pubkey, i128>> = HashMap::new();
    for t in tokens.values() {
        let (Some(owner), Some(mint)) = (t.owner, t.mint) else { continue };
        let d = i128::from(t.post.unwrap_or(0)) - i128::from(t.pre.unwrap_or(0));
        if d != 0 {
            *owner_deltas.entry(owner).or_default().entry(mint).or_default() += d;
        }
    }
    let (trader_idx, trader) = (0..n_sig)
        .filter_map(|i| key(i).map(|k| (i, k)))
        .find(|(_, k)| owner_deltas.get(k).is_some_and(|m| m.values().any(|v| *v != 0)))
        .unwrap_or((0, fee_payer));

    // signatures incl. precompile verifications, which also pay the base fee
    let mut signatures = u32::from(n_sig);
    for inv in invs.iter().filter(|i| i.depth == 1) {
        if let Some(p) = key(inv.program_idx)
            && (p == reg.ed25519 || p == reg.secp256k1 || p == reg.secp256r1)
        {
            signatures += u32::from(inv.data.first().copied().unwrap_or(0));
        }
    }
    let priority_fee = view.fee.saturating_sub(BASE_FEE_PER_SIGNATURE * u64::from(signatures));

    // compute budget
    let mut cu_limit = view.config.and_then(|c| c.compute_unit_limit);
    let mut cu_price = None;
    for inv in invs.iter().filter(|i| i.depth == 1 && key(i.program_idx) == Some(reg.compute_budget)) {
        match inv.data.first() {
            Some(2) => {
                cu_limit = inv.data.get(1..5).map(|b| u32::from_le_bytes(b.try_into().unwrap())).or(cu_limit);
            }
            Some(3) => cu_price = inv.data.get(1..9).map(|b| u64::from_le_bytes(b.try_into().unwrap())),
            _ => {}
        }
    }
    let cu_price_micro =
        cu_price.or_else(|| cu_limit.filter(|l| *l > 0).map(|l| (u128::from(priority_fee) * 1_000_000 / u128::from(l)) as u64));

    // SOL sent by signers outside any swap invocation: landing tips and bot/router fees.
    // SOL moved inside a DEX invocation (Pump.fun's own fees, say) is trade flow and stays in.
    let leg_ords: Vec<u16> = legs.iter().map(|l| l.ord).collect();
    // token accounts include temporary wSOL accounts created and closed in this transaction,
    // which never appear in the balance lists but do appear in token movements
    let token_like: std::collections::HashSet<u8> = tokens
        .keys()
        .copied()
        .chain(moves.iter().filter(|m| matches!(m.asset, Asset::Token(_))).flat_map(|m| [m.from, m.to]).flatten())
        .collect();
    let book = tip_book();
    let mut sol_transfers_out = Vec::new();
    let mut tips: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut out_from_trader = 0u64;
    for m in moves.iter().filter(|m| m.asset == Asset::Sol) {
        let (Some(f), Some(t)) = (m.from, m.to) else { continue };
        if !view.is_signer(f) || view.is_signer(t) || token_like.contains(&t) {
            continue;
        }
        if m.parent.is_some_and(|p| leg_ords.contains(&p)) {
            continue;
        }
        let Some(to) = key(t) else { continue };
        sol_transfers_out.push((to, m.amount));
        if f == trader_idx {
            out_from_trader += m.amount;
        }
        if let Some(svc) = book.get(&to) {
            *tips.entry(svc).or_default() += m.amount;
        }
    }
    let tip_lamports = tips.values().sum();

    // Token fees: paid from the trader's account (or by an aggregator, from its own transit
    // account) outside the swap legs, to an account that doesn't pass the tokens on.
    let leg_vaults: std::collections::HashSet<Pubkey> = legs.iter().flat_map(|l| [l.vault_in, l.vault_out]).collect();
    let mut platform_fees = Vec::new();
    for m in moves {
        let (Asset::Token(mint), Some(f), Some(t)) = (m.asset, m.from, m.to) else { continue };
        if m.parent.is_some_and(|p| leg_ords.contains(&p)) {
            continue;
        }
        let owner = |i: u8| tokens.get(&i).and_then(|x| x.owner);
        let from_trader = owner(f) == Some(trader) || m.authority.and_then(key) == Some(trader);
        let by_aggregator =
            m.parent.and_then(|p| invs.get(p as usize)).and_then(|i| key(i.program_idx)).is_some_and(|p| reg.aggregator(&p).is_some());
        let Some(to_owner) = owner(t) else { continue };
        let passes_on = moves.iter().any(|n| n.from == Some(t));
        if (!from_trader && !by_aggregator) || to_owner == trader || passes_on || key(t).is_some_and(|k| leg_vaults.contains(&k)) {
            continue;
        }
        // a fee is a small share of a swap in the same mint; a whole output sent on is not
        let related = legs
            .iter()
            .filter_map(|l| match () {
                _ if l.mint_in == mint => Some(l.amount_in_total),
                _ if l.mint_out == mint => Some(l.amount_out),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        if u128::from(m.amount) * 10 > u128::from(related) {
            continue;
        }
        platform_fees.push((mint, to_owner, m.amount));
    }
    let tip_service = tips.iter().max_by_key(|(_, v)| **v).map(|(k, _)| *k);

    // trader's net deltas, SOL merged into wSOL
    let mut deltas = owner_deltas.remove(&trader).unwrap_or_default();
    let sol_raw_delta = view.sol_change(trader_idx).map(|c| c.post as i64 - c.pre as i64).unwrap_or(0);
    let mut rent_net: i64 = 0;
    for (idx, t) in tokens {
        if t.owner != Some(trader) {
            continue;
        }
        let Some(c) = view.sol_change(*idx) else { continue };
        let native = t.mint == Some(reg.wsol);
        match (t.pre, t.post) {
            (None, Some(amt)) if c.pre == 0 => rent_net += c.post as i64 - if native { amt as i64 } else { 0 },
            (Some(amt), None) if c.post == 0 => rent_net -= c.pre as i64 - if native { amt as i64 } else { 0 },
            _ => {}
        }
    }
    // rent for other accounts the trader creates and keeps (a DEX's per-user account, say):
    // a deposit like token-account rent, not a trade cost. Token accounts are counted above.
    for inv in invs.iter().filter(|i| key(i.program_idx) == Some(reg.system)) {
        let d = inv.data;
        let lamports = match d.get(0..4).map(|b| u32::from_le_bytes(b.try_into().unwrap())) {
            // CreateAccount: lamports, space, owner
            Some(0) => u64_at(d, 4),
            // CreateAccountWithSeed: base, seed (u64 length + bytes), lamports, space, owner
            Some(3) => u64_at(d, 36).and_then(|n| usize::try_from(n).ok()).and_then(|n| u64_at(d, 44usize.checked_add(n)?)),
            _ => None,
        };
        let (Some(lamports), Some(&funder), Some(&new)) = (lamports, inv.accounts.first(), inv.accounts.get(1)) else { continue };
        if funder != trader_idx || token_like.contains(&new) {
            continue;
        }
        if let Some(c) = view.sol_change(new).filter(|c| c.pre == 0) {
            rent_net += lamports.min(c.post) as i64;
        }
    }
    let fee_back = if trader == fee_payer { view.fee as i64 } else { 0 };
    let sol_trade = i128::from(sol_raw_delta + fee_back + out_from_trader as i64 + rent_net);
    if sol_trade != 0 {
        *deltas.entry(reg.wsol).or_default() += sol_trade;
    }
    let deltas: Vec<(Pubkey, i128)> = deltas.into_iter().filter(|(_, d)| *d != 0).collect();

    // route
    let (top_program, route) = match legs.first() {
        None => (None, "none"),
        Some(l) => {
            let top = invs.iter().find(|i| i.depth == 1 && i.top == l.top).and_then(|i| key(i.program_idx));
            let route = match top {
                Some(p) if reg.aggregator(&p).is_some() => reg.aggregator(&p).unwrap(),
                Some(p) if p == l.program => "direct",
                Some(_) => "other",
                None => "none",
            };
            (top, route)
        }
    };

    let touches_long_tail = legs.iter().any(|l| !reg.is_major(&l.mint_in) || !reg.is_major(&l.mint_out));
    let arb_like = legs.len() >= 2 && touches_long_tail && deltas.iter().all(|(m, d)| *d == 0 || reg.is_major(m));

    Summary {
        fee_payer,
        trader,
        signatures,
        fee: view.fee,
        priority_fee,
        cu_limit,
        cu_price_micro,
        cu_used: view.cu_consumed,
        tip_lamports,
        tip_service,
        sol_transfers_out,
        platform_fees,
        top_program,
        route,
        deltas,
        sol_raw_delta,
        rent_net,
        arb_like,
    }
}
