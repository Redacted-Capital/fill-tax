# Fill Tax

What traders really pay on long-tail Solana swaps.

**Live: [filltax.mev.live](https://filltax.mev.live)**. Built for the Superteam Earn × CoinGecko
"Long Tail" hackathon (Trading track); the hosted index has priced the watchlist's swaps on
Solana mainnet since 10 Dec 2026.

Fill Tax captures swaps of a watchlist of long-tail Solana tokens as they land on chain. It
prices each fill against CoinGecko's price for the token, in basis points, and splits the cost:

- **venue gap**: the pool's price before the trade vs CoinGecko's price;
- **fee and price impact**: the fill price vs the pool's price before the trade;
- **sandwich loss**: what a same-slot front-run on the same pool took;
- **landing cost**: priority fee and tip, by landing service.

The headline is a pre-trade check: for a token and a size, the all-in cost that trades like it
paid, the cheapest route and venue seen, how often they got sandwiched, and a slippage setting.
A cost index, token pages and a daily cross-check against CoinGecko's trade feed sit beside it,
and every figure links to the transactions behind it.

| | |
|---|---|
| ![The pre-trade check for a $100 buy of Punch: median all-in cost, where it goes, routes and venues](docs/screenshots/check.png) | ![Routes and DEXes: median all-in cost by route within each size, across every token](docs/screenshots/routes.png) |
| **Check a trade**: what fills like it really paid, and where the cost went | **Routes**: straight to a DEX, Jupiter, DFlow or a bot, size by size |
| ![Cost index: fills priced, median all-in cost by size and by route](docs/screenshots/index.png) | ![Cross-check: our capture against CoinGecko's trade feed, by day and by pool](docs/screenshots/cross-check.png) |
| **Cost index**: by size, route, DEX and hour | **Cross-check**: our capture against CoinGecko's own trade feed |

Screenshots of the live site on 15 Dec 2026.

## How it works

```
CoinGecko ── refresh (daily) ──> watchlist + pool list ──┐
CoinGecko ── poll (every 60 s) ─> prices                 │ stream filter (≤ 1,000 accounts)
Yellowstone gRPC ── collect ──> raw_tx, txs, swap_legs, blocks, collector_stats
                                  (ClickHouse, localhost only)
txs + swap_legs + prices ── costs ──> fill_costs, sandwiches
CoinGecko pool trades ── crosscheck ──> cross_check_daily
fill_costs, sandwiches, cross_check_daily ── api (read-only) ──> web app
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
stream filter. Yellowstone providers cap the accounts in one transaction filter (600 on ours),
so the list is split across several filters of the one subscription
(`FILTER_ACCOUNTS_PER_FILTER`).

### How a fill's cost is split

Each trader fill is valued at CoinGecko's USD prices at block time (interpolated between
polls). Its cost is in basis points of the value given:

- **venue gap**: the pool's price before the trade vs CoinGecko's price;
- **fee and price impact**: what the pool paid out vs its price before the trade, plus fees
  the swap sent to third parties and platform or bot fees the trader paid;
- **sandwich loss**: how far a same-slot front-run moved the pool's price before the trade. A
  sandwich is a buy and a sell on one pool by the same wallet, the sell returning more than
  the buy cost, with someone else's trade in between;
- **landing cost**: priority fee plus tip, and which landing service the tip went to. The
  5,000-lamport base fee per signature is left out: every transaction pays it.

Rent the trader deposits for accounts they create and keep (token accounts, a DEX's per-user
account) is refundable, so it is not counted as a cost.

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
curve through each trade rather than from the vaults; for buys that name the SOL to spend
(`buy_exact_quote_in`), the amount is read from the curve too, since the event's own field holds
the cap. An event is used only from the DEX that
emits it (Anchor events with the same name share a discriminator), and a pool price that
doesn't bracket the swap's own fill is dropped. Not priced yet (so unsplit): Raydium
LaunchLab, Meteora DBC, and Pump.fun curves quoted in a token other than SOL (see "Known
issues" for their share).

A fill whose total cost or venue gap is beyond ±2,000 bps is an **outlier**: usually a dust
trade, a route through a token priced off a thin pool, or a transaction we decode only in part.
So is a dust fill whose landing cost alone is over 2,000 bps: a normal priority fee on a swap
worth a fraction of a cent comes to millions of bps. Outliers are left out of medians, averages
and rankings and listed separately, so they can be checked one by one.

### The cross-check

`crosscheck` compares our capture with CoinGecko's trade feed for the busiest watched pools:
how many of CoinGecko's trades (in slots we captured) we have, how many of ours CoinGecko
lists, and how far the amounts differ. On 8 Dec, on 16 pools whose last 300 CoinGecko trades
overlapped our blocks, we had all of CoinGecko's trades, CoinGecko listed all of ours on 14
(88% and 75% on the other two), and the median amount difference was 0.0 bps on every pool.
On Pump.fun and some PumpSwap pools CoinGecko lists the pool-side amounts before the venue's
fees, where we record what the trader paid and got; the difference there is the fee (0.77% on
the pools we checked).

## How CoinGecko API is used

CoinGecko is the reference every fill is priced against, the source of the watchlist, and the
check on our own capture. Every call goes over REST through one client
(`crates/filltax-core/src/coingecko.rs`) that rate-limits, retries, stops at a monthly credit
cap (`CG_MONTHLY_CREDIT_CAP`) and records each call in the `cg_calls` table (`filltax credits`
compares the count with CoinGecko's `/key`). Prices are polled in batches, never streamed over
the WebSocket.

| Endpoint | What for | Hosted |
|---|---|---|
| `/onchain/pools/megafilter` | the watchlist: Solana pools sorted by 24-hour volume, with liquidity and volume floors and the GeckoTerminal score check; and the tokenized-stock pools (`rwa_stock`) | daily (`refresh`) |
| `/coins/megafilter`, `/coins/list?include_platform=true` | Solana tokens that trade on major exchanges, mapped to their mints: the CEX-listed comparison group | daily |
| `/coins/markets?category=…` | stablecoins and liquid staking tokens, which the watchlist leaves out | daily |
| `/onchain/networks/solana/tokens/{mint}/pools` | each token's pools, to find those whose swaps don't name the mint; they go in the stream filter | daily |
| `/onchain/simple/networks/solana/token_price/{addresses}` | the USD price of every watchlist token, the majors and the 100 most-swapped other tokens: the reference each fill is priced against, interpolated to its block time | every 60 s, 100 addresses a call |
| `/simple/price` | exchange-wide prices for the CEX-listed group, to compare on-chain fills with centralised markets | every 60 s |
| `/onchain/networks/solana/pools/{pool}/trades` | the daily cross-check: CoinGecko's trades for the 20 busiest pools against what we captured, by transaction signature | daily, 20 calls |
| `/key`, `/ping` | plan and credit checks | on demand |

Hosted on the Analyst plan this comes to about 6 credits a minute, roughly 270,000 a month. With
a free Demo key everything except `refresh` works (see "What needs a paid CoinGecko plan").
CoinGecko's figures in the web app carry "Data provided by CoinGecko" or "On-chain data provided
by GeckoTerminal"; the costs are labelled as computed by Fill Tax.

## How Solana is used

Every figure comes from swaps that landed on Solana mainnet, decoded by Fill Tax itself.

- **Capture.** `collect` subscribes to a Yellowstone gRPC stream (confirmed, no vote or failed
  transactions) filtered to the watchlist's mints plus the pools whose swaps don't name the
  mint: up to 1,000 accounts, split across transaction filters of at most 600. It re-reads the
  watchlist every 10 minutes and swaps the filter on the open stream, and after a reconnect
  resumes 32 slots before the last one it stored. On 10 Dec the filter caught 377 of 377
  watchlist swaps in 30 sampled blocks (`filltax coverage`), at about 85 swap transactions a
  second.
- **Decoding** (`crates/filltax-decode`, no Solana SDK): legacy, v0 and v1 transactions, with
  inner instructions rebuilt into a call tree. A swap leg is any program invocation that moves
  one token in and another out, so every DEX, aggregator and prop AMM shows up without
  per-DEX code. Each pool's price before the trade comes from its vault balances or its own
  swap event (see "How a fill's cost is split").
- **The trader's side:** the signer's net change in every token (SOL and wSOL together,
  refundable rent left out), the route (straight to a DEX, Jupiter, DFlow, a trading bot or
  another program), and platform or bot fees paid on the way.
- **Landing cost:** the priority fee (the fee minus 5,000 lamports a signature) and tips, by
  landing service, from the tip accounts each service publishes (`data/tip_accounts.csv`, with
  a source link per row).
- **Sandwiches:** within one slot, a buy and a sell on the same pool by the same wallet, the
  sell returning more, with someone else's trade in between; the victim's loss is the
  front-run's price move.
- **JSON-RPC:** `getBlock` feeds `collect --source rpc-blocks`, the same pipeline without gRPC
  (how it runs locally); also pool account owners, and the real transactions the decoder is
  tested on. Every fill links to its transaction on Solscan.

## The web app

- **Check a trade** (`/`): pick a token (symbol or mint), a size in USD and buy or sell. It
  shows the median all-in cost of watchlist fills of about that size over the last 7 days, the
  p75 and p90, where the cost goes, the cheapest route and venue, how often fills got sandwiched
  and what that cost, and a slippage setting. Rules:
  - the size band is the narrowest of ×2, ×4 and ×10 around the size that has at least 30
    fills; failing that the ×10 band if it has 5, and otherwise all sizes, with a warning;
  - a cheapest route or venue is named only when at least two have 5 fills or more;
  - the slippage setting is p90 − p50 of fee + impact + sandwich loss on fully priced fills of
    that size, rounded up to 5 bps and at least 10 bps, and only from 20 fills. A quote already
    includes the typical fee and impact, so the tolerance covers the gap between a typical fill
    and a bad one.
- **Cost index** (`/index`): median all-in cost by size, route, DEX and hour of the day; the
  worst-priced tokens; every token's figures.
- **Routes and DEXes** (`/routes`): every token at once, by how fills were sent (straight to a
  DEX, Jupiter, DFlow, other programs) or by DEX, as median all-in cost within each size, with
  the cheapest marked, plus each one's averages over every size.
- **Token pages**, **fills** (filterable, each with its legs and a Solscan link),
  **sandwiches**, **cross-check** (`/trust`: how our capture and CoinGecko's trade feed
  agree), and **method**.

Headlines are medians; the split shows averages, since the averages of the parts add up to the
average total (the page shows both, and an (i) on each part says what it means). Groups with fewer than 5 fills show no median. CoinGecko figures carry
CoinGecko's or GeckoTerminal's attribution; the costs are labelled as computed by Fill Tax.

### The API

`filltax api` serves the web app and a read-only JSON API from ClickHouse's read-only user. It
listens on 127.0.0.1:8095 (`API_LISTEN`) and refuses a non-loopback address unless given
`--allow-non-loopback`; caches each answer for 15 minutes (`API_CACHE_S`), refreshing the pages'
default views and recently visited answers in the background, one at a time, so a visitor
rarely waits; runs at most four queries at a time; and makes no CoinGecko calls.

| Endpoint | Returns |
|---|---|
| `/api/health` | times of the latest block, fill, price poll and cost run, and the watchlist's date and size |
| `/api/check?token=&usd=&side=` | the pre-trade check |
| `/api/summary`, `/api/tokens` | totals, and figures per token |
| `/api/token/{mint}` | one token: its watchlist entry, latest CoinGecko price and figures |
| `/api/breakdown?by=size\|route\|dex\|hour\|side\|day` | figures per group |
| `/api/fills` | the fills behind any figure, paged and sorted |
| `/api/sandwiches` | sandwiches found: pool, attacker, front and back transactions, victims and their loss |
| `/api/crosscheck` | the daily cross-check per pool |

Filters, on every endpoint where they fit: `days` (1–30), `token`, `side`, `size`, `min_usd`,
`max_usd`, `route`, `dex`, `hour`, `sandwiched`, `unsplit`, `outliers=exclude|only|include`.

## Code layout

- `crates/filltax-decode`: turns a Solana transaction into swap legs and a fill summary. It has
  no network or database code. Legs are found generically, from the token and SOL movements
  under each program invocation, so new DEXes and prop AMMs show up without per-DEX code. It
  reads legacy, v0 and v1 transactions and is tested on real mainnet transactions
  (`crates/filltax-decode/tests/fixtures`).
- `crates/filltax-core`: settings, ClickHouse rows and access, the CoinGecko client, and the
  cost maths (`costs.rs`: sandwich detection and the split; `crosscheck.rs`). Every CoinGecko
  call is rate-limited, retried, checked against a monthly credit cap and recorded in
  `cg_calls`.
- `crates/filltax`: the `filltax` command, and the API (`src/api`).
- `web/`: the web app (Vue 3, Vite, Vuetify).
- `schema/`: ClickHouse tables. `deploy/`: ClickHouse config, systemd units (and a read-only
  check of their caps) and the nginx site. `docs/DEPLOY.md`: how to run it on a server.

## Run it locally

You need Rust 1.90+, either Docker or a ClickHouse server on localhost, and a CoinGecko API
key. A free [Demo key](https://www.coingecko.com/en/api/pricing) is enough for everything
below. No gRPC access is needed: blocks come from Solana's public JSON-RPC.

```sh
cp .env.example .env              # set CLICKHOUSE_PASSWORD, COINGECKO_API_KEY and COINGECKO_PLAN=demo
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
single poll are minutes away from the blocks; each fill records how far (`price_age_s`). A fill
is priced only from prices within three poll intervals of its block (3 hours on a Demo key,
3 minutes on a paid plan), so with a paid key run `poll` soon after `collect`. `crosscheck`
compares only CoinGecko trades in the blocks you collected: the busiest pools' last 300 trades
can all be newer than 20 blocks, and those rows then show n/a, with nothing to compare.

To browse them in the web app (Node 20+):

```sh
(cd web && npm ci --ignore-scripts && npm run build)
cargo run --release -- api                                                # http://127.0.0.1:8095
```

Set `CLICKHOUSE_READER_USER` and `CLICKHOUSE_READER_PASSWORD` to use the read-only user;
without them the API uses the writer's login, read-only. For work on the pages, run
`npm run dev` in `web/` beside the API: Vite serves on port 5173 and forwards `/api`.

### What needs a paid CoinGecko plan

| Command | Demo key (`COINGECKO_PLAN=demo`) | Paid plan (Analyst and up) |
|---|---|---|
| `check-coingecko` | ping and a price | also the key's usage (`/key`) |
| `poll` | 30 tokens per call; hourly by default, to stay within 10,000 credits a month | 100 tokens per call, every 60 s |
| `costs` | no CoinGecko calls; uses the stored prices | same |
| `crosscheck` | each pool's last 300 trades from the past 24 hours | same |
| `refresh` (the watchlist) | not available: it uses the pools and coins megafilters | yes |
| `credits --remote` | not available (`/key`) | yes |
| `collect`, `migrate`, `coverage`, `storage`, `fixture*`, `api` | no CoinGecko calls | same |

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
| `filltax api` | the read-only API and the web app, on 127.0.0.1:8095 |
| `filltax collect --source grpc` | capture watchlist swaps from a Yellowstone gRPC stream |
| `filltax collect --source rpc-blocks` | the same pipeline fed by JSON-RPC `getBlock` |
| `filltax check-grpc [--test-filter]` | connect, receive one transaction update, exit |
| `filltax check-clickhouse`, `check-coingecko` | connection checks |
| `filltax coverage --blocks N` | share of watchlist swaps the stream filter catches |
| `filltax credits [--remote]` | CoinGecko credits used this month |
| `filltax storage` | disk per table and a projection |
| `filltax fixture --program <id>` | save real transactions as decoder test fixtures |
| `filltax fixture-block [--slot N]` | save whole blocks' swap transactions as cost-split test blocks |

## Known issues

- **Outliers were 13% of the week's fills** (587,261 of 4.44 million in the 7 days to 15 Dec
  16:00 UTC), most of them from a surge of trading on 14 Dec; from 23:00 UTC that day to 15:43
  UTC on 15 Dec they were 4.5%. They are left out of medians, averages and rankings and listed
  on the Fills page. Three causes:
  - **a pool quoted in a token whose own price is off**: the venue gap goes beyond ±2,000 bps
    (on 14 Dec, BEAT and ZEC pools quoted in two tokens off the watchlist);
  - **a transaction that does more than the swap**: a coin's creator sweeping their PumpSwap
    creator fees in the same transaction as a buy. The fill is the signer's net change, so the
    swept fees make the buy look far cheaper than it was;
  - **dust**: on a swap worth cents, a normal priority fee comes to more than 2,000 bps.
- **Not split yet: Raydium LaunchLab, Meteora DBC, and Pump.fun curves quoted in a token other
  than SOL.** Their fills are shown as unsplit. In the 24 hours to 15 Dec 16:00 UTC they were
  0.67%, 0.12% and at most 3.65% of 4.0 million watchlist legs (the last counts every Pump.fun
  curve leg).
- When two wallets sign one transaction and trade the same pool (one buys, the other sells),
  the other signer's leg is counted in the fee payer's split. The total is right; fee + impact
  and the residual are off by the other leg.
- Some arbitrage round trips show a leg in reverse through a pool account the transaction only
  reads. These transactions are arb-like and left out of fills, but their legs are in
  `swap_legs`.
- Meteora DLMM pools run by the `meteora_dlmm_pro` program emit no swap event we read yet, so
  their fills are unsplit.
- Tokens on the CEX-listed list come from CoinGecko's coins megafilter, which gives no pool
  liquidity; their pages show none.

## Development

```sh
cargo test --workspace          # decoder invariants and pool prices on real transactions, the cost
                                # split and sandwich detection on whole mainnet blocks, parsers
cargo clippy --all-targets -- -D warnings
(cd web && npm run build)       # type-checks the web app, then builds it
scripts/check-secrets.sh        # before every commit
```

## License

MIT
