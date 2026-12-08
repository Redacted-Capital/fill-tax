# Deploying Fill Tax on a Linux server

This guide covers the collector, the price poller, the daily watchlist refresh, and the cost and
cross-check timers. They run on one Linux host next to a ClickHouse server that listens on
localhost only. It assumes a systemd-based Debian or Ubuntu host that may also run other
services: every Fill Tax process has a memory and CPU cap, and ClickHouse does too.

Run each step on its own and check its output before going on.

## 0. Check the host

```sh
df -h / /var/lib /home          # room for data: 11–23 GB a day of collection (see "Disk" below)
free -g                         # ClickHouse is capped at 5 GB, Fill Tax services at ~1.5 GB
systemctl list-units --type=service | grep -i clickhouse   # an existing ClickHouse? stop and plan first
sudo ss -ltnp | grep -E ':(8123|19000)\b'                  # must print nothing: ClickHouse's HTTP and native ports
rustc --version                 # 1.90 or newer (https://rustup.rs)
```

If a ClickHouse server already runs on the host for something else, don't follow steps 2 and 3:
create a database and the two users on that server instead, and change nothing else in its
config. If something already listens on 8123 or 19000, pick free ports and change
`CLICKHOUSE_URL` and `tcp_port` in `deploy/clickhouse/config.d/filltax.xml` to match.

## 1. Get the code and fill in `.env`

```sh
git clone https://github.com/Redacted-Capital/fill-tax.git && cd fill-tax
cp env.example .env && chmod 600 .env
openssl rand -hex 24            # run twice: one password for the writer, one for the reader
```

Edit `.env` yourself and set `CLICKHOUSE_PASSWORD`, `CLICKHOUSE_READER_PASSWORD`,
`COINGECKO_API_KEY`, `GRPC_ENDPOINT` and `GRPC_X_TOKEN`. The file never leaves the host.

## 2. Put the ClickHouse config in place first

The package starts ClickHouse as soon as it is installed. With the config already in place, its
first start uses our ports, listens on localhost only and runs under the caps:

```sh
sudo install -d -m 0755 /etc/clickhouse-server/config.d /etc/systemd/system/clickhouse-server.service.d
sudo install -m 0644 -t /etc/clickhouse-server/config.d deploy/clickhouse/config.d/filltax.xml deploy/clickhouse/config.d/filltax-listen.xml
sudo install -m 0644 -t /etc/systemd/system/clickhouse-server.service.d deploy/clickhouse/clickhouse-server.service.d/filltax-limits.conf
```

What each file does:

- `filltax.xml`: moves the native protocol port from 9000 to 19000 (Fill Tax only uses HTTP on
  8123), caps server memory at 4 GiB, turns off the MySQL/Postgres/interserver ports, turns
  off most system log tables, and keeps the query log for 3 days.
- `filltax-listen.xml`: makes ClickHouse listen on 127.0.0.1 and ::1 only.
- `filltax-limits.conf`: a systemd drop-in with `MemoryMax=5G` and `CPUQuota=200%`, at lower
  CPU and IO priority.

## 3. Install ClickHouse 26.8 LTS

From ClickHouse's official apt repository, pinned to the version the project is tested with:

```sh
sudo apt-get install -y apt-transport-https ca-certificates curl gnupg
curl -fsSL 'https://packages.clickhouse.com/rpm/lts/repodata/repomd.xml.key' | sudo gpg --dearmor -o /usr/share/keyrings/clickhouse-keyring.gpg
echo "deb [signed-by=/usr/share/keyrings/clickhouse-keyring.gpg arch=$(dpkg --print-architecture)] https://packages.clickhouse.com/deb lts main" | sudo tee /etc/apt/sources.list.d/clickhouse.list
sudo apt-get update
sudo apt-get install -y clickhouse-server=26.8.54.12 clickhouse-client=26.8.54.12 clickhouse-common-static=26.8.54.12
sudo apt-mark hold clickhouse-server clickhouse-client clickhouse-common-static
```

The installer asks for a password for ClickHouse's `default` (admin) user: set one. If it asks
whether to replace a file in `/etc/clickhouse-server`, keep yours.

Then create the Fill Tax users and restart with everything loaded:

```sh
deploy/clickhouse/make-users.sh .env
sudo systemctl daemon-reload && sudo systemctl enable clickhouse-server && sudo systemctl restart clickhouse-server
```

`make-users.sh` writes `users.d/filltax-users.xml` with two users, using SHA-256 hashes of the
`.env` passwords. `filltax_writer` gets only its database and the two system tables the disk
guard reads. `filltax_reader` is read-only.

Check that it listens on localhost only and that the caps are in place:

```sh
sudo ss -ltnp | grep clickhouse          # only 127.0.0.1 and [::1], ports 8123 and 19000
systemctl show clickhouse-server -p MemoryMax -p CPUQuotaPerSecUSec
clickhouse-client --port 19000 --password --query "SELECT version()"   # admin access; asks for the default user's password
```

## 4. Build with capped resources

```sh
systemd-run --user --scope -p CPUQuota=200% -p MemoryMax=6G nice cargo build --release -j2
```

The cap keeps the build from starving other services on the host.

## 5. Create the tables and check the connections

```sh
target/release/filltax migrate
target/release/filltax check-clickhouse
target/release/filltax check-grpc --test-filter     # one update from two busy DEX programs, then exits
target/release/filltax check-coingecko              # plan and key; uses 2 credits
target/release/filltax refresh                      # builds the watchlist; a few hundred credits
target/release/filltax check-grpc                   # the real filter; fails clearly if the provider rejects it
target/release/filltax coverage --blocks 30         # share of watchlist swaps the filter catches
```

## 6. Install and start the services

```sh
deploy/systemd/install.sh
sudo systemctl enable --now filltax-poller.service filltax-refresh.timer filltax-collector.service
journalctl -u filltax-collector -f                  # a "minute" line every minute
# once prices and swaps are flowing (after ~15 minutes):
target/release/filltax costs --minutes 15           # fills priced, sandwiches, skipped by reason
sudo systemctl enable --now filltax-costs.timer filltax-crosscheck.timer
```

| Unit | What | MemoryMax | CPUQuota |
|---|---|---|---|
| `filltax-collector` | Yellowstone gRPC to ClickHouse, `Restart=always` | 1G | 100% |
| `filltax-poller` | CoinGecko prices every minute | 256M | 25% |
| `filltax-refresh` + `.timer` | watchlist and pool list, daily at 03:10 UTC | 256M | 25% |
| `filltax-costs` + `.timer` | fill costs and sandwiches, every 10 minutes (last 20 minutes each run) | 512M | 50% |
| `filltax-crosscheck` + `.timer` | CoinGecko trade-feed check of 20 pools, daily at 04:20 UTC (20 credits) | 256M | 25% |
| `clickhouse-server` (drop-in) | database | 5G | 200% |

## 7. After an hour: set the raw retention

```sh
target/release/filltax storage
df -h /var/lib/clickhouse
```

Set `RAW_TTL_DAYS` in `.env` from the measured GB per day and the free disk, then apply it:

```sh
target/release/filltax migrate
```

The collector also guards the disk itself. Below `RAW_PAUSE_FREE_GB` free it stops storing raw
transactions, and below `HALT_FREE_GB` it stops inserting.

## Disk

Measured on 4 Dec 2026 on 2,403 swap transactions: every DEX swap in 30 consecutive mainnet
blocks, stored by `collect --source rpc-blocks --all` into ClickHouse 26.8, after
`OPTIMIZE ... FINAL`. A sample this small compresses a little worse than the full stream will,
so treat these as upper bounds. The rate is an assumption, 150 watchlist swap transactions a
second (100–200 in the plan's samples). `collector_stats` gives the real rate after the first
hour, and `filltax storage` prints bytes per row and GB per day from the real data.

| Table | Bytes per transaction | GB per day at 150 tx/s | Share |
|---|---|---|---|
| `raw_tx`: compact raw copy, kept for re-decoding (arb-like transactions skipped: 13% here) | 724 | 9.4 | 55% |
| `txs`: one decoded row per transaction | 233 | 3.0 | 18% |
| `swap_legs`: 1.45 legs per transaction × 240 bytes | 348 | 4.5 | 27% |
| **Total** | **1,305** | **16.9** (11–23 at 100–200 tx/s) | |

Disk used by judging day, for D days of collection:
`D × 7.5 GB` of decoded rows, plus `min(D, RAW_TTL_DAYS) × 9.4 GB` of raw copies, plus about
20% headroom for merges. At 150 tx/s and D = 16:

| `RAW_TTL_DAYS` | Raw | Decoded | Total | With 20% headroom |
|---|---|---|---|---|
| 30 (default) | 150 GB | 120 GB | 270 GB | 325 GB |
| 14 | 132 GB | 120 GB | 252 GB | 302 GB |
| 7 | 66 GB | 120 GB | 186 GB | 223 GB |
| 3 | 28 GB | 120 GB | 148 GB | 178 GB |

Where the bytes go: the raw blob is 733 bytes a row. The signature is stored in all three tables
(294 bytes a transaction, 22% of the total). The trader, fee payer and token-account owner
public keys come next.

Ways to cut it, with savings measured on the same sample:

1. **Shorter raw retention**: set `RAW_TTL_DAYS` and run `filltax migrate`; no code change.
   Raw copies are 55% of each day's growth. At 7 days they level off at about 66 GB.
2. **Raw only for what isn't priced yet** (small code change): 76% of transactions had every
   leg on a known DEX with a pool price. Keeping raw only for the rest cuts raw by 76%
   (−7.1 GB a day). The cost: if a decoder bug turns up in a priced DEX, those transactions
   can't be re-decoded.
3. **No raw for dust trades** (small code change): 30% of transactions moved less than about
   $1 on their SOL or USDC side (under 0.015 SOL or 1 USDC). Skipping their raw copies cuts
   raw by 30% (−2.8 GB a day). Their decoded rows stay.
4. **No signature in `swap_legs`** (schema change; join to `txs` on slot and transaction
   index): −116 bytes a transaction (−1.5 GB a day).
5. **Signatures as binary `FixedString(64)` instead of base58 text** (schema change): 89 → 64
   bytes per copy (−0.6 GB a day across `txs` and `raw_tx`).
6. **No duplicated keys** (schema change): drop `trader` from `swap_legs` (−36 bytes), and
   store `fee_payer` only when it differs from `trader` (it matched in 98% of transactions;
   −34 bytes). Together −0.9 GB a day.
7. **Higher compression on the raw blob**: ZSTD(9) saves 5% of the blob, and ZSTD(19) saves
   9% at much higher merge CPU. Not worth it.

Schema changes (4–6) are cheapest before the first deploy. With 1 (7 days) and 3–6, a day
takes about 4.8 GB of decoded rows plus 6.4 GB of raw, and judging day needs about 120 GB
plus headroom.

## Updating

```sh
git pull
systemd-run --user --scope -p CPUQuota=200% -p MemoryMax=6G nice cargo build --release -j2
target/release/filltax migrate
sudo systemctl restart filltax-collector filltax-poller
```

The costs and cross-check timers pick up the new binary on their next run. To recompute
costs after a cost-maths change, run `filltax costs --from <unix seconds> --minutes <span>`;
newer rows replace older ones.
