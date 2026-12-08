//! Test block files: the swap transactions of one block, as compact blobs (the format raw_tx
//! stores), gzipped. `filltax fixture-block` writes them; the cost tests read them.
//!
//! Layout before gzip: `FTBLOCK1`, a u32 count, then per transaction a u32 length and the blob.
//! All integers little-endian.

use anyhow::{Context, Result, bail, ensure};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use std::io::{Read, Write};
use std::path::Path;

pub const MAGIC: &[u8; 8] = b"FTBLOCK1";

pub fn write(path: &Path, blobs: &[Vec<u8>]) -> Result<()> {
    let mut raw = Vec::with_capacity(12 + blobs.iter().map(|b| b.len() + 4).sum::<usize>());
    raw.extend_from_slice(MAGIC);
    raw.extend_from_slice(&u32::try_from(blobs.len())?.to_le_bytes());
    for b in blobs {
        raw.extend_from_slice(&u32::try_from(b.len())?.to_le_bytes());
        raw.extend_from_slice(b);
    }
    let mut gz = GzEncoder::new(Vec::new(), Compression::best());
    gz.write_all(&raw)?;
    std::fs::write(path, gz.finish()?).with_context(|| format!("writing {}", path.display()))
}

pub fn read(path: &Path) -> Result<Vec<Vec<u8>>> {
    let file = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let mut raw = Vec::new();
    GzDecoder::new(file.as_slice()).read_to_end(&mut raw)?;
    ensure!(raw.len() >= 12 && &raw[..8] == MAGIC, "{}: not a block file", path.display());
    let n = u32::from_le_bytes(raw[8..12].try_into()?) as usize;
    let mut out = Vec::with_capacity(n);
    let mut i = 12;
    for _ in 0..n {
        let Some(len) = raw.get(i..i + 4) else { bail!("{}: truncated", path.display()) };
        let len = u32::from_le_bytes(len.try_into()?) as usize;
        let Some(b) = raw.get(i + 4..i + 4 + len) else { bail!("{}: truncated", path.display()) };
        out.push(b.to_vec());
        i += 4 + len;
    }
    ensure!(i == raw.len(), "{}: trailing bytes", path.display());
    Ok(out)
}
