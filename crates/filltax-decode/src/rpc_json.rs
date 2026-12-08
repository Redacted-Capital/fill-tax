//! Builds a `TxView` from Solana JSON-RPC output (`getTransaction` or one entry of
//! `getBlock`), requested with `"encoding":"json"` and `"maxSupportedTransactionVersion":1`.

use crate::logs::parse_logs;
use crate::pubkey::Pubkey;
use crate::tree::flatten_parts;
use crate::view::*;
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum RpcJsonError {
    #[error("missing or malformed field: {0}")]
    Field(&'static str),
    #[error("bad pubkey in {0}")]
    Pubkey(&'static str),
}

type R<T> = Result<T, RpcJsonError>;

fn arr<'a>(v: &'a Value, f: &'static str) -> R<&'a Vec<Value>> {
    v.get(f).and_then(Value::as_array).ok_or(RpcJsonError::Field(f))
}

fn u64f(v: &Value, f: &'static str) -> R<u64> {
    v.get(f).and_then(Value::as_u64).ok_or(RpcJsonError::Field(f))
}

fn keys_of(v: &Value, f: &'static str) -> R<Vec<Pubkey>> {
    match v.get(f) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) => a.iter().map(|k| k.as_str().and_then(|s| s.parse().ok()).ok_or(RpcJsonError::Pubkey(f))).collect(),
        _ => Err(RpcJsonError::Field(f)),
    }
}

fn instr(v: &Value) -> R<Instr> {
    let program_idx = u64f(v, "programIdIndex")? as u8;
    let accounts =
        arr(v, "accounts")?.iter().map(|a| a.as_u64().map(|x| x as u8).ok_or(RpcJsonError::Field("accounts"))).collect::<R<Vec<u8>>>()?;
    let data_s = v.get("data").and_then(Value::as_str).ok_or(RpcJsonError::Field("data"))?;
    let data = bs58::decode(data_s).into_vec().map_err(|_| RpcJsonError::Field("data"))?;
    let stack_height = v.get("stackHeight").and_then(Value::as_u64).map(|h| h as u32);
    Ok(Instr { program_idx, accounts, data, stack_height })
}

fn token_bals(meta: &Value, f: &'static str) -> R<Vec<TokenBal>> {
    let spl: Pubkey = crate::programs::SPL_TOKEN.parse().unwrap();
    let t22: Pubkey = crate::programs::TOKEN_2022.parse().unwrap();
    let Some(list) = meta.get(f).and_then(Value::as_array) else { return Ok(Vec::new()) };
    list.iter()
        .map(|t| {
            let idx = u64f(t, "accountIndex")? as u8;
            let mint = t.get("mint").and_then(Value::as_str).and_then(|s| s.parse().ok()).ok_or(RpcJsonError::Pubkey("mint"))?;
            let owner = t.get("owner").and_then(Value::as_str).and_then(|s| s.parse().ok());
            let program = match t.get("programId").and_then(Value::as_str).and_then(|s| s.parse::<Pubkey>().ok()) {
                Some(p) if p == spl => TokenProgram::Spl,
                Some(p) if p == t22 => TokenProgram::Token2022,
                _ => TokenProgram::Unknown,
            };
            let ui = t.get("uiTokenAmount").ok_or(RpcJsonError::Field("uiTokenAmount"))?;
            let amount = ui.get("amount").and_then(Value::as_str).and_then(|s| s.parse().ok()).ok_or(RpcJsonError::Field("amount"))?;
            let decimals = u64f(ui, "decimals")? as u8;
            Ok(TokenBal { idx, mint, owner, program, amount, decimals })
        })
        .collect()
}

/// `tx` is the object holding `transaction`, `meta` and (for getTransaction) `slot`,
/// `blockTime`, `version`. For getBlock entries pass the block's slot and time.
pub fn from_rpc_json(tx: &Value, slot: Option<u64>, block_time: Option<i64>, tx_index: Option<u32>) -> R<TxView> {
    let t = tx.get("transaction").ok_or(RpcJsonError::Field("transaction"))?;
    let meta = tx.get("meta").ok_or(RpcJsonError::Field("meta"))?;
    let msg = t.get("message").ok_or(RpcJsonError::Field("message"))?;

    let version = match tx.get("version") {
        Some(Value::Number(n)) if n.as_u64() == Some(0) => TxVersion::V0,
        Some(Value::Number(n)) if n.as_u64() == Some(1) => TxVersion::V1,
        _ => TxVersion::Legacy,
    };
    let sig_s = arr(t, "signatures")?.first().and_then(Value::as_str).ok_or(RpcJsonError::Field("signatures"))?;
    let signature = bs58::decode(sig_s).into_vec().map_err(|_| RpcJsonError::Field("signatures"))?;
    let h = msg.get("header").ok_or(RpcJsonError::Field("header"))?;
    let header = Header {
        num_required_signatures: u64f(h, "numRequiredSignatures")? as u8,
        num_readonly_signed: u64f(h, "numReadonlySignedAccounts")? as u8,
        num_readonly_unsigned: u64f(h, "numReadonlyUnsignedAccounts")? as u8,
    };
    let mut keys = keys_of(msg, "accountKeys")?;
    let n_static = keys.len() as u16;
    let loaded = meta.get("loadedAddresses").cloned().unwrap_or(Value::Null);
    let lw = keys_of(&loaded, "writable")?;
    let lr = keys_of(&loaded, "readonly")?;
    let n_loaded_writable = lw.len() as u16;
    keys.extend(lw);
    keys.extend(lr);

    let config = msg.get("transactionConfig").filter(|c| c.is_object()).map(|c| TxConfig {
        priority_fee: c.get("priorityFee").and_then(Value::as_u64),
        compute_unit_limit: c.get("computeUnitLimit").and_then(Value::as_u64).map(|x| x as u32),
    });
    let config = if version == TxVersion::V1 { config.or(Some(TxConfig::default())) } else { None };

    let instructions = arr(msg, "instructions")?.iter().map(instr).collect::<R<Vec<_>>>()?;
    let inner = match meta.get("innerInstructions").and_then(Value::as_array) {
        Some(groups) => groups
            .iter()
            .map(|g| {
                Ok(InnerGroup {
                    index: u64f(g, "index")? as u8,
                    instructions: arr(g, "instructions")?.iter().map(instr).collect::<R<Vec<_>>>()?,
                })
            })
            .collect::<R<Vec<_>>>()?,
        None => Vec::new(),
    };

    let pre = arr(meta, "preBalances")?;
    let post = arr(meta, "postBalances")?;
    let sol = pre
        .iter()
        .zip(post.iter())
        .enumerate()
        .filter_map(|(i, (a, b))| {
            let (a, b) = (a.as_u64()?, b.as_u64()?);
            (a != b).then_some(SolChange { idx: i as u8, pre: a, post: b })
        })
        .collect();

    let raw_logs: Vec<String> = meta
        .get("logMessages")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|l| l.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    let invs = flatten_parts(&instructions, &inner);
    let parsed = parse_logs(&raw_logs, &invs, &keys);

    Ok(TxView {
        signature,
        slot: slot.or_else(|| tx.get("slot").and_then(Value::as_u64)).unwrap_or(0),
        tx_index,
        block_time: block_time.or_else(|| tx.get("blockTime").and_then(Value::as_i64)),
        version,
        header,
        keys,
        n_static,
        n_loaded_writable,
        config,
        failed: !meta.get("err").is_none_or(Value::is_null),
        fee: u64f(meta, "fee")?,
        cu_consumed: meta.get("computeUnitsConsumed").and_then(Value::as_u64),
        sol,
        pre_tokens: token_bals(meta, "preTokenBalances")?,
        post_tokens: token_bals(meta, "postTokenBalances")?,
        logs: parsed.events,
        logs_truncated: parsed.truncated,
        instructions,
        inner,
    })
}
