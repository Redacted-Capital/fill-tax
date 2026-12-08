-- Phase 1 tables: what the collector, the price poller and the daily refresh write.
-- `filltax migrate` runs every file in schema/ in order. Each statement is idempotent.
-- Times are UTC. Pubkeys and mints are base58 strings. Amounts are raw integer units.

-- Compact transaction blobs (filltax-decode `compact` format), so swaps can be re-decoded
-- when the decoders improve. Arb-like transactions are not kept. Old days are dropped
-- whole (`ttl_only_drop_parts`); `migrate` sets the TTL from RAW_TTL_DAYS.
CREATE TABLE IF NOT EXISTS raw_tx
(
    block_time   DateTime('UTC'),
    slot         UInt64,
    tx_index     UInt32,
    signature    FixedString(64),  -- raw bytes, base58Encode(signature) gives the text
    received_at  DateTime64(3, 'UTC'),
    version      UInt8,
    format       UInt8,
    blob         String CODEC(ZSTD(3))
)
ENGINE = ReplacingMergeTree
PARTITION BY toDate(block_time)
ORDER BY (slot, tx_index)
TTL block_time + INTERVAL {raw_ttl_days} DAY
SETTINGS ttl_only_drop_parts = 1;

-- One row per captured transaction: who traded, fees, landing, route and net deltas.
CREATE TABLE IF NOT EXISTS txs
(
    block_time        DateTime('UTC'),
    slot              UInt64,
    tx_index          UInt32,
    signature         FixedString(64),  -- raw bytes, base58Encode(signature) gives the text
    decoder_version   UInt16,
    version           UInt8,
    fee_payer         String,           -- empty when it is the trader
    trader            String,
    signatures        UInt16,
    fee               UInt64,
    priority_fee      UInt64,
    cu_limit          Nullable(UInt32),
    cu_price_micro    Nullable(UInt64),
    cu_used           Nullable(UInt64),
    tip_lamports      UInt64,
    tip_service       LowCardinality(String),
    sol_out_to        Array(String),
    sol_out_amount    Array(UInt64),
    platform_fee_mint   Array(String),
    platform_fee_to     Array(String),
    platform_fee_amount Array(UInt64),
    top_program       String,
    route             LowCardinality(String),
    n_legs            UInt8,
    delta_mints       Array(String),
    delta_amounts     Array(Int128),
    sol_raw_delta     Int64,
    rent_net          Int64,
    watch_mints       Array(String),
    arb_like          Bool,
    logs_truncated    Bool,
    raw_stored        Bool,
    received_at       DateTime64(3, 'UTC')
)
ENGINE = ReplacingMergeTree(decoder_version)
PARTITION BY toDate(block_time)
ORDER BY (slot, tx_index);

-- One row per swap leg. Ordered by pool so same-slot sandwiches are a range scan. The
-- signature and trader are in txs: join on (slot, tx_index).
CREATE TABLE IF NOT EXISTS swap_legs
(
    block_time        DateTime('UTC'),
    slot              UInt64,
    tx_index          UInt32,
    leg_idx           UInt8,
    decoder_version   UInt16,
    ord               UInt16,
    top               UInt8,
    depth             UInt8,
    program           String,
    caller            String,
    dex               LowCardinality(String),
    pool              String,
    pool_is_authority Bool,
    user              String,
    mint_in           String,
    mint_out          String,
    amount_in         UInt64,
    amount_in_total   UInt64,
    amount_out        UInt64,
    fee_out           UInt64,
    decimals_in       UInt8,
    decimals_out      UInt8,
    vault_in          String,
    vault_out         String,
    vault_in_before   Nullable(UInt64),
    vault_out_before  Nullable(UInt64),
    price_before      Nullable(Float64),
    price_source      LowCardinality(String),
    implicit_sol      Bool,
    arb_like          Bool,
    INDEX idx_mint_in mint_in TYPE bloom_filter GRANULARITY 4,
    INDEX idx_mint_out mint_out TYPE bloom_filter GRANULARITY 4
)
ENGINE = ReplacingMergeTree(decoder_version)
PARTITION BY toDate(block_time)
ORDER BY (pool, slot, tx_index, leg_idx);

-- Block times from the stream's blocks_meta (or getBlock).
CREATE TABLE IF NOT EXISTS blocks
(
    slot          UInt64,
    block_time    DateTime('UTC'),
    block_height  Nullable(UInt64),
    parent_slot   UInt64,
    tx_count      UInt64
)
ENGINE = ReplacingMergeTree
PARTITION BY toYYYYMM(block_time)
ORDER BY slot;

-- CoinGecko prices polled every minute. source: onchain (GeckoTerminal token price) or
-- simple (CoinGecko's exchange-wide /simple/price).
CREATE TABLE IF NOT EXISTS prices
(
    ts         DateTime('UTC'),
    mint       String,
    cg_id      String,
    price_usd  Float64,
    source     LowCardinality(String)
)
ENGINE = ReplacingMergeTree
PARTITION BY toYYYYMM(ts)
ORDER BY (mint, source, ts);

-- The watchlist as built by each `filltax refresh`. The collector uses the latest as_of.
CREATE TABLE IF NOT EXISTS watchlist
(
    as_of          DateTime('UTC'),
    mint           String,
    symbol         String,
    name           String,
    cg_id          String,
    grp            LowCardinality(String),
    liquidity_usd  Float64,
    volume_24h_usd Float64,
    gt_score       Nullable(Float64),
    top_pool       String,
    decimals       Nullable(UInt8)
)
ENGINE = ReplacingMergeTree
ORDER BY (as_of, mint);

-- Pools of watchlist tokens. `subscribed` marks the pools added to the stream filter because
-- their swap instructions don't list the mint.
CREATE TABLE IF NOT EXISTS watch_pools
(
    as_of          DateTime('UTC'),
    pool           String,
    cg_dex         LowCardinality(String),
    program        String,
    dex            LowCardinality(String),
    base_mint      String,
    quote_mint     String,
    reserve_usd    Float64,
    volume_24h_usd Float64,
    mint_in_ix     Nullable(Bool),
    subscribed     Bool
)
ENGINE = ReplacingMergeTree
ORDER BY (as_of, pool);

-- Every CoinGecko API call, for the credit count (`filltax credits`).
CREATE TABLE IF NOT EXISTS cg_calls
(
    ts        DateTime64(3, 'UTC'),
    endpoint  LowCardinality(String),
    status    UInt16,
    credits   UInt8,
    ms        UInt32,
    caller    LowCardinality(String)
)
ENGINE = MergeTree
PARTITION BY toYYYYMM(ts)
ORDER BY ts;

-- Collector health, one row per minute.
CREATE TABLE IF NOT EXISTS collector_stats
(
    minute           DateTime('UTC'),
    source           LowCardinality(String),
    txs              UInt32,
    legs             UInt32,
    arb_like         UInt32,
    raw_rows         UInt32,
    raw_bytes        UInt64,
    decode_errors    UInt32,
    last_slot        UInt64,
    lag_s            Int64,
    filter_accounts  UInt16,
    reconnects       UInt16,
    raw_paused       Bool,
    halted           Bool
)
ENGINE = MergeTree
PARTITION BY toYYYYMM(minute)
ORDER BY minute;

-- Landing services' published tip accounts (data/tip_accounts.csv, reloaded by migrate).
CREATE TABLE IF NOT EXISTS tip_accounts
(
    account     String,
    service     LowCardinality(String),
    source_url  String
)
ENGINE = ReplacingMergeTree
ORDER BY account;
