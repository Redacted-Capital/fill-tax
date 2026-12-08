//! Token and SOL movements: every SPL Token / Token-2022 transfer, mint and burn, and every
//! System Program transfer, tagged with the invocation that made it.

use crate::programs::Registry;
use crate::pubkey::Pubkey;
use crate::tree::Invocation;
use crate::view::{TokenProgram, TxView};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Asset {
    Token(Pubkey),
    /// Native SOL moved by the System Program (or implied by a lamport change).
    Sol,
}

#[derive(Clone, Copy, Debug)]
pub struct Movement {
    /// Ordinal of the token/system instruction itself.
    pub ord: u16,
    /// Ordinal of the program that invoked it (None for a top-level transfer).
    pub parent: Option<u16>,
    pub asset: Asset,
    pub from: Option<u8>,
    pub to: Option<u8>,
    pub authority: Option<u8>,
    pub amount: u64,
    /// Token-2022 transfer fee withheld at the destination.
    pub fee: u64,
}

/// Per token account: mint, owner, decimals, pre and post amounts.
#[derive(Clone, Copy, Debug, Default)]
pub struct TokenAcct {
    pub mint: Option<Pubkey>,
    pub owner: Option<Pubkey>,
    pub token_2022: bool,
    pub decimals: u8,
    pub pre: Option<u64>,
    pub post: Option<u64>,
}

pub fn token_accounts(view: &TxView) -> HashMap<u8, TokenAcct> {
    let mut m: HashMap<u8, TokenAcct> = HashMap::new();
    for t in &view.pre_tokens {
        let e = m.entry(t.idx).or_default();
        e.mint = Some(t.mint);
        e.owner = e.owner.or(t.owner);
        e.token_2022 |= t.program == TokenProgram::Token2022;
        e.decimals = t.decimals;
        e.pre = Some(t.amount);
    }
    for t in &view.post_tokens {
        let e = m.entry(t.idx).or_default();
        e.mint = Some(t.mint);
        e.owner = t.owner.or(e.owner);
        e.token_2022 |= t.program == TokenProgram::Token2022;
        e.decimals = t.decimals;
        e.post = Some(t.amount);
    }
    m
}

pub(crate) fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    d.get(at..at + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()))
}

fn acc(inv: &Invocation<'_>, i: usize) -> Option<u8> {
    inv.accounts.get(i).copied()
}

/// p-token's batch instruction, which packs several token instructions into one.
const BATCH: u8 = 255;

type TokenIx = (Option<u8>, Option<u8>, Option<u8>, Option<u8>, u64, u64);

/// One token instruction as (from, to, authority, mint account, amount, fee), if it moves tokens.
fn token_ix(accounts: &[u8], d: &[u8]) -> Option<TokenIx> {
    let a = |i: usize| accounts.get(i).copied();
    match *d.first()? {
        3 => u64_at(d, 1).map(|x| (a(0), a(1), a(2), None, x, 0)),
        12 => u64_at(d, 1).map(|x| (a(0), a(2), a(3), a(1), x, 0)),
        7 | 14 => u64_at(d, 1).map(|x| (None, a(1), a(2), a(0), x, 0)),
        8 | 15 => u64_at(d, 1).map(|x| (a(0), None, a(2), a(1), x, 0)),
        26 if d.get(1) == Some(&1) => u64_at(d, 2).map(|x| (a(0), a(2), a(3), a(1), x, u64_at(d, 11).unwrap_or(0))),
        _ => None,
    }
}

pub fn extract(view: &TxView, invs: &[Invocation<'_>], tokens: &HashMap<u8, TokenAcct>) -> Vec<Movement> {
    let reg = Registry::get();
    let mut out = Vec::new();
    let mint_of = |a: Option<u8>| a.and_then(|i| tokens.get(&i)).and_then(|t| t.mint);
    for inv in invs {
        let Some(program) = view.key(inv.program_idx) else { continue };
        let d = inv.data;
        if reg.is_token_program(program) {
            let mut subs = Vec::new();
            if d.first() == Some(&BATCH) {
                // p-token `Batch`: [255, (n_accounts u8, data_len u8, data)*], accounts back to back
                let (mut p, mut a) = (1usize, 0usize);
                while p + 2 <= d.len() {
                    let (na, dl) = (d[p] as usize, d[p + 1] as usize);
                    let (Some(sd), Some(sa)) = (d.get(p + 2..p + 2 + dl), inv.accounts.get(a..a + na)) else { break };
                    subs.push((sa, sd));
                    p += 2 + dl;
                    a += na;
                }
            } else {
                subs.push((inv.accounts, d));
            }
            for (accounts, data) in subs {
                let Some((from, to, authority, mint_acc, amount, fee)) = token_ix(accounts, data) else { continue };
                let mint = mint_acc.and_then(|i| view.key(i).copied()).or_else(|| mint_of(from)).or_else(|| mint_of(to));
                let Some(mint) = mint else { continue };
                out.push(Movement { ord: inv.ord, parent: inv.parent, asset: Asset::Token(mint), from, to, authority, amount, fee });
            }
        } else if *program == reg.system {
            let tag = d.get(0..4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
            let parsed = match tag {
                Some(2) => u64_at(d, 4).map(|l| (acc(inv, 0), acc(inv, 1), l)),
                Some(11) => u64_at(d, 4).map(|l| (acc(inv, 0), acc(inv, 2), l)),
                _ => None,
            };
            if let Some((from, to, amount)) = parsed {
                out.push(Movement { ord: inv.ord, parent: inv.parent, asset: Asset::Sol, from, to, authority: from, amount, fee: 0 });
            }
        }
    }
    out
}

/// Token-2022 mints with a transfer fee withhold part of every transfer at the destination,
/// even on a plain `TransferChecked`, and the fee rate lives in the mint account, which we
/// don't have. Recover it from the balances: where a Token-2022 account ends lower than the
/// replay says, the difference was withheld from its incoming transfers (latest first).
pub fn infer_transfer_fees(moves: &mut [Movement], tokens: &HashMap<u8, TokenAcct>) {
    let mut bal: HashMap<u8, i128> = HashMap::new();
    for m in moves.iter() {
        if let Asset::Token(_) = m.asset {
            if let Some(f) = m.from {
                *bal.entry(f).or_insert_with(|| tokens.get(&f).and_then(|t| t.pre).unwrap_or(0).into()) -= i128::from(m.amount);
            }
            if let Some(t) = m.to {
                *bal.entry(t).or_insert_with(|| tokens.get(&t).and_then(|x| x.pre).unwrap_or(0).into()) += i128::from(m.amount - m.fee);
            }
        }
    }
    for (idx, replayed) in bal {
        let Some(t) = tokens.get(&idx) else { continue };
        let Some(post) = t.post else { continue };
        let mut excess = replayed - i128::from(post);
        if !t.token_2022 || excess <= 0 {
            continue;
        }
        for m in moves.iter_mut().rev() {
            if excess <= 0 {
                break;
            }
            if m.to == Some(idx) && matches!(m.asset, Asset::Token(_)) {
                let room = i128::from(m.amount - m.fee);
                // a transfer fee is at most half the amount; anything more is not a fee
                let take = excess.min(room).min(i128::from(m.amount / 2));
                m.fee += take as u64;
                excess -= take;
            }
        }
    }
}

/// Token account balances just before each movement, replayed from pre-balances in order.
pub struct Replay {
    /// For movement i: (from balance before, to balance before).
    pub before: Vec<(Option<u64>, Option<u64>)>,
}

pub fn replay(moves: &[Movement], tokens: &HashMap<u8, TokenAcct>) -> Replay {
    let mut bal: HashMap<u8, u64> = HashMap::new();
    let mut before = Vec::with_capacity(moves.len());
    for m in moves {
        if let Asset::Token(_) = m.asset {
            let cur = |bal: &HashMap<u8, u64>, a: Option<u8>| {
                a.map(|i| bal.get(&i).copied().unwrap_or_else(|| tokens.get(&i).and_then(|t| t.pre).unwrap_or(0)))
            };
            let fb = cur(&bal, m.from);
            let tb = cur(&bal, m.to);
            before.push((fb, tb));
            if let (Some(i), Some(b)) = (m.from, fb) {
                bal.insert(i, b.saturating_sub(m.amount));
            }
            if let (Some(i), Some(b)) = (m.to, tb) {
                bal.insert(i, b.saturating_add(m.amount.saturating_sub(m.fee)));
            }
        } else {
            before.push((None, None));
        }
    }
    Replay { before }
}
