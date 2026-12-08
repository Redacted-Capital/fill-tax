# Fill Tax

What traders really pay on long-tail Solana swaps.

Fill Tax captures swaps of a watchlist of long-tail Solana tokens as they land on chain. It
prices each fill against CoinGecko's price for the token, in basis points, and splits the cost:

- **venue gap**: the pool's price before the trade vs CoinGecko's price;
- **fee and price impact**: the fill price vs the pool's price before the trade;
- **sandwich loss**: what a same-slot front-run on the same pool took;
- **landing cost**: priority fee and tip, by landing service.

The aim is a pre-trade check: for a token and a size, the expected all-in cost, the cheapest
route seen and how often trades get sandwiched.

> Status: in development for the Superteam Earn × CoinGecko "Long Tail" hackathon. This
> README grows with the project. Setup, CoinGecko and Solana usage, and screenshots come with
> the web app.

## How it works

```
CoinGecko ── refresh (daily) ──> watchlist + pool list ──┐
CoinGecko ── poll (every 60 s) ─> prices                 │ stream filter (≤ 1,000 accounts)
Yellowstone gRPC ── collect ──> raw_tx, txs, swap_legs, blocks, collector_stats
                                  (ClickHouse, localhost only)
```

- `crates/filltax-decode`: turns a Solana transaction into swap legs and a fill summary. It has
  no network or database code. Legs are found generically, from the token and SOL movements
  under each program invocation, so new DEXes and prop AMMs show up without per-DEX code. It
  reads legacy, v0 and v1 transactions and is tested on real mainnet transactions
  (`crates/filltax-decode/tests/fixtures`).
- `crates/filltax-core`: settings, ClickHouse rows and access, and the CoinGecko client. Every
  call is rate-limited, retried, checked against a monthly credit cap and recorded in
  `cg_calls`.
- `crates/filltax`: the `filltax` command.
- `schema/`: ClickHouse tables. `deploy/`: server config and systemd units. `docs/DEPLOY.md`:
  how to run it on a server.

## Run it locally

You need Rust 1.90+, and either Docker or a ClickHouse server on localhost.

```sh
cp env.example .env               # set CLICKHOUSE_PASSWORD; add COINGECKO_API_KEY for the watchlist and prices
docker compose up -d clickhouse
cargo run --release -- migrate
cargo run --release -- collect --source rpc-blocks --test-filter --slots 5   # public RPC, no gRPC needed
cargo run --release -- storage
```

## Commands

| Command | What it does |
|---|---|
| `filltax migrate` | create or update the tables, set the raw retention, load tip accounts |
| `filltax refresh` | build the watchlist and pool list from CoinGecko (paid plan) |
| `filltax poll [--once]` | CoinGecko prices for the watchlist every minute |
| `filltax collect --source grpc` | capture watchlist swaps from a Yellowstone gRPC stream |
| `filltax collect --source rpc-blocks` | the same pipeline fed by JSON-RPC `getBlock` |
| `filltax check-grpc [--test-filter]` | connect, receive one transaction update, exit |
| `filltax check-clickhouse`, `check-coingecko` | connection checks |
| `filltax coverage --blocks N` | share of watchlist swaps the stream filter catches |
| `filltax credits [--remote]` | CoinGecko credits used this month |
| `filltax storage` | disk per table and a projection |
| `filltax fixture --program <id>` | save real transactions as decoder test fixtures |

## Data sources

- [CoinGecko API](https://www.coingecko.com/en/api): token prices (onchain and exchange-wide),
  the watchlist (pool and coin megafilters) and pool lists. On-chain data is provided by
  [GeckoTerminal](https://www.geckoterminal.com). The cost scores are computed by Fill Tax.
- Solana mainnet: swaps from a Yellowstone gRPC stream, and JSON-RPC for pool owners and tests.
- Landing-service tip accounts: `data/tip_accounts.csv`, each from the provider's own docs
  (source link per row).

## Development

```sh
cargo test --workspace          # decoder invariants on real transactions, adapter agreement, parsers
cargo clippy --all-targets -- -D warnings
scripts/check-secrets.sh        # before every commit
```

## License

MIT
