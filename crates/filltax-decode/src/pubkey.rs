//! A 32-byte Solana address with base58 display.

use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Pubkey(pub [u8; 32]);

impl Pubkey {
    pub const fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        <[u8; 32]>::try_from(bytes).ok().map(Self)
    }

    pub fn to_b58(&self) -> String {
        bs58::encode(self.0).into_string()
    }

    /// Parses a base58 address; panics on bad input. For compile-time-known constants only.
    pub fn from_static(s: &str) -> Self {
        s.parse().unwrap_or_else(|_| panic!("bad static pubkey {s}"))
    }
}

impl fmt::Display for Pubkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_b58())
    }
}

impl fmt::Debug for Pubkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pubkey({})", self.to_b58())
    }
}

#[derive(Debug, thiserror::Error)]
#[error("invalid base58 pubkey: {0}")]
pub struct ParsePubkeyError(String);

impl FromStr for Pubkey {
    type Err = ParsePubkeyError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut out = [0u8; 32];
        let n = bs58::decode(s).onto(&mut out).map_err(|_| ParsePubkeyError(s.to_string()))?;
        if n != 32 {
            return Err(ParsePubkeyError(s.to_string()));
        }
        Ok(Self(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let s = "So11111111111111111111111111111111111111112";
        let k: Pubkey = s.parse().unwrap();
        assert_eq!(k.to_b58(), s);
        assert!("abc".parse::<Pubkey>().is_err());
    }
}
