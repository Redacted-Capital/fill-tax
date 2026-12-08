//! Known program IDs and what we know about each DEX.
//!
//! Program IDs were checked against live pool accounts (the owner program of pools listed by
//! GeckoTerminal) on 2026-12-03. `mint_in_swap_ix` says whether the DEX's swap instruction
//! lists the token mints among its accounts; when it doesn't, a mint-only gRPC filter can miss
//! the swap, so the pool itself must be in the filter. `None` means not yet verified, which
//! the pool selection treats like `false` (subscribe the pool if there is room).

use crate::pubkey::Pubkey;
use std::collections::HashMap;
use std::sync::OnceLock;

pub const SYSTEM: &str = "11111111111111111111111111111111";
pub const SPL_TOKEN: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
pub const TOKEN_2022: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";
pub const ATA: &str = "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL";
pub const COMPUTE_BUDGET: &str = "ComputeBudget111111111111111111111111111111";
pub const MEMO_V1: &str = "Memo1UhkJRfHyvLMcVucJwxXeuD728EqVDDwQDxFMNo";
pub const MEMO_V2: &str = "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr";
pub const ED25519: &str = "Ed25519SigVerify111111111111111111111111111";
pub const SECP256K1: &str = "KeccakSecp256k11111111111111111111111111111";
pub const SECP256R1: &str = "Secp256r1SigVerify1111111111111111111111111";

pub const WSOL: &str = "So11111111111111111111111111111111111111112";
pub const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
pub const USDT: &str = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB";

/// Quote assets, liquid staking tokens and bridged BTC and ETH. They appear in most swaps or
/// are large caps, so they are never put in the gRPC filter or the long-tail index, but they
/// are still priced.
pub const MAJORS: &[&str] = &[
    WSOL,
    USDC,
    USDT,
    "USD1ttGY1N17NEEHLmELoaybftRBUSErhqYiQzvEmuB",  // USD1
    "2b1kV6DkPAnxd5ixfnxCpjxmKwqjjaYmCZfHsFu24GXo", // PYUSD
    "J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn", // jitoSOL
    "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So",  // mSOL
    "bSo13r4TkiE4KumL71LsHTPpL2euBYLFx6h9HP3piy1",  // bSOL
    "jupSoLaHXQiZZTSfEWMTRRgpnyFm8f6sZdosWBjx93v",  // JupSOL
    "cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij",  // cbBTC
    "3NZ9JMVBmGAqocybic2c7LQCJScmgsAZ6vQqTDzcqmJh", // WBTC (Wormhole)
    "7vfCXTUXx5WJV5JADk17DUJ4ksgau7utNKj4b963voxs", // WETH (Wormhole)
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Curve {
    /// Constant product on the vault balances: the price before a swap is the vault ratio.
    ConstantProduct,
    /// Concentrated liquidity or bins: needs an event or account state for the price.
    Concentrated,
    /// Order book.
    OrderBook,
    /// Bonding curve with virtual reserves.
    BondingCurve,
    /// Oracle-priced or proprietary AMM.
    Proprietary,
    Unknown,
}

#[derive(Clone, Copy, Debug)]
pub struct DexInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub program: &'static str,
    pub curve: Curve,
    pub mint_in_swap_ix: Option<bool>,
    /// Whether the pool's token vaults are owned by the pool account itself (so the vault
    /// owner identifies the pool). `Some(false)`: owned by a program-wide authority.
    pub vault_owner_is_pool: Option<bool>,
    /// Position of the pool account in the swap instruction, where the vault-owner rule
    /// can't find it (token-swap forks keep a read-only swap state account first).
    pub pool_index: Option<u8>,
}

pub const DEXES: &[DexInfo] = &[
    DexInfo {
        id: "pumpswap",
        name: "PumpSwap",
        program: "pAMMBay6oceH9fJKBRHGP5D4bD4sWpmSwMn52FMfXEA",
        curve: Curve::ConstantProduct,
        mint_in_swap_ix: Some(true),
        vault_owner_is_pool: Some(true),
        pool_index: None,
    },
    DexInfo {
        id: "pumpfun",
        name: "Pump.fun",
        program: "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P",
        curve: Curve::BondingCurve,
        mint_in_swap_ix: Some(true),
        vault_owner_is_pool: Some(true),
        pool_index: None,
    },
    DexInfo {
        id: "orca_whirlpool",
        name: "Orca Whirlpool",
        program: "whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc",
        curve: Curve::Concentrated,
        mint_in_swap_ix: Some(false),
        vault_owner_is_pool: Some(true),
        pool_index: None,
    },
    DexInfo {
        id: "orca_v2",
        name: "Orca token swap v2",
        program: "9W959DqEETiGZocYWCQPaJ6sBmUzgfxXfqGeTEdp3aQP",
        curve: Curve::ConstantProduct,
        mint_in_swap_ix: Some(true),
        vault_owner_is_pool: None,
        pool_index: Some(0),
    },
    DexInfo {
        id: "raydium_amm_v4",
        name: "Raydium AMM v4",
        program: "675kPX9MHTjS2zt1qfr1NYHuzeLXfQM9H24wFSUt1Mp8",
        curve: Curve::ConstantProduct,
        mint_in_swap_ix: Some(false),
        vault_owner_is_pool: Some(false),
        pool_index: None,
    },
    DexInfo {
        id: "raydium_cpmm",
        name: "Raydium CPMM",
        program: "CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C",
        curve: Curve::ConstantProduct,
        mint_in_swap_ix: Some(true),
        vault_owner_is_pool: Some(false),
        pool_index: None,
    },
    DexInfo {
        id: "raydium_clmm",
        name: "Raydium CLMM",
        program: "CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK",
        curve: Curve::Concentrated,
        mint_in_swap_ix: Some(false),
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "raydium_launchlab",
        name: "Raydium LaunchLab",
        program: "LanMV9sAd7wArD4vJFi2qDdfnVhFxYSUg6eADduJ3uj",
        curve: Curve::BondingCurve,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "meteora_dlmm",
        name: "Meteora DLMM",
        program: "LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo",
        curve: Curve::Concentrated,
        mint_in_swap_ix: Some(true),
        vault_owner_is_pool: Some(true),
        pool_index: None,
    },
    DexInfo {
        id: "meteora_dlmm_pro",
        name: "Meteora DLMM Pro",
        program: "dPro1D5wiqnGMH8vMDG23jh35btTHoWdyqXjqkqxe8n",
        curve: Curve::Concentrated,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "meteora_damm_v1",
        name: "Meteora DAMM v1",
        program: "Eo7WjKq67rjJQSZxS6z3YkapzY3eMj6Xy8X5EQVn5UaB",
        curve: Curve::ConstantProduct,
        mint_in_swap_ix: Some(false),
        vault_owner_is_pool: Some(false),
        pool_index: None,
    },
    DexInfo {
        id: "meteora_damm_v2",
        name: "Meteora DAMM v2",
        program: "cpamdpZCGKUy5JxQXB4dcpGPiikHawvSWAd6mEn1sGG",
        curve: Curve::Concentrated,
        mint_in_swap_ix: Some(true),
        vault_owner_is_pool: Some(false),
        pool_index: None,
    },
    DexInfo {
        id: "meteora_dbc",
        name: "Meteora DBC",
        program: "dbcij3LWUppWqq96dh6gJWwBifmcGfLSB5D4DuSMaqN",
        curve: Curve::BondingCurve,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "pancakeswap_v3",
        name: "PancakeSwap v3",
        program: "HpNfyc2Saw7RKkQd8nEL4khUcuPhQ7WwY1B2qjx8jxFq",
        curve: Curve::Concentrated,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "byreal",
        name: "Byreal",
        program: "REALQqNEomY6cQGZJUGwywTBD2UmDT32rZcNnfxQ5N2",
        curve: Curve::Concentrated,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "manifest",
        name: "Manifest",
        program: "MNFSTqtC93rEfYHB6hF82sKdZpUDFWkViLByLd1k1Ms",
        curve: Curve::OrderBook,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "phoenix",
        name: "Phoenix",
        program: "PhoeNiXZ8ByJGLkxNfZRnkUfjvmuYqLR89jjFHGqdXY",
        curve: Curve::OrderBook,
        mint_in_swap_ix: Some(false),
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "openbook_v2",
        name: "OpenBook v2",
        program: "opnb2LAfJYbRMAHHvqjCwQxanZn7ReEHp1k81EohpZb",
        curve: Curve::OrderBook,
        mint_in_swap_ix: Some(false),
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "lifinity_v2",
        name: "Lifinity v2",
        program: "2wT8Yq49kHgDzXuPxZSaeLaH1qbmGXtEyPy64bL7aD3c",
        curve: Curve::Proprietary,
        mint_in_swap_ix: Some(false),
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "saber",
        name: "Saber",
        program: "SSwpkEEcbUqx4vtoEByFjSkhKdCT862DNVb52nZg1UZ",
        curve: Curve::Unknown,
        mint_in_swap_ix: Some(false),
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "saros_dlmm",
        name: "Saros DLMM",
        program: "1qbkdrr3z4ryLA7pZykqxvxWPoeifcVKo6ZG9CfkvVE",
        curve: Curve::Concentrated,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "defituna",
        name: "DefiTuna",
        program: "fUSioN9YKKSa3CUC2YUc4tPkHJ5Y6XW1yz8y6F7qWz9",
        curve: Curve::Concentrated,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "humidifi",
        name: "HumidiFi",
        program: "9H6tua7jkLhdm3w8BvgpTn5LZNU7g4ZynDmCiNN3q6Rp",
        curve: Curve::Proprietary,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "zerofi",
        name: "ZeroFi",
        program: "ZERor4xhbUycZ6gb9ntrhqscUcZmAbQDjEAtCf4hbZY",
        curve: Curve::Proprietary,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "hadron",
        name: "Hadron",
        program: "HADRoNbLovyqhCsocfYQYB7QdfCAAinN9HTePvBCVDQ8",
        curve: Curve::Proprietary,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "solfi",
        name: "SolFi",
        program: "SoLFiHG9TfgtdUXUjWAxi3LtvYuFyDLVhBWxdMZxyCe",
        curve: Curve::Proprietary,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "tessera",
        name: "Tessera V",
        program: "TessVdML9pBGgG9yGks7o4HewRaXVAMuoVj4x83GLQH",
        curve: Curve::Proprietary,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "goonfi",
        name: "GoonFi",
        program: "goonERTdGsjnkZqWuVjs73BZ3Pb9qoCUdBUL17BnS5j",
        curve: Curve::Proprietary,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "obric_v2",
        name: "Obric v2",
        program: "obriQD1zbpyLz95G5n7nJe6a4DPjpFwa5XYPoNm113y",
        curve: Curve::Proprietary,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "saros_amm",
        name: "Saros AMM",
        program: "SwaPpA9LAaLfeLi3a68M4DjnLqgtticKg6CnyNwgAC8",
        curve: Curve::ConstantProduct,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: Some(0),
    },
    // Prop AMMs seen routed by aggregators; named after their program's vanity prefix.
    DexInfo {
        id: "scorch",
        name: "Scorch",
        program: "SCoRcH8c2dpjvcJD6FiPbCSQyQgu3PcUAWj2Xxx3mqn",
        curve: Curve::Proprietary,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
    DexInfo {
        id: "bisonfi",
        name: "BisonFi",
        program: "BiSoNHVpsVZW2F7rx2eQ59yQwKxzU5NvBcmKshCSUypi",
        curve: Curve::Proprietary,
        mint_in_swap_ix: None,
        vault_owner_is_pool: None,
        pool_index: None,
    },
];

/// Routers and aggregators: a swap under one of these was routed, not sent to the pool directly.
pub const AGGREGATORS: &[(&str, &str)] = &[
    ("jupiter_v6", "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4"),
    ("dflow", "DF1ow4tspfHX9JwWJsAb9epbkA8hmpSEAtxXy1V27QBH"),
    ("okx_router", "6m2CDdhRgxpH4WjvdzxAYbGxwdGUz5MziiL5jek2kBma"),
    ("raydium_router", "routeUGWgWzqBWFcrCfv8tritsqukccJPu3q5GPP3xS"),
];

/// Programs that never form a swap leg themselves (token moves, account plumbing, budgets).
const PLUMBING: &[&str] = &[SYSTEM, SPL_TOKEN, TOKEN_2022, ATA, COMPUTE_BUDGET, MEMO_V1, MEMO_V2, ED25519, SECP256K1, SECP256R1];

pub struct Registry {
    pub system: Pubkey,
    pub spl_token: Pubkey,
    pub token_2022: Pubkey,
    pub compute_budget: Pubkey,
    pub wsol: Pubkey,
    pub ed25519: Pubkey,
    pub secp256k1: Pubkey,
    pub secp256r1: Pubkey,
    dexes: HashMap<Pubkey, &'static DexInfo>,
    aggregators: HashMap<Pubkey, &'static str>,
    plumbing: Vec<Pubkey>,
    majors: Vec<Pubkey>,
}

impl Registry {
    pub fn get() -> &'static Registry {
        static R: OnceLock<Registry> = OnceLock::new();
        R.get_or_init(|| Registry {
            system: Pubkey::from_static(SYSTEM),
            spl_token: Pubkey::from_static(SPL_TOKEN),
            token_2022: Pubkey::from_static(TOKEN_2022),
            compute_budget: Pubkey::from_static(COMPUTE_BUDGET),
            wsol: Pubkey::from_static(WSOL),
            ed25519: Pubkey::from_static(ED25519),
            secp256k1: Pubkey::from_static(SECP256K1),
            secp256r1: Pubkey::from_static(SECP256R1),
            dexes: DEXES.iter().map(|d| (Pubkey::from_static(d.program), d)).collect(),
            aggregators: AGGREGATORS.iter().map(|(n, p)| (Pubkey::from_static(p), *n)).collect(),
            plumbing: PLUMBING.iter().map(|p| Pubkey::from_static(p)).collect(),
            majors: MAJORS.iter().map(|p| Pubkey::from_static(p)).collect(),
        })
    }

    pub fn dex(&self, program: &Pubkey) -> Option<&'static DexInfo> {
        self.dexes.get(program).copied()
    }

    /// Every known DEX program id.
    pub fn dex_programs(&self) -> impl Iterator<Item = &Pubkey> {
        self.dexes.keys()
    }

    pub fn aggregator(&self, program: &Pubkey) -> Option<&'static str> {
        self.aggregators.get(program).copied()
    }

    pub fn is_plumbing(&self, program: &Pubkey) -> bool {
        self.plumbing.contains(program)
    }

    pub fn is_token_program(&self, program: &Pubkey) -> bool {
        *program == self.spl_token || *program == self.token_2022
    }

    pub fn is_major(&self, mint: &Pubkey) -> bool {
        self.majors.contains(mint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_parses() {
        let r = Registry::get();
        assert_eq!(r.dexes.len(), DEXES.len());
        assert!(r.is_major(&r.wsol));
    }
}
