# Deploying Fill Tax on a Linux server

This guide covers the collector, the price poller, the daily watchlist refresh, the cost and
cross-check timers, and the read-only API that serves the web app. They run on one Linux host next to a ClickHouse server that listens on
localhost only. It assumes a systemd-based Debian or Ubuntu host that may also run other
services, and puts them first: everything Fill Tax runs, ClickHouse included, shares one
memory cap of 2.5 GB, never uses swap, and is the first thing the kernel kills if the host runs
short of memory (see "Memory" below).

Run each step on its own and check its output before going on.

## 0. Check the host

```sh
df -h / /var/lib /home          # room for data: about 3–10 GB a day of collection (see "Disk" below)
free -g                         # "available" at least 3 GB: Fill Tax and its ClickHouse are capped at 2.5 GB in all
stat -fc %T /sys/fs/cgroup      # cgroup2fs: the caps and the no-swap rule need cgroup v2
command -v choom                # util-linux; the build runs under it so the kernel kills it first
systemctl list-units --type=service | grep -i clickhouse   # an existing ClickHouse? stop and plan first
sudo ss -ltnp | grep -E ':(8123|19000|8095)\b'             # must print nothing: ClickHouse's HTTP and native ports, the API's port
rustc --version                 # 1.90 or newer (https://rustup.rs)
```

If a ClickHouse server already runs on the host for something else, don't follow steps 2 and 3:
create a database and the two users on that server instead, and change nothing else in its
config. If something already listens on 8123 or 19000, pick free ports and change
`CLICKHOUSE_URL` and `tcp_port` in `deploy/clickhouse/config.d/filltax.xml` to match.

## 1. Get the code and fill in `.env`

```sh
git clone https://github.com/Redacted-Capital/fill-tax.git && cd fill-tax
```

While the repository is private, give the host a read-only deploy key for it (GitHub: the
repository's Settings, Deploy keys, without write access) and clone over SSH with it:

```sh
ssh-keygen -t ed25519 -N '' -C 'fill-tax deploy key' -f ~/.ssh/filltax_deploy && cat ~/.ssh/filltax_deploy.pub
GIT_SSH_COMMAND='ssh -i ~/.ssh/filltax_deploy -o IdentitiesOnly=yes' git clone git@github.com:Redacted-Capital/fill-tax.git && cd fill-tax
git config core.sshCommand 'ssh -i ~/.ssh/filltax_deploy -o IdentitiesOnly=yes'    # so git pull uses it too
```

Then:

```sh
cp .env.example .env && chmod 600 .env
openssl rand -hex 24            # run twice: one password for the writer, one for the reader
```

Edit `.env` yourself and set `CLICKHOUSE_PASSWORD`, `CLICKHOUSE_READER_PASSWORD`,
`COINGECKO_API_KEY`, `GRPC_ENDPOINT` and `GRPC_X_TOKEN`. The file never leaves the host.

## 2. Put the ClickHouse config in place first

The package starts ClickHouse as soon as it is installed. With the config already in place, its
first start uses our ports, listens on localhost only and runs under the caps, inside
`filltax.slice`:

```sh
sudo install -m 0644 -t /etc/systemd/system deploy/systemd/filltax.slice
sudo install -d -m 0755 /etc/clickhouse-server/config.d /etc/systemd/system/clickhouse-server.service.d
sudo install -m 0644 -t /etc/clickhouse-server/config.d deploy/clickhouse/config.d/filltax.xml deploy/clickhouse/config.d/filltax-listen.xml
sudo install -m 0644 -t /etc/systemd/system/clickhouse-server.service.d deploy/clickhouse/clickhouse-server.service.d/filltax-limits.conf
```

What each file does:

- `filltax.slice`: the shared cap for everything Fill Tax runs (see "Memory" below).
- `filltax.xml`: moves the native protocol port from 9000 to 19000 (Fill Tax only uses HTTP on
  8123), caps server memory at 1 GiB with small caches, turns off the MySQL/Postgres/interserver
  ports, turns off most system log tables, and keeps the query log for 3 days.
- `filltax-listen.xml`: makes ClickHouse listen on 127.0.0.1 and ::1 only.
- `filltax-limits.conf`: a systemd drop-in that puts ClickHouse in `filltax.slice`, with
  `MemoryHigh=1536M`, `MemoryMax=1792M`, `OOMScoreAdjust=1000` and `CPUQuota=200%`, at lower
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
systemctl show clickhouse-server -p Slice -p MemoryMax -p OOMScoreAdjust -p CPUQuotaPerSecUSec
clickhouse-client --port 19000 --password --query "SELECT version()"   # admin access; asks for the default user's password
```

## 4. Build with capped resources

```sh
systemd-run --user --scope -q -p MemoryMax=1536M -p MemorySwapMax=0 -p CPUQuota=200% sh -c 'f=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/memory.max; echo "build cap: $(cat $f)"; [ "$(cat $f)" = 1610612736 ] && exec choom -n 1000 -- nice cargo build --release -j1'
```

One compiler at a time, capped, without swap and first in line for the kernel's OOM killer, so
the build can't push the host's other services out of memory. It first prints the cap it runs
under and builds only if that is 1536 MiB (`build cap: 1610612736`): where the user manager
can't set memory limits, it stops instead of building uncapped. If the cap is too small the
build stops with a "signal: 9" error and nothing else is touched; run it again later, or
build on another Linux machine of the same distribution and copy `target/release/filltax`
over.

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
| `filltax.slice` | the shared cap for all of the below (MemoryHigh 2G, no swap) | 2560M | 300% |
| `filltax-collector` | Yellowstone gRPC to ClickHouse, `Restart=always` | 512M | 100% |
| `filltax-poller` | CoinGecko prices every minute: the watchlist and the 100 most-swapped other tokens (about 6 credits a minute) | 128M | 25% |
| `filltax-refresh` + `.timer` | watchlist and pool list, daily at 03:10 UTC (about 380 credits) | 256M | 25% |
| `filltax-costs` + `.timer` | fill costs and sandwiches, every 10 minutes (last 20 minutes each run) | 384M | 50% |
| `filltax-crosscheck` + `.timer` | CoinGecko trade-feed check of 20 pools, daily at 04:20 UTC (20 credits) | 256M | 25% |
| `filltax-api` | read-only API and the web app on 127.0.0.1:8095 (step 8); no CoinGecko calls | 192M | 50% |
| `clickhouse-server` (drop-in) | database (MemoryHigh 1536M) | 1792M | 200% |

Every unit sets `OOMScoreAdjust=1000`. `deploy/check-caps.sh` (read-only) confirms each unit's
slice, memory cap and OOM score, as loaded and as running.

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
front of it. Answers are cached for 15 minutes (`API_CACHE_S`); an older answer is served at
once while it refreshes, and a background task keeps the pages' default views and recently
visited answers fresh, one at a time. At most four queries run at a time. It makes no
CoinGecko calls, so visitors spend no credits.

The web app is static files. Build them on another machine with Node 20+ and copy them over,
or build them on the host under the same memory cap as the Rust build (see "Updating", step 6).

```sh
(cd web && npm ci --ignore-scripts && npm run build) && scp -r web/dist <host>:<checkout>/web/   # on the build machine
sudo systemctl enable --now filltax-api.service
curl -s http://127.0.0.1:8095/api/health                # last block, price poll and cost run
```

The HTTPS proxy then forwards the site's hostname to `http://127.0.0.1:8095`.

### HTTPS with nginx behind Cloudflare

On a host where nginx already serves the domain over HTTPS (with a certificate for
`*.<domain>`, such as a Cloudflare Origin certificate), the site is one more nginx file:

```sh
deploy/nginx/install.sh filltax.example.com     # writes sites-available/zz-filltax.conf, runs nginx -t
sudo systemctl reload nginx                     # graceful: open connections finish
curl -sk --resolve filltax.example.com:443:127.0.0.1 https://filltax.example.com/api/health
```

`install.sh` reuses the certificate nginx already has and refuses one that doesn't cover the
hostname. It changes no other site. If `nginx -t` fails or reports a hostname clash, it puts
everything back as it was. It never reloads nginx itself. The file is named `zz-filltax.conf` so
it loads after the host's own sites: nginx makes the first server it loads on a port that port's
default, and this one must never answer for hostnames it doesn't name. It passes only GET and
HEAD, and limits each visitor (by Cloudflare's `CF-Connecting-IP`) to 10 API calls a second, with
bursts of 40.

Then add the hostname in Cloudflare's DNS as a proxied record pointing at the host, for example
a CNAME to the domain the host already serves.

## Memory

Fill Tax is built to run next to services that matter more, on a host with little memory to
spare, so:

- **One cap for everything.** The services, the timers and the ClickHouse server all run in
  `filltax.slice`: at most 2.5 GB in all (`MemoryMax=2560M`); above 2 GB (`MemoryHigh`) the
  kernel slows them and drops their caches first. Each unit has its own smaller cap inside that.
- **No swap.** `MemorySwapMax=0` on the slice, so Fill Tax never takes swap the host's other
  services may need.
- **First to go.** Every Fill Tax process, and ClickHouse (`oom_score` in `filltax.xml` and the
  drop-in), has `OOMScoreAdjust=1000`. If the whole host runs out of memory, the kernel kills a
  Fill Tax process, never a bigger one elsewhere. The services restart on their own.
- **A small ClickHouse.** 1 GiB for the server, small caches, two threads and 400–600 MB per
  query (users' profiles in `make-users.sh`); bigger group-bys and sorts spill to disk.

To see what it uses:

```sh
systemctl status filltax.slice | grep -E 'Memory|Tasks'   # all of Fill Tax together
systemd-cgtop -m -1 --depth=2 | grep -E 'filltax|Path'     # each unit
```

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

Run these one at a time from the checkout, checking each output before the next. Skip a step
when its part of the repo didn't change: `git pull` lists the files.

1. Get the code. The last line names the commit you're now on:

   ```sh
   cd ~/repos/fill-tax && git pull && git log --oneline -1
   ```

2. When `crates/` or `Cargo.*` changed, build under the cap (about 2 to 3 minutes). It first
   prints `build cap: 1610612736` and ends with `Finished`. Running services keep the binary they
   started with until they're restarted:

   ```sh
   cd ~/repos/fill-tax && systemd-run --user --scope -q -p MemoryMax=1536M -p MemorySwapMax=0 -p CPUQuota=200% sh -c 'f=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/memory.max; echo "build cap: $(cat $f)"; [ "$(cat $f)" = 1610612736 ] && exec choom -n 1000 -- nice cargo build --release -j1'
   ```

3. When `deploy/clickhouse/` changed, install what changed, then restart ClickHouse with the
   collector stopped (it resumes a little before the last slot it stored):
   - `config.d/*.xml`:
     `sudo install -m 0644 -t /etc/clickhouse-server/config.d deploy/clickhouse/config.d/filltax.xml deploy/clickhouse/config.d/filltax-listen.xml`
   - `clickhouse-server.service.d/filltax-limits.conf`:
     `sudo install -m 0644 -t /etc/systemd/system/clickhouse-server.service.d deploy/clickhouse/clickhouse-server.service.d/filltax-limits.conf && sudo systemctl daemon-reload`
   - `make-users.sh`: `deploy/clickhouse/make-users.sh .env`

   ```sh
   sudo systemctl stop filltax-collector && sudo systemctl restart clickhouse-server && sudo systemctl start filltax-collector
   sudo ss -ltnp | grep clickhouse && target/release/filltax check-clickhouse   # 127.0.0.1 and [::1] only
   ```

4. When `schema/` changed: `target/release/filltax migrate`.
5. When `deploy/systemd/` changed, install the units, then restart the running ones whose file
   changed (a slice or memory cap usually applies at the reload, but `OOMScoreAdjust` and
   `Slice` only when the process restarts):

   ```sh
   deploy/systemd/install.sh
   sudo systemctl restart filltax-<name>.service      # each of collector, poller, api whose file changed
   sudo systemctl restart filltax-<name>.timer        # each changed timer, so its new schedule applies
   ```

   The costs, refresh and cross-check services are started by their timers and pick up their
   new files at their next run. Step 8's `check-caps.sh` shows anything still on its old caps.

6. When `web/` changed, build the web app under the same cap as the Rust build (the type check
   takes about 1 GB). It first prints `build cap: 1610612736` and ends with `✓ built in …s`:

   ```sh
   cd ~/repos/fill-tax/web && systemd-run --user --scope -q -p MemoryMax=1536M -p MemorySwapMax=0 -p CPUQuota=200% sh -c 'f=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/memory.max; echo "build cap: $(cat $f)"; [ "$(cat $f)" = 1610612736 ] && choom -n 1000 -- nice npm run build 2>&1 | tail -3'
   ```

   When `web/package*.json` changed, run the same command with `npm ci --ignore-scripts` in
   place of `npm run build` first. Or build on another machine and copy it over:
   `(cd web && npm run build) && scp -r web/dist <host>:repos/fill-tax/web/`.

   The API serves `web/dist` from disk, so the new pages are live as soon as this finishes, and
   no restart is needed for them. A build keeps the previous builds' files in `web/dist/assets`,
   so pages opened before it keep working; they're small, but `rm -rf web/dist` before a build
   clears them if they ever pile up.

7. Restart only the services whose code changed:
   - the API (`crates/filltax/src/api/`) or the outlier rule in `filltax-core/src/costs.rs`:
     `sudo systemctl restart filltax-api`
   - the collector or the decoders (`cmd/grpc.rs`, `cmd/pipeline.rs`, `crates/filltax-decode/`):
     `sudo systemctl restart filltax-collector`
   - the poller (`cmd/poll.rs`, the CoinGecko client): `sudo systemctl restart filltax-poller`

   The costs, refresh and cross-check timers run the new binary at their next run on their own.

8. Check that the services run, and that everything Fill Tax runs, ClickHouse included, is in
   `filltax.slice` with the caps its files set. `check-caps.sh` is read-only, needs no sudo,
   shows loaded and live values, and ends with `all caps in place`:

   ```sh
   cd ~/repos/fill-tax && systemctl is-active filltax-collector filltax-poller filltax-api && curl -s http://127.0.0.1:8095/api/health && echo && deploy/check-caps.sh
   ```

   Then open https://filltax.mev.live.

To recompute costs after a change to the cost maths, run
`filltax costs --from <unix seconds> --minutes <span>`. Newer rows replace older ones.
