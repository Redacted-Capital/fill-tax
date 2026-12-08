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
txs + swap_legs + prices ── costs ──> fill_costs, sandwiches
CoinGecko pool trades ── crosscheck ──> cross_check_daily
```

### The watchlist

`refresh` builds it daily from CoinGecko's onchain pools megafilter, sorted by 24-hour volume,
with at least $25,000 of liquidity and $25,000 of daily volume:

- **long tail**: tokens in pools with a GeckoTerminal score of at least 75, then tokens listed
  on CoinGecko. The score check alone leaves under 100 long-tail tokens;
- **tokenized stocks**: the stocks that pools are quoted in (`rwa_stock`), at a $10,000 floor
  and without the score check, which drops nearly all of them;
- **CEX-listed**: Solana tokens that trade on major exchanges (coins megafilter), as a
  comparison group.

Stablecoins and liquid staking tokens (CoinGecko's categories) are left out, and so are
copycats: of tokens sharing a symbol, those not on CoinGecko go when one is, and otherwise all
but the deepest pool's. On 8 Dec 2026 this gave 313 tokens (165 long tail, 14 tokenized stocks,
134 CEX-listed) and 687 pools whose swaps don't name the mint, filling the 1,000-account
stream filter.

### How a fill's cost is split

Each trader fill is valued at CoinGecko's USD prices at block time (interpolated between
polls). Its cost is in basis points of the value given:

- **venue gap**: the pool's price before the trade vs CoinGecko's price;
- **fee and price impact**: what the pool paid out vs its price before the trade, plus fees
  the swap sent to third parties and platform or bot fees the trader paid;
- **sandwich loss**: how far a same-slot front-run moved the pool's price before the trade. A
  sandwich is a buy and a sell on one pool by the same wallet, the sell returning more than
  the buy cost, with someone else's trade in between;
- **landing cost**: priority fee plus tip, and which landing service the tip went to.

Swaps on pools whose price before the trade can't be read (prop AMMs, order books) are shown
as **unsplit** (venue gap and fee+impact together), and so are routes through a token without a
CoinGecko price (the poller also prices the 100 most-swapped tokens off the watchlist, which
catches most route hops). What the legs don't explain is shown as a **residual**.

CoinGecko's price for a token comes from its top pools and recent trades, not from the pool a
fill hit at that moment, so the venue gap of a single fill can be either sign: on 8 Dec some
PumpSwap tokens traded 0.3–0.5% below CoinGecko's price in the pool we saw, others above.

The pool's price before each swap comes from its vault balances (constant-product pools) or
from the pool's own swap event: Orca Whirlpool, Raydium CLMM and its forks (PancakeSwap v3,
Byreal), Meteora DLMM and DAMM v2, Raydium CPMM and AMM v4, Pump.fun and PumpSwap. Many
PumpSwap pools trade on a larger reserve than their vaults hold, so their price is read from the
curve through each trade rather than from the vaults. An event is used only from the DEX that
emits it (Anchor events with the same name share a discriminator), and a pool price that
doesn't bracket the swap's own fill is dropped. Not priced yet (so unsplit): Raydium
LaunchLab, Meteora DBC, and Pump.fun curves quoted in a token other than SOL; in five saved
mainnet blocks they were under 1% of swap legs.

### The cross-check

`crosscheck` compares our capture with CoinGecko's trade feed for the busiest watched pools:
how many of CoinGecko's trades (in slots we captured) we have, how many of ours CoinGecko
lists, and how far the amounts differ. On 8 Dec, on 16 pools whose last 300 CoinGecko trades
overlapped our blocks, we had all of CoinGecko's trades, CoinGecko listed all of ours on 14
(88% and 75% on the other two), and the median amount difference was 0.0 bps on every pool.
On Pump.fun and some PumpSwap pools CoinGecko lists the pool-side amounts before the venue's
fees, where we record what the trader paid and got; the difference there is the fee (0.77% on
the pools we checked).

- `crates/filltax-decode`: turns a Solana transaction into swap legs and a fill summary. It has
  no network or database code. Legs are found generically, from the token and SOL movements
  under each program invocation, so new DEXes and prop AMMs show up without per-DEX code. It
  reads legacy, v0 and v1 transactions and is tested on real mainnet transactions
  (`crates/filltax-decode/tests/fixtures`).
- `crates/filltax-core`: settings, ClickHouse rows and access, the CoinGecko client, and the
  cost maths (`costs.rs`: sandwich detection and the split; `crosscheck.rs`). Every CoinGecko
  call is rate-limited, retried, checked against a monthly credit cap and recorded in
  `cg_calls`.
- `crates/filltax`: the `filltax` command.
- `schema/`: ClickHouse tables. `deploy/`: server config and systemd units. `docs/DEPLOY.md`:
  how to run it on a server.

## Run it locally

You need Rust 1.90+, either Docker or a ClickHouse server on localhost, and a CoinGecko API
key. A free [Demo key](https://www.coingecko.com/en/api/pricing) is enough for everything
below. No gRPC access is needed: blocks come from Solana's public JSON-RPC.

```sh
cp env.example .env               # set CLICKHOUSE_PASSWORD, COINGECKO_API_KEY and COINGECKO_PLAN=demo
docker compose up -d clickhouse
cargo run --release -- migrate
cargo run --release -- check-coingecko                                    # 2 credits
cargo run --release -- collect --source rpc-blocks --all --slots 20       # every swap in 20 recent blocks
cargo run --release -- poll --once --captured 120                         # prices for the 120 most-swapped tokens: 5 credits on Demo
cargo run --release -- costs --minutes 60                                 # the four-part split, and sandwiches
cargo run --release -- crosscheck --pools 5                               # against CoinGecko's trade feed: 5 credits
cargo run --release -- storage
```

The results are in ClickHouse (`fill_costs`, `sandwiches`, `cross_check_daily`). Prices from a
single poll are minutes away from the blocks; each fill records how far (`price_age_s`).

### What needs a paid CoinGecko plan

| Command | Demo key (`COINGECKO_PLAN=demo`) | Paid plan (Analyst and up) |
|---|---|---|
| `check-coingecko` | ping and a price | also the key's usage (`/key`) |
| `poll` | 30 tokens per call; hourly by default, to stay within 10,000 credits a month | 100 tokens per call, every 60 s |
| `costs` | no CoinGecko calls; uses the stored prices | same |
| `crosscheck` | each pool's last 300 trades from the past 24 hours | same |
| `refresh` (the watchlist) | not available: it uses the pools and coins megafilters | yes |
| `credits --remote` | not available (`/key`) | yes |
| `collect`, `migrate`, `coverage`, `storage`, `fixture*` | no CoinGecko calls | same |

The hosted index runs on a paid plan. With a Demo key, `poll --captured N` stands in for the
watchlist.

## Commands

| Command | What it does |
|---|---|
| `filltax migrate` | create or update the tables, set the raw retention, load tip accounts |
| `filltax refresh` | build the watchlist and pool list from CoinGecko (paid plan) |
| `filltax poll [--once] [--captured N]` | CoinGecko prices for the watchlist (and the N most-swapped captured tokens) |
| `filltax costs [--minutes M]` | price captured fills against CoinGecko, split the cost, find sandwiches |
| `filltax crosscheck [--pools N]` | compare our capture with CoinGecko's trade feed for the busiest pools |
| `filltax collect --source grpc` | capture watchlist swaps from a Yellowstone gRPC stream |
| `filltax collect --source rpc-blocks` | the same pipeline fed by JSON-RPC `getBlock` |
| `filltax check-grpc [--test-filter]` | connect, receive one transaction update, exit |
| `filltax check-clickhouse`, `check-coingecko` | connection checks |
| `filltax coverage --blocks N` | share of watchlist swaps the stream filter catches |
| `filltax credits [--remote]` | CoinGecko credits used this month |
| `filltax storage` | disk per table and a projection |
| `filltax fixture --program <id>` | save real transactions as decoder test fixtures |
| `filltax fixture-block [--slot N]` | save whole blocks' swap transactions as cost-split test blocks |

## Data sources

- [CoinGecko API](https://www.coingecko.com/en/api): token prices (onchain and exchange-wide),
  the watchlist (pool and coin megafilters), pool lists and pool trades (the cross-check).
  On-chain data is provided by [GeckoTerminal](https://www.geckoterminal.com). The cost
  scores are computed by Fill Tax.
- Solana mainnet: swaps from a Yellowstone gRPC stream, and JSON-RPC for pool owners and tests.
- Landing-service tip accounts: `data/tip_accounts.csv`, each from the provider's own docs
  (source link per row).

## Development

```sh
cargo test --workspace          # decoder invariants and pool prices on real transactions, the cost
                                # split and sandwich detection on whole mainnet blocks, parsers
cargo clippy --all-targets -- -D warnings
scripts/check-secrets.sh        # before every commit
```

## License

MIT
