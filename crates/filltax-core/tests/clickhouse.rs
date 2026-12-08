//! Checks against a live ClickHouse holding collected data (run after
//! `filltax collect --source rpc-blocks`): `cargo test -p filltax-core -- --ignored`.
//! Uses CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD / CLICKHOUSE_DATABASE.

use filltax_core::rows::RawTxRow;
use filltax_core::{Config, ch};

#[tokio::test]
#[ignore = "needs a ClickHouse with collected rows"]
async fn stored_blobs_decode_back_to_their_transactions() {
    let cfg = Config::from_env().unwrap();
    let db = ch::client(&cfg);
    let rows: Vec<RawTxRow> = db.query("SELECT ?fields FROM raw_tx ORDER BY slot, tx_index LIMIT 500").fetch_all().await.unwrap();
    assert!(!rows.is_empty(), "raw_tx is empty: collect some blocks first");
    for r in &rows {
        let view = filltax_decode::compact::decode(&r.blob).unwrap_or_else(|e| panic!("{}: {e}", r.signature));
        assert_eq!(view.signature_b58(), r.signature.to_string());
        assert_eq!((view.slot, view.tx_index), (r.slot, Some(r.tx_index)));
        assert_eq!(filltax_decode::compact::encode(&view), r.blob, "{}: re-encoding differs", r.signature);
        assert!(!filltax_decode::decode(&view).legs.is_empty(), "{}: stored but has no legs", r.signature);
    }
    println!("{} stored blobs decode", rows.len());
}
