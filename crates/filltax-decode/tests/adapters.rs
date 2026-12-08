//! The Yellowstone adapter and the JSON-RPC adapter must build the same `TxView`.
//!
//! The live stream can't be reached from a dev machine, so each RPC fixture is rebuilt as the
//! protobuf message Yellowstone would send for it (fields per yellowstone-grpc-proto's
//! `solana-storage.proto`), then both adapters run and their views are compared.

use filltax_decode::proto::from_proto;
use filltax_decode::rpc_json::from_rpc_json;
use serde_json::Value;
use std::path::Path;
use yellowstone_grpc_proto::prelude::*;

fn b58(s: &str) -> Vec<u8> {
    bs58::decode(s).into_vec().unwrap()
}

fn u(v: &Value) -> u64 {
    v.as_u64().unwrap()
}

fn bytes_of(v: &Value) -> Vec<u8> {
    v.as_array().unwrap().iter().map(|x| u(x) as u8).collect()
}

fn keys(v: &Value) -> Vec<Vec<u8>> {
    v.as_array().map(|a| a.iter().map(|k| b58(k.as_str().unwrap())).collect()).unwrap_or_default()
}

fn token_balances(v: &Value) -> Vec<TokenBalance> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|b| {
            let ui = &b["uiTokenAmount"];
            TokenBalance {
                account_index: u(&b["accountIndex"]) as u32,
                mint: b["mint"].as_str().unwrap().to_string(),
                ui_token_amount: Some(UiTokenAmount {
                    ui_amount: ui["uiAmount"].as_f64().unwrap_or(0.0),
                    decimals: u(&ui["decimals"]) as u32,
                    amount: ui["amount"].as_str().unwrap().to_string(),
                    ui_amount_string: ui["uiAmountString"].as_str().unwrap_or("").to_string(),
                }),
                owner: b["owner"].as_str().unwrap_or("").to_string(),
                program_id: b["programId"].as_str().unwrap_or("").to_string(),
            }
        })
        .collect()
}

/// The protobuf update Yellowstone sends for this `getTransaction` result.
fn to_proto(rpc: &Value, index: u64) -> SubscribeUpdateTransactionInfo {
    let t = &rpc["transaction"];
    let msg = &t["message"];
    let meta = &rpc["meta"];
    let version = &rpc["version"];
    let versioned = version.is_number();
    let h = &msg["header"];
    let config = (version.as_u64() == Some(1)).then(|| {
        let c = &msg["transactionConfig"];
        TransactionConfig {
            priority_fee: c.get("priorityFee").and_then(Value::as_u64),
            compute_unit_limit: c.get("computeUnitLimit").and_then(Value::as_u64).map(|x| x as u32),
            loaded_accounts_data_size_limit: c.get("loadedAccountsDataSizeLimit").and_then(Value::as_u64).map(|x| x as u32),
            heap_size: c.get("heapSize").and_then(Value::as_u64).map(|x| x as u32),
        }
    });
    let instructions = msg["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|ix| CompiledInstruction {
            program_id_index: u(&ix["programIdIndex"]) as u32,
            accounts: bytes_of(&ix["accounts"]),
            data: b58(ix["data"].as_str().unwrap()),
        })
        .collect();
    let inner_instructions = meta["innerInstructions"]
        .as_array()
        .map(|groups| {
            groups
                .iter()
                .map(|g| InnerInstructions {
                    index: u(&g["index"]) as u32,
                    instructions: g["instructions"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|ix| InnerInstruction {
                            program_id_index: u(&ix["programIdIndex"]) as u32,
                            accounts: bytes_of(&ix["accounts"]),
                            data: b58(ix["data"].as_str().unwrap()),
                            stack_height: ix.get("stackHeight").and_then(Value::as_u64).map(|x| x as u32),
                        })
                        .collect(),
                })
                .collect()
        })
        .unwrap_or_default();
    let balances = |k: &str| meta[k].as_array().unwrap().iter().map(u).collect::<Vec<_>>();
    SubscribeUpdateTransactionInfo {
        signature: b58(t["signatures"][0].as_str().unwrap()),
        is_vote: false,
        transaction: Some(Transaction {
            signatures: t["signatures"].as_array().unwrap().iter().map(|s| b58(s.as_str().unwrap())).collect(),
            message: Some(Message {
                header: Some(MessageHeader {
                    num_required_signatures: u(&h["numRequiredSignatures"]) as u32,
                    num_readonly_signed_accounts: u(&h["numReadonlySignedAccounts"]) as u32,
                    num_readonly_unsigned_accounts: u(&h["numReadonlyUnsignedAccounts"]) as u32,
                }),
                account_keys: keys(&msg["accountKeys"]),
                recent_blockhash: b58(msg["recentBlockhash"].as_str().unwrap()),
                instructions,
                versioned,
                address_table_lookups: vec![],
                config,
            }),
        }),
        meta: Some(TransactionStatusMeta {
            err: (!meta["err"].is_null()).then(|| TransactionError { err: vec![1] }),
            fee: u(&meta["fee"]),
            pre_balances: balances("preBalances"),
            post_balances: balances("postBalances"),
            inner_instructions,
            inner_instructions_none: meta["innerInstructions"].is_null(),
            log_messages: meta["logMessages"]
                .as_array()
                .map(|a| a.iter().map(|l| l.as_str().unwrap().to_string()).collect())
                .unwrap_or_default(),
            log_messages_none: meta["logMessages"].is_null(),
            pre_token_balances: token_balances(&meta["preTokenBalances"]),
            post_token_balances: token_balances(&meta["postTokenBalances"]),
            rewards: vec![],
            loaded_writable_addresses: keys(&meta["loadedAddresses"]["writable"]),
            loaded_readonly_addresses: keys(&meta["loadedAddresses"]["readonly"]),
            return_data: None,
            return_data_none: true,
            compute_units_consumed: meta.get("computeUnitsConsumed").and_then(Value::as_u64),
            cost_units: meta.get("costUnits").and_then(Value::as_u64),
        }),
        index,
    }
}

#[test]
fn proto_and_rpc_json_agree() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut n = 0;
    for e in std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()) {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(".json") {
            continue;
        }
        let fx: Value = serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap();
        let rpc = &fx["rpc"];
        let slot = rpc["slot"].as_u64().unwrap();
        let mut from_json = from_rpc_json(rpc, Some(slot), None, Some(7)).unwrap();
        // block time isn't in the transaction update; the collector takes it from blocks_meta
        from_json.block_time = None;
        let from_pb = from_proto(&to_proto(rpc, 7), slot).unwrap();
        assert_eq!(from_json.version, from_pb.version, "{name}: version");
        assert_eq!(from_json, from_pb, "{name}: adapters disagree");
        n += 1;
    }
    assert!(n > 0);
}
