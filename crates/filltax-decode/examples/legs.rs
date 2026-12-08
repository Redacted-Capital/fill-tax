//! Prints the decoded legs of saved fixtures:
//! `cargo run -p filltax-decode --example legs -- crates/filltax-decode/tests/fixtures/<name>.json`
fn main() {
    for path in std::env::args().skip(1) {
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let view = filltax_decode::rpc_json::from_rpc_json(&v["rpc"], None, None, None).unwrap();
        let d = filltax_decode::decode(&view);
        println!("{path}");
        for l in &d.legs {
            println!(
                "  ord {:>3} {:<16} pool {} in {} {} out {} {} price {:?} -> {:?} ({}) implicit_sol {}",
                l.ord,
                l.dex,
                l.pool,
                l.amount_in,
                l.mint_in,
                l.amount_out,
                l.mint_out,
                l.price_before,
                l.price_after,
                l.price_source.as_str(),
                l.implicit_sol
            );
        }
        for e in &view.logs {
            println!("  event log from ord {} ({:?}, {} bytes)", e.invocation, e.kind, e.data.len());
        }
    }
}
