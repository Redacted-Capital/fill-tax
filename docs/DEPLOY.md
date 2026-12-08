# Deploying Fill Tax on a Linux server

This guide covers the collector, the price poller, the daily watchlist refresh, the cost and
cross-check timers, and the read-only API that serves the web app. They run on one Linux host next to a ClickHouse server that listens on
localhost only. It assumes a systemd-based Debian or Ubuntu host that may also run other
services: every Fill Tax process has a memory and CPU cap, and ClickHouse does too.

Run each step on its own and check its output before going on.

## 0. Check the host

```sh
df -h / /var/lib /home          # room for data: about 3–10 GB a day of collection (see "Disk" below)
free -g                         # ClickHouse is capped at 5 GB, Fill Tax services at ~1.5 GB
systemctl list-units --type=service | grep -i clickhouse   # an existing ClickHouse? stop and plan first
sudo ss -ltnp | grep -E ':(8123|19000|8095)\b'             # must print nothing: ClickHouse's HTTP and native ports, the API's port
rustc --version                 # 1.90 or newer (https://rustup.rs)
node --version                  # 20 or newer builds the web app here; without it, build it elsewhere (step 8)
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
| `filltax-poller` | CoinGecko prices every minute: the watchlist and the 100 most-swapped other tokens (about 6 credits a minute) | 256M | 25% |
| `filltax-refresh` + `.timer` | watchlist and pool list, daily at 03:10 UTC (about 380 credits) | 256M | 25% |
| `filltax-costs` + `.timer` | fill costs and sandwiches, every 10 minutes (last 20 minutes each run) | 512M | 50% |
| `filltax-crosscheck` + `.timer` | CoinGecko trade-feed check of 20 pools, daily at 04:20 UTC (20 credits) | 256M | 25% |
| `filltax-api` | read-only API and the web app on 127.0.0.1:8095 (step 8); no CoinGecko calls | 256M | 50% |
| `clickhouse-server` (drop-in) | database | 5G | 200% |

## 7. After an hour: set the raw retention

```sh
target/release/filltax storage
df -h /var/lib/clickhouse
```

Set `RAW_TTL_DAYS` (and, to keep raw copies only of transactions with an unpriced leg,
`RAW_KEEP=unpriced`) in `.env` from the measured GB per day, the free disk and the table in
"Disk" below. `RAW_KEEP` takes effect when the collector restarts
(`sudo systemctl restart filltax-collector`); the TTL is applied by:

```sh
target/release/filltax migrate
```

The collector also guards the disk itself. Below `RAW_PAUSE_FREE_GB` free it stops storing raw
transactions, and below `HALT_FREE_GB` it stops inserting.

## 8. The API and the web app

The API reads ClickHouse as the read-only user (`CLICKHOUSE_READER_USER`) and serves the built
web app from `web/dist`. It listens on a loopback address only (`API_LISTEN`, default
`127.0.0.1:8095`) and refuses anything else, so it is reached only through the HTTPS proxy in
front of it. Responses are cached for a minute (`API_CACHE_S`) and at most four queries run at a
time. It makes no CoinGecko calls, so visitors spend no credits.

```sh
(cd web && npm ci --ignore-scripts && npm run build)    # writes web/dist
sudo systemctl enable --now filltax-api.service
curl -s http://127.0.0.1:8095/api/health                # last block, price poll and cost run
```

Without Node on the host, run `cd web && npm ci && npm run build` on another machine and copy
`web/dist` into the checkout's `web/` folder. The HTTPS proxy then forwards the site's hostname
to `http://127.0.0.1:8095`.

## Disk

Measured on 8 Dec 2026 on 1,013 watchlist swap transactions: two runs of 40 consecutive
mainnet blocks through the real stream filter (313 watchlist tokens and 687 pools;
`collect --source rpc-blocks` applies the same account filter as gRPC), stored in ClickHouse
26.8 and merged into wide parts. A sample this small compresses worse than the full stream will,
so treat the sizes as upper bounds.

**Rate**: 527 and 486 swap transactions in the two runs of about 8.5 s each, so about **60 a
second**, well under the 100–200 the plan assumed. `collector_stats` gives the real rate after
the first hour.

| Table | Bytes per transaction | GB per day at 60 tx/s | Share |
|---|---|---|---|
| `raw_tx`: compact raw copy (926 bytes; arb-like transactions get none, 34% here) | 610 | 3.2 | 58% |
| `txs`: one decoded row per transaction | 192 | 1.0 | 18% |
| `swap_legs`: 1.93 legs per transaction × 133 bytes | 257 | 1.3 | 24% |
| **Total** | **1,059** | **5.5** | |

The schema changes from the 4 Dec list are in: no signature or trader in `swap_legs` (join to
`txs` on slot and transaction index), signatures stored as 64 raw bytes, and `fee_payer` empty
when it is the trader. A leg now takes 133 bytes instead of 240.

Disk used by judging day, for D days of collection:
`D × 2.3 GB` of decoded rows, plus `min(D, RAW_TTL_DAYS) × 3.2 GB` of raw copies (× 0.22 with
`RAW_KEEP=unpriced`), plus about 20% headroom for merges. At 60 tx/s and D = 14:

| `RAW_TTL_DAYS` | `RAW_KEEP` | Raw | Decoded | Total | With 20% headroom |
|---|---|---|---|---|---|
| 30 (default) | all | 45 GB | 32 GB | 77 GB | 92 GB |
| 7 | all | 22 GB | 32 GB | 55 GB | 66 GB |
| 30 | unpriced | 10 GB | 32 GB | 42 GB | 50 GB |
| 7 | unpriced | 5 GB | 32 GB | 37 GB | 45 GB |

At 100 tx/s, multiply by 1.7.

Ways to cut it further:

1. **Shorter raw retention**: set `RAW_TTL_DAYS` and run `filltax migrate`.
2. **Raw only for what isn't priced yet**: set `RAW_KEEP=unpriced` and restart the collector.
   In the sample, 146 of 668 raw copies had a leg without a pool price (22%); the rest are
   skipped. The cost: if a decoder bug turns up in a priced DEX, those transactions can't be
   re-decoded, only fixed going forward.
3. **No raw for dust trades** (not built): 30% of transactions on 4 Dec moved less than about
   $1 on their SOL or USDC side.
4. **Higher compression on the raw blob**: ZSTD(9) saved 5% of the blob on 4 Dec, ZSTD(19) 9%,
   at much higher merge CPU. Not worth it.

## Updating

```sh
git pull
systemd-run --user --scope -p CPUQuota=200% -p MemoryMax=6G nice cargo build --release -j2
target/release/filltax migrate
(cd web && npm ci --ignore-scripts && npm run build)
sudo systemctl restart filltax-collector filltax-poller filltax-api
```

The costs and cross-check timers pick up the new binary on their next run. To recompute
costs after a cost-maths change, run `filltax costs --from <unix seconds> --minutes <span>`;
newer rows replace older ones.
