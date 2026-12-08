//! Fill Tax decoders: turn one Solana transaction into swap legs and a fill summary.
//!
//! Input is a [`TxView`], built from the Yellowstone stream ([`proto`]), Solana JSON-RPC
//! ([`rpc_json`]) or a stored compact blob ([`compact`]). [`decode`] runs the same logic on
//! all three, so live data, test fixtures and re-decoded history agree.

pub mod compact;
pub mod events;
pub mod landing;
pub mod legs;
pub mod logs;
pub mod movements;
pub mod programs;
pub mod proto;
pub mod pubkey;
pub mod rpc_json;
pub mod summary;
pub mod tree;
pub mod view;

pub use legs::{Leg, PriceSource};
pub use pubkey::Pubkey;
pub use summary::Summary;
pub use view::TxView;

/// Bumped whenever decoding output changes; stored with every row so re-decoded rows win.
pub const DECODER_VERSION: u16 = 4;

#[derive(Clone, Debug)]
pub struct Decoded {
    pub legs: Vec<Leg>,
    pub summary: Summary,
}

pub fn decode(view: &TxView) -> Decoded {
    let invs = tree::flatten(view);
    let tokens = movements::token_accounts(view);
    let mut moves = movements::extract(view, &invs, &tokens);
    movements::infer_transfer_fees(&mut moves, &tokens);
    let rep = movements::replay(&moves, &tokens);
    let mut legs = legs::detect(view, &invs, &moves, &rep, &tokens);
    events::enrich(view, &invs, &mut legs);
    let summary = summary::summarize(view, &invs, &moves, &tokens, &legs);
    Decoded { legs, summary }
}
