//! Builds a `TxView` from a Yellowstone gRPC transaction update.

use crate::logs::parse_logs;
use crate::pubkey::Pubkey;
use crate::tree::flatten_parts;
use crate::view::*;
use yellowstone_grpc_proto::prelude::{CompiledInstruction, InnerInstruction, SubscribeUpdateTransactionInfo, TokenBalance};

#[derive(Debug, thiserror::Error)]
pub enum ProtoError {
    #[error("update has no {0}")]
    Missing(&'static str),
    #[error("bad pubkey in {0}")]
    Pubkey(&'static str),
}

fn key(b: &[u8], f: &'static str) -> Result<Pubkey, ProtoError> {
    Pubkey::from_slice(b).ok_or(ProtoError::Pubkey(f))
}

fn top(ix: &CompiledInstruction) -> Instr {
    Instr { program_idx: ix.program_id_index as u8, accounts: ix.accounts.clone(), data: ix.data.clone(), stack_height: Some(1) }
}

fn inner_ix(ix: &InnerInstruction) -> Instr {
    Instr { program_idx: ix.program_id_index as u8, accounts: ix.accounts.clone(), data: ix.data.clone(), stack_height: ix.stack_height }
}

fn token_bal(t: &TokenBalance) -> Option<TokenBal> {
    let ui = t.ui_token_amount.as_ref()?;
    let program = match t.program_id.as_str() {
        crate::programs::SPL_TOKEN => TokenProgram::Spl,
        crate::programs::TOKEN_2022 => TokenProgram::Token2022,
        _ => TokenProgram::Unknown,
    };
    Some(TokenBal {
        idx: t.account_index as u8,
        mint: t.mint.parse().ok()?,
        owner: t.owner.parse().ok(),
        program,
        amount: ui.amount.parse().ok()?,
        decimals: ui.decimals as u8,
    })
}

pub fn from_proto(info: &SubscribeUpdateTransactionInfo, slot: u64) -> Result<TxView, ProtoError> {
    let tx = info.transaction.as_ref().ok_or(ProtoError::Missing("transaction"))?;
    let msg = tx.message.as_ref().ok_or(ProtoError::Missing("message"))?;
    let meta = info.meta.as_ref().ok_or(ProtoError::Missing("meta"))?;
    let h = msg.header.as_ref().ok_or(ProtoError::Missing("header"))?;

    let version = match (msg.versioned, msg.config.is_some()) {
        (false, _) => TxVersion::Legacy,
        (true, true) => TxVersion::V1,
        (true, false) => TxVersion::V0,
    };
    let mut keys = msg.account_keys.iter().map(|k| key(k, "account_keys")).collect::<Result<Vec<_>, _>>()?;
    let n_static = keys.len() as u16;
    for k in &meta.loaded_writable_addresses {
        keys.push(key(k, "loaded_writable_addresses")?);
    }
    let n_loaded_writable = meta.loaded_writable_addresses.len() as u16;
    for k in &meta.loaded_readonly_addresses {
        keys.push(key(k, "loaded_readonly_addresses")?);
    }

    let instructions: Vec<Instr> = msg.instructions.iter().map(top).collect();
    let inner: Vec<InnerGroup> = meta
        .inner_instructions
        .iter()
        .map(|g| InnerGroup { index: g.index as u8, instructions: g.instructions.iter().map(inner_ix).collect() })
        .collect();
    let sol = meta
        .pre_balances
        .iter()
        .zip(meta.post_balances.iter())
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, (a, b))| SolChange { idx: i as u8, pre: *a, post: *b })
        .collect();

    let invs = flatten_parts(&instructions, &inner);
    let parsed = parse_logs(&meta.log_messages, &invs, &keys);

    Ok(TxView {
        signature: info.signature.clone(),
        slot,
        tx_index: Some(info.index as u32),
        block_time: None,
        version,
        header: Header {
            num_required_signatures: h.num_required_signatures as u8,
            num_readonly_signed: h.num_readonly_signed_accounts as u8,
            num_readonly_unsigned: h.num_readonly_unsigned_accounts as u8,
        },
        keys,
        n_static,
        n_loaded_writable,
        config: msg.config.as_ref().map(|c| TxConfig { priority_fee: c.priority_fee, compute_unit_limit: c.compute_unit_limit }),
        failed: meta.err.as_ref().is_some_and(|e| !e.err.is_empty()),
        fee: meta.fee,
        cu_consumed: meta.compute_units_consumed,
        sol,
        pre_tokens: meta.pre_token_balances.iter().filter_map(token_bal).collect(),
        post_tokens: meta.post_token_balances.iter().filter_map(token_bal).collect(),
        logs: parsed.events,
        logs_truncated: parsed.truncated,
        instructions,
        inner,
    })
}
