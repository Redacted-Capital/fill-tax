//! Landing services, recognised by the tip accounts they publish.
//!
//! `data/tip_accounts.csv` (repo root) lists `service,account,source_url`, each address taken
//! from the provider's own documentation or API. It is compiled in, and also loaded into the
//! ClickHouse table `tip_accounts`, so tips can be re-classified without re-decoding.

use crate::pubkey::Pubkey;
use std::collections::HashMap;
use std::sync::OnceLock;

pub const TIP_ACCOUNTS_CSV: &str = include_str!("../../../data/tip_accounts.csv");

pub fn tip_book() -> &'static HashMap<Pubkey, &'static str> {
    static B: OnceLock<HashMap<Pubkey, &'static str>> = OnceLock::new();
    B.get_or_init(|| parse_csv(TIP_ACCOUNTS_CSV))
}

pub fn parse_csv(csv: &'static str) -> HashMap<Pubkey, &'static str> {
    csv.lines()
        .skip(1)
        .filter_map(|l| {
            let mut it = l.split(',');
            let service = it.next()?.trim();
            let account = it.next()?.trim().parse().ok()?;
            Some((account, service))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tip_row_parses_once() {
        let rows = TIP_ACCOUNTS_CSV.lines().skip(1).filter(|l| !l.trim().is_empty()).count();
        assert!(rows > 100, "tip list looks truncated: {rows} rows");
        assert_eq!(tip_book().len(), rows, "a row failed to parse or an account is listed twice");
    }
}
