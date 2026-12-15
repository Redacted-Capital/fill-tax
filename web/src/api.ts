// Typed access to the Fill Tax API (`filltax api`). Every number the app shows comes from here;
// a value the API can't compute arrives as null and is shown as "n/a", never filled in.

export type N = number | null

export interface Agg {
  key: string
  fills: number
  volume_usd: number
  traders: number
  /** total cost, bps: p50, p75, p90 */
  total_q: N[]
  /** total cost plus landing, bps: p50, p75, p90 */
  all_in_q: N[]
  avg_total: N
  avg_all_in: N
  avg_venue_gap: N
  avg_fee_impact: N
  avg_platform_fee: N
  avg_sandwich: N
  avg_unsplit: N
  avg_residual: N
  avg_landing: N
  median_notional_usd: N
  sandwiched_fills: number
  unsplit_fills: number
  first_fill: number
  last_fill: number
}

export interface TokenInfo {
  mint: string
  symbol: string
  name: string
  grp: string
  cg_id: string
  liquidity_usd: number
  volume_24h_usd: number
  top_pool: string
  as_of: number
}

export interface TokenOut {
  mint: string
  symbol: string
  info?: TokenInfo
  on_watchlist: boolean
}

export interface Freshness {
  last_block: number
  last_price: number
  last_costs: number
  last_fill: number
  watchlist_as_of: number
  watchlist_tokens: number
}

export interface Health {
  now: number
  freshness: Freshness
}

export interface Summary {
  days: number
  now: number
  outlier_bps: number
  all: Agg | null
  outliers: number
  tokens: number
  sandwiches: number
  victim_loss_usd: number
  freshness: Freshness
}

export interface TokenAgg extends Agg {
  token: TokenOut
}

export interface TokensResp {
  days: number
  tokens: TokenAgg[]
}

export interface TokenPage {
  days: number
  token: TokenOut
  price: { price_usd: number; ts: number; source: string } | null
  all: Agg | null
  outliers: number
}

export interface Group extends Agg {
  label: string
}

export interface BreakdownResp {
  days: number
  by: string
  groups: Group[]
}

export interface Fill {
  symbol: string
  given_symbol: string
  received_symbol: string
  block_time: number
  slot: number
  signature: string
  trader: string
  token: string
  side: string
  mint_given: string
  mint_received: string
  amount_given: number
  amount_received: number
  notional_usd: number
  route: string
  dexes: string[]
  n_legs: number
  unpriced_legs: number
  sandwiched: boolean
  total_bps: number
  venue_gap_bps: number
  fee_impact_bps: number
  platform_fee_bps: number
  sandwich_bps: number
  unsplit_bps: number
  residual_bps: number
  landing_bps: N
  priority_fee: number
  tip_lamports: number
  tip_service: string
  base_fee: number
  price_age_s: number
}

export interface FillsResp {
  days: number
  total: number
  limit: number
  offset: number
  fills: Fill[]
}

export interface Band {
  factor: N
  min_usd: N
  max_usd: N
  fills: number
}

export interface Check {
  token: TokenOut
  alternatives: TokenOut[]
  usd: number
  side: string | null
  days: number
  bands: Band[]
  band: Band
  sample: Agg | null
  all_sizes: Agg | null
  routes: Agg[]
  venues: Agg[]
  cheapest_route: string | null
  cheapest_venue: string | null
  slippage: { fills: number; p50: N; p90: N; suggested_bps: N }
  sandwich: { band_fills: number; band_sandwiched: number; token_fills: number; token_sandwiched: number; median_loss_bps: N }
  thresholds: { min_sample: number; min_route: number; min_slippage: number; slippage_floor_bps: number; outlier_bps: number }
}

export interface Sandwich {
  symbol_in: string
  symbol_out: string
  block_time: number
  slot: number
  pool: string
  dex: string
  attacker: string
  front_signature: string
  back_signature: string
  victim_signatures: string[]
  mint_in: string
  mint_out: string
  front_move_bps: N
  victim_loss_usd: N
}

export interface SandwichesResp {
  days: number
  total: number
  victim_loss_usd: number
  sandwiches: Sandwich[]
}

export interface CrossPool {
  pair: string
  day_text: string
  pool: string
  dex: string
  base_mint: string
  quote_mint: string
  window_start: number
  window_end: number
  cg_trades: number
  cg_matched: number
  our_legs: number
  our_matched: number
  amount_gap_bps_median: N
  amount_gap_bps_p90: N
  plan: string
}

export interface CrossDay {
  day: string
  pools: number
  cg_trades: number
  cg_matched: number
  our_legs: number
  our_matched: number
  amount_gap_bps_median: N
}

export interface CrosscheckResp {
  days: number
  by_day: CrossDay[]
  pools: CrossPool[]
}

/** Filters a list of fills can be narrowed by; the same names the API takes. */
export interface FillFilter {
  days?: number
  token?: string
  side?: string
  size?: string
  min_usd?: number
  max_usd?: number
  route?: string
  dex?: string
  hour?: number
  sandwiched?: boolean
  unsplit?: boolean
  outliers?: 'exclude' | 'only' | 'include'
}

export const FILTER_KEYS: (keyof FillFilter)[] = [
  'days',
  'token',
  'side',
  'size',
  'min_usd',
  'max_usd',
  'route',
  'dex',
  'hour',
  'sandwiched',
  'unsplit',
  'outliers',
]

export function query(params: object): string {
  const q = new URLSearchParams()
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && v !== '') q.set(k, String(v))
  }
  const s = q.toString()
  return s ? `?${s}` : ''
}

export class ApiError extends Error {
  constructor(
    message: string,
    public status: number,
  ) {
    super(message)
  }
}

export async function get<T>(path: string, params: object = {}): Promise<T> {
  const res = await fetch(`/api/${path}${query(params)}`)
  const text = await res.text()
  if (!res.ok) {
    let msg = text
    try {
      msg = JSON.parse(text).error ?? text
    } catch {
      /* plain-text error */
    }
    throw new ApiError(msg || `HTTP ${res.status}`, res.status)
  }
  return JSON.parse(text) as T
}

/**
 * For a page that reloads when its filters change, so that a slow answer to an older request
 * can't overwrite a newer one (7 days → 30 days → 7 days must end on 7 days). Call the returned
 * function at the start of each load; the check it gives back is false once a newer load began.
 */
export function latestOnly(): () => () => boolean {
  let n = 0
  return () => {
    const mine = ++n
    return () => mine === n
  }
}

/** A route location for the fills list with these filters. */
export function fillsLink(f: FillFilter): { path: string; query: Record<string, string> } {
  const q: Record<string, string> = {}
  for (const k of FILTER_KEYS) {
    const v = f[k]
    if (v !== undefined && v !== null && v !== '') q[k] = String(v)
  }
  return { path: '/fills', query: q }
}

/** Filters from a route's query string. */
export function filterFromQuery(q: Record<string, unknown>): FillFilter {
  const s = (k: string) => (typeof q[k] === 'string' && q[k] !== '' ? (q[k] as string) : undefined)
  const n = (k: string) => (s(k) !== undefined && Number.isFinite(Number(s(k))) ? Number(s(k)) : undefined)
  const b = (k: string) => (s(k) === 'true' ? true : s(k) === 'false' ? false : undefined)
  const o = s('outliers')
  return {
    days: n('days'),
    token: s('token'),
    side: s('side'),
    size: s('size'),
    min_usd: n('min_usd'),
    max_usd: n('max_usd'),
    route: s('route'),
    dex: s('dex'),
    hour: n('hour'),
    sandwiched: b('sandwiched'),
    unsplit: b('unsplit'),
    outliers: o === 'only' || o === 'include' ? o : undefined,
  }
}
