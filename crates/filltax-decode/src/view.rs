//! `TxView`: everything the decoders read from one transaction, independent of where it came
//! from (Yellowstone protobuf, RPC JSON, or our compact raw blob).
//!
//! Only what the decoders need is kept: SOL balances only for accounts whose balance changed,
//! and only the event-bearing log lines (`Program data:` and Raydium's `ray_log`), each tied to
//! the invocation that emitted it. This makes a view rebuilt from the compact blob identical
//! to the one built from the live stream, so re-decoding history gives the same answer.

use crate::pubkey::Pubkey;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TxVersion {
    #[default]
    Legacy,
    V0,
    V1,
}

impl TxVersion {
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Legacy => 0,
            Self::V0 => 1,
            Self::V1 => 2,
        }
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Legacy),
            1 => Some(Self::V0),
            2 => Some(Self::V1),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Header {
    pub num_required_signatures: u8,
    pub num_readonly_signed: u8,
    pub num_readonly_unsigned: u8,
}

/// Inline budget fields of a version 1 transaction (SIMD-0385).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TxConfig {
    pub priority_fee: Option<u64>,
    pub compute_unit_limit: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Instr {
    pub program_idx: u8,
    pub accounts: Vec<u8>,
    pub data: Vec<u8>,
    /// Invocation depth: 1 for top-level, 2 for a CPI from it, and so on.
    pub stack_height: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct InnerGroup {
    /// Index of the top-level instruction these were invoked from.
    pub index: u8,
    pub instructions: Vec<Instr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolChange {
    pub idx: u8,
    pub pre: u64,
    pub post: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenProgram {
    Spl,
    Token2022,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenBal {
    pub idx: u8,
    pub mint: Pubkey,
    pub owner: Option<Pubkey>,
    pub program: TokenProgram,
    pub amount: u64,
    pub decimals: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogKind {
    /// `Program data: <base64>` (Anchor `emit!` events).
    ProgramData,
    /// `Program log: ray_log: <base64>` (Raydium AMM v4 swap log).
    RayLog,
}

impl LogKind {
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::ProgramData => 0,
            Self::RayLog => 1,
        }
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::ProgramData),
            1 => Some(Self::RayLog),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventLog {
    /// Ordinal of the invocation that emitted it, in `tree::flatten` order.
    pub invocation: u16,
    pub kind: LogKind,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct TxView {
    pub signature: Vec<u8>,
    pub slot: u64,
    /// Position in the block, when known (stream and getBlock give it; getTransaction doesn't).
    pub tx_index: Option<u32>,
    pub block_time: Option<i64>,
    pub version: TxVersion,
    pub header: Header,
    /// Static keys, then loaded writable, then loaded readonly addresses.
    pub keys: Vec<Pubkey>,
    pub n_static: u16,
    pub n_loaded_writable: u16,
    pub config: Option<TxConfig>,
    pub instructions: Vec<Instr>,
    pub inner: Vec<InnerGroup>,
    pub failed: bool,
    pub fee: u64,
    pub cu_consumed: Option<u64>,
    pub sol: Vec<SolChange>,
    pub pre_tokens: Vec<TokenBal>,
    pub post_tokens: Vec<TokenBal>,
    pub logs: Vec<EventLog>,
    /// True if the log stream was truncated, so some events may be missing.
    pub logs_truncated: bool,
}

impl TxView {
    pub fn signature_b58(&self) -> String {
        bs58::encode(&self.signature).into_string()
    }

    pub fn key(&self, idx: u8) -> Option<&Pubkey> {
        self.keys.get(idx as usize)
    }

    pub fn fee_payer(&self) -> Option<&Pubkey> {
        self.keys.first()
    }

    pub fn is_signer(&self, idx: u8) -> bool {
        idx < self.header.num_required_signatures
    }

    /// Whether the account at `idx` is writable, per the message header and loaded-address split.
    pub fn is_writable(&self, idx: u8) -> bool {
        let i = idx as usize;
        let h = &self.header;
        let n_static = self.n_static as usize;
        let n_sig = h.num_required_signatures as usize;
        if i < n_static {
            if i < n_sig { i < n_sig - h.num_readonly_signed as usize } else { i < n_static - h.num_readonly_unsigned as usize }
        } else {
            i < n_static + self.n_loaded_writable as usize
        }
    }

    pub fn sol_change(&self, idx: u8) -> Option<&SolChange> {
        self.sol.iter().find(|c| c.idx == idx)
    }
}
