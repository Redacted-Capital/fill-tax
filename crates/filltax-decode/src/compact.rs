//! Compact binary encoding of a `TxView`, stored in ClickHouse as the raw transaction.
//!
//! A full swap transaction is about 10 KB as protobuf, mostly log text and string-encoded
//! token balances. `TxView` already drops what the decoders don't read, and this encoding
//! stores keys, amounts and token balances in binary, which comes to about 2.7 KB. Decoding a
//! blob gives back the exact `TxView`, so history can be re-decoded after a decoder fix.

use crate::pubkey::Pubkey;
use crate::view::*;

pub const FORMAT: u8 = 1;

#[derive(Debug, thiserror::Error)]
#[error("compact blob: {0}")]
pub struct CompactError(&'static str);

struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn var(&mut self, mut v: u64) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.0.push(b);
                break;
            }
            self.0.push(b | 0x80);
        }
    }
    fn bytes(&mut self, b: &[u8]) {
        self.var(b.len() as u64);
        self.0.extend_from_slice(b);
    }
    fn key(&mut self, k: &Pubkey) {
        self.0.extend_from_slice(&k.0);
    }
    fn opt_var(&mut self, v: Option<u64>) {
        match v {
            Some(x) => {
                self.u8(1);
                self.var(x);
            }
            None => self.u8(0),
        }
    }
    fn instr(&mut self, ix: &Instr) {
        self.u8(ix.program_idx);
        self.bytes(&ix.accounts);
        self.bytes(&ix.data);
        self.opt_var(ix.stack_height.map(u64::from));
    }
    fn token(&mut self, t: &TokenBal) {
        self.u8(t.idx);
        self.key(&t.mint);
        match &t.owner {
            Some(o) => {
                self.u8(1);
                self.key(o);
            }
            None => self.u8(0),
        }
        self.u8(match t.program {
            TokenProgram::Spl => 0,
            TokenProgram::Token2022 => 1,
            TokenProgram::Unknown => 2,
        });
        self.var(t.amount);
        self.u8(t.decimals);
    }
}

struct Rd<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Rd<'a> {
    fn u8(&mut self) -> Result<u8, CompactError> {
        let v = *self.b.get(self.i).ok_or(CompactError("eof"))?;
        self.i += 1;
        Ok(v)
    }
    fn var(&mut self) -> Result<u64, CompactError> {
        let mut v = 0u64;
        let mut shift = 0;
        loop {
            let b = self.u8()?;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
            shift += 7;
            if shift > 63 {
                return Err(CompactError("varint overflow"));
            }
        }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], CompactError> {
        let s = self.b.get(self.i..self.i + n).ok_or(CompactError("eof"))?;
        self.i += n;
        Ok(s)
    }
    fn bytes(&mut self) -> Result<Vec<u8>, CompactError> {
        let n = self.var()? as usize;
        Ok(self.take(n)?.to_vec())
    }
    fn key(&mut self) -> Result<Pubkey, CompactError> {
        Ok(Pubkey::from_slice(self.take(32)?).expect("32 bytes"))
    }
    fn opt_var(&mut self) -> Result<Option<u64>, CompactError> {
        Ok(match self.u8()? {
            0 => None,
            _ => Some(self.var()?),
        })
    }
    fn instr(&mut self) -> Result<Instr, CompactError> {
        Ok(Instr { program_idx: self.u8()?, accounts: self.bytes()?, data: self.bytes()?, stack_height: self.opt_var()?.map(|h| h as u32) })
    }
    fn token(&mut self) -> Result<TokenBal, CompactError> {
        let idx = self.u8()?;
        let mint = self.key()?;
        let owner = match self.u8()? {
            0 => None,
            _ => Some(self.key()?),
        };
        let program = match self.u8()? {
            0 => TokenProgram::Spl,
            1 => TokenProgram::Token2022,
            _ => TokenProgram::Unknown,
        };
        Ok(TokenBal { idx, mint, owner, program, amount: self.var()?, decimals: self.u8()? })
    }
}

pub fn encode(v: &TxView) -> Vec<u8> {
    let mut w = W(Vec::with_capacity(3072));
    w.u8(FORMAT);
    w.bytes(&v.signature);
    w.var(v.slot);
    w.opt_var(v.tx_index.map(u64::from));
    w.opt_var(v.block_time.map(|t| t as u64));
    w.u8(v.version.as_u8());
    w.u8(v.header.num_required_signatures);
    w.u8(v.header.num_readonly_signed);
    w.u8(v.header.num_readonly_unsigned);
    w.var(v.keys.len() as u64);
    for k in &v.keys {
        w.key(k);
    }
    w.var(u64::from(v.n_static));
    w.var(u64::from(v.n_loaded_writable));
    match &v.config {
        Some(c) => {
            w.u8(1);
            w.opt_var(c.priority_fee);
            w.opt_var(c.compute_unit_limit.map(u64::from));
        }
        None => w.u8(0),
    }
    w.var(v.instructions.len() as u64);
    for ix in &v.instructions {
        w.instr(ix);
    }
    w.var(v.inner.len() as u64);
    for g in &v.inner {
        w.u8(g.index);
        w.var(g.instructions.len() as u64);
        for ix in &g.instructions {
            w.instr(ix);
        }
    }
    w.u8(u8::from(v.failed));
    w.var(v.fee);
    w.opt_var(v.cu_consumed);
    w.var(v.sol.len() as u64);
    for c in &v.sol {
        w.u8(c.idx);
        w.var(c.pre);
        w.var(c.post);
    }
    w.var(v.pre_tokens.len() as u64);
    for t in &v.pre_tokens {
        w.token(t);
    }
    w.var(v.post_tokens.len() as u64);
    for t in &v.post_tokens {
        w.token(t);
    }
    w.var(v.logs.len() as u64);
    for e in &v.logs {
        w.var(u64::from(e.invocation));
        w.u8(e.kind.as_u8());
        w.bytes(&e.data);
    }
    w.u8(u8::from(v.logs_truncated));
    w.0
}

pub fn decode(b: &[u8]) -> Result<TxView, CompactError> {
    let mut r = Rd { b, i: 0 };
    if r.u8()? != FORMAT {
        return Err(CompactError("unknown format"));
    }
    let signature = r.bytes()?;
    let slot = r.var()?;
    let tx_index = r.opt_var()?.map(|x| x as u32);
    let block_time = r.opt_var()?.map(|x| x as i64);
    let version = TxVersion::from_u8(r.u8()?).ok_or(CompactError("version"))?;
    let header = Header { num_required_signatures: r.u8()?, num_readonly_signed: r.u8()?, num_readonly_unsigned: r.u8()? };
    let nk = r.var()? as usize;
    let keys = (0..nk).map(|_| r.key()).collect::<Result<Vec<_>, _>>()?;
    let n_static = r.var()? as u16;
    let n_loaded_writable = r.var()? as u16;
    let config = match r.u8()? {
        0 => None,
        _ => Some(TxConfig { priority_fee: r.opt_var()?, compute_unit_limit: r.opt_var()?.map(|x| x as u32) }),
    };
    let ni = r.var()? as usize;
    let instructions = (0..ni).map(|_| r.instr()).collect::<Result<Vec<_>, _>>()?;
    let ng = r.var()? as usize;
    let mut inner = Vec::with_capacity(ng);
    for _ in 0..ng {
        let index = r.u8()?;
        let n = r.var()? as usize;
        inner.push(InnerGroup { index, instructions: (0..n).map(|_| r.instr()).collect::<Result<Vec<_>, _>>()? });
    }
    let failed = r.u8()? != 0;
    let fee = r.var()?;
    let cu_consumed = r.opt_var()?;
    let ns = r.var()? as usize;
    let sol = (0..ns).map(|_| Ok(SolChange { idx: r.u8()?, pre: r.var()?, post: r.var()? })).collect::<Result<Vec<_>, CompactError>>()?;
    let np = r.var()? as usize;
    let pre_tokens = (0..np).map(|_| r.token()).collect::<Result<Vec<_>, _>>()?;
    let nq = r.var()? as usize;
    let post_tokens = (0..nq).map(|_| r.token()).collect::<Result<Vec<_>, _>>()?;
    let nl = r.var()? as usize;
    let logs = (0..nl)
        .map(|_| {
            Ok(EventLog { invocation: r.var()? as u16, kind: LogKind::from_u8(r.u8()?).ok_or(CompactError("log kind"))?, data: r.bytes()? })
        })
        .collect::<Result<Vec<_>, CompactError>>()?;
    let logs_truncated = r.u8()? != 0;
    if r.i != b.len() {
        return Err(CompactError("trailing bytes"));
    }
    Ok(TxView {
        signature,
        slot,
        tx_index,
        block_time,
        version,
        header,
        keys,
        n_static,
        n_loaded_writable,
        config,
        instructions,
        inner,
        failed,
        fee,
        cu_consumed,
        sol,
        pre_tokens,
        post_tokens,
        logs,
        logs_truncated,
    })
}
