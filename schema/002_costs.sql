-- Phase 2: pool prices after each swap, and the cost tables. Idempotent like 001.

ALTER TABLE swap_legs ADD COLUMN IF NOT EXISTS price_after Nullable(Float64) AFTER price_before;

-- One row per trader fill (and per sandwich front/back-run, marked by role): what it cost
-- against CoinGecko's price, in basis points of the given side's USD value, split four ways.
-- total_bps = venue_gap_bps + fee_impact_bps + sandwich_bps + unsplit_bps + residual_bps;
-- landing_bps comes on top.
CREATE TABLE IF NOT EXISTS fill_costs
(
    block_time        DateTime('UTC'),
    slot              UInt64,
    tx_index          UInt32,
    signature         String,
    cost_version      UInt16,
    computed_at       DateTime('UTC'),
    trader            String,
    role              LowCardinality(String),
    token             String,
    side              LowCardinality(String),
    mint_given        String,
    mint_received     String,
    amount_given      Float64,
    amount_received   Float64,
    notional_usd      Float64,
    route             LowCardinality(String),
    dexes             Array(LowCardinality(String)),
    pools             Array(String),
    n_legs            UInt8,
    unpriced_legs     UInt8,
    sandwiched        Bool,
    total_bps         Float64,
    venue_gap_bps     Float64,
    fee_impact_bps    Float64,
    platform_fee_bps  Float64,
    sandwich_bps      Float64,
    unsplit_bps       Float64,
    residual_bps      Float64,
    landing_bps       Nullable(Float64),
    priority_fee      UInt64,
    tip_lamports      UInt64,
    tip_service       LowCardinality(String),
    base_fee          UInt64,
    price_age_s       UInt32,
    INDEX idx_trader trader TYPE bloom_filter GRANULARITY 4
)
ENGINE = ReplacingMergeTree(computed_at)
PARTITION BY toYYYYMM(block_time)
ORDER BY (token, slot, tx_index);

-- Same-slot sandwiches: a front-run and a back-run by the same actor on the same pool, with
-- at least one victim trading in the front-run's direction between them.
CREATE TABLE IF NOT EXISTS sandwiches
(
    block_time         DateTime('UTC'),
    slot               UInt64,
    pool               String,
    dex                LowCardinality(String),
    attacker           String,
    front_tx_index     UInt32,
    front_signature    String,
    back_tx_index      UInt32,
    back_signature     String,
    victim_tx_index    Array(UInt32),
    victim_signatures  Array(String),
    mint_in            String,
    mint_out           String,
    front_in           UInt64,
    front_out          UInt64,
    back_in            UInt64,
    back_out           UInt64,
    front_move_bps     Nullable(Float64),
    victim_loss_usd    Nullable(Float64),
    computed_at        DateTime('UTC')
)
ENGINE = ReplacingMergeTree(computed_at)
PARTITION BY toYYYYMM(block_time)
ORDER BY (slot, pool, front_tx_index);

-- Daily check of our capture against CoinGecko's trade feed for a sample of pools.
CREATE TABLE IF NOT EXISTS cross_check_daily
(
    day                    Date,
    pool                   String,
    dex                    LowCardinality(String),
    window_start           DateTime('UTC'),
    window_end             DateTime('UTC'),
    cg_trades              UInt32,
    cg_matched             UInt32,
    our_legs               UInt32,
    our_matched            UInt32,
    amount_gap_bps_median  Nullable(Float64),
    amount_gap_bps_p90     Nullable(Float64),
    plan                   LowCardinality(String),
    checked_at             DateTime('UTC')
)
ENGINE = ReplacingMergeTree(checked_at)
ORDER BY (day, pool);
