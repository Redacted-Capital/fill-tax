// Number, time and name formatting. Missing values print as "n/a".

import type { N } from './api'

const MINUS = '−'

export function bps(v: N | undefined, unit = true): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return 'n/a'
  const a = Math.abs(v)
  const s = a < 10 ? a.toFixed(1) : Math.round(a).toLocaleString('en-US')
  const signed = v < 0 && s !== '0.0' ? MINUS + s : s
  return unit ? `${signed} bps` : signed
}

export function usd(v: N | undefined): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return 'n/a'
  const a = Math.abs(v)
  const sign = v < 0 ? MINUS : ''
  if (a === 0) return '$0'
  if (a < 0.01) return `${sign}<$0.01`
  if (a < 10) return `${sign}$${a.toFixed(2)}`
  if (a < 1000) return `${sign}$${a.toFixed(0)}`
  if (a < 1e6) return `${sign}$${(a / 1e3).toFixed(a < 1e4 ? 2 : 1)}k`
  if (a < 1e9) return `${sign}$${(a / 1e6).toFixed(a < 1e7 ? 2 : 1)}M`
  return `${sign}$${(a / 1e9).toFixed(2)}B`
}

export function price(v: N | undefined): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return 'n/a'
  if (v >= 1) return `$${v.toLocaleString('en-US', { maximumFractionDigits: 4 })}`
  return `$${v.toPrecision(4)}`
}

export function count(v: N | undefined): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return 'n/a'
  return Math.round(v).toLocaleString('en-US')
}

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${count(n)} ${n === 1 ? one : many}`
}

/** Groups need this many fills before their median is shown (the check's route threshold). */
export const MIN_GROUP = 5

export function pct(part: number, whole: number): string {
  if (!whole) return 'n/a'
  const p = (100 * part) / whole
  return `${p >= 90 || p < 10 ? p.toFixed(1) : p.toFixed(0)}%`
}

export function amount(v: number): string {
  if (!Number.isFinite(v)) return 'n/a'
  const a = Math.abs(v)
  if (a === 0) return '0'
  if (a >= 1e6) return v.toLocaleString('en-US', { maximumFractionDigits: 0 })
  if (a >= 1) return v.toLocaleString('en-US', { maximumFractionDigits: 4 })
  return v.toPrecision(4)
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec']

export function utc(ts: number): string {
  if (!ts) return 'n/a'
  const d = new Date(ts * 1000)
  const hh = String(d.getUTCHours()).padStart(2, '0')
  const mm = String(d.getUTCMinutes()).padStart(2, '0')
  return `${d.getUTCDate()} ${MONTHS[d.getUTCMonth()]} ${hh}:${mm} UTC`
}

export function ago(ts: number, now = Date.now() / 1000): string {
  if (!ts) return 'never'
  const s = Math.max(0, Math.round(now - ts))
  if (s < 90) return `${s} s ago`
  if (s < 5400) return `${Math.round(s / 60)} min ago`
  if (s < 172800) return `${Math.round(s / 3600)} h ago`
  return `${Math.round(s / 86400)} days ago`
}

export function short(addr: string, n = 4): string {
  return addr.length > 2 * n + 1 ? `${addr.slice(0, n)}…${addr.slice(-n)}` : addr
}

const DEX_NAMES: Record<string, string> = {
  pumpswap: 'PumpSwap',
  pumpfun: 'Pump.fun',
  orca_whirlpool: 'Orca Whirlpool',
  raydium_clmm: 'Raydium CLMM',
  raydium_cpmm: 'Raydium CPMM',
  raydium_amm_v4: 'Raydium AMM v4',
  raydium_launchlab: 'Raydium LaunchLab',
  meteora_dlmm: 'Meteora DLMM',
  meteora_dlmm_pro: 'Meteora DLMM (pro)',
  meteora_damm_v1: 'Meteora DAMM v1',
  meteora_damm_v2: 'Meteora DAMM v2',
  meteora_dbc: 'Meteora DBC',
  pancakeswap_v3: 'PancakeSwap v3',
  byreal: 'Byreal',
  humidifi: 'HumidiFi',
  bisonfi: 'BisonFi',
  scorch: 'Scorch',
  manifest: 'Manifest',
  phoenix: 'Phoenix',
  saros_amm: 'Saros',
  hadron: 'Hadron',
  zerofi: 'ZeroFi',
  solfi: 'SolFi',
  tessera: 'Tessera',
  goonfi: 'GoonFi',
  obric: 'Obric',
  lifinity: 'Lifinity',
  openbook: 'OpenBook',
  multi: 'Several DEXes',
  unknown: 'Unknown venue',
}

export function dex(key: string): string {
  if (key.includes(' > ')) return key.split(' > ').map(dex).join(' → ')
  return DEX_NAMES[key] ?? key.replace(/_/g, ' ')
}

const ROUTE_NAMES: Record<string, string> = {
  direct: 'Direct to the DEX',
  jupiter_v6: 'Jupiter',
  dflow: 'DFlow',
  raydium_router: 'Raydium router',
  other: 'Other program (bot, router)',
}

export function route(key: string): string {
  return ROUTE_NAMES[key] ?? key.replace(/_/g, ' ')
}

const GROUP_NAMES: Record<string, string> = {
  solana_only: 'Long tail',
  cex_listed: 'CEX-listed',
  tokenized_stock: 'Tokenized stock',
}

export function group(key: string | undefined): string {
  if (!key) return 'Not on the watchlist'
  return GROUP_NAMES[key] ?? key
}

export const solscan = {
  tx: (sig: string) => `https://solscan.io/tx/${sig}`,
  account: (a: string) => `https://solscan.io/account/${a}`,
  token: (m: string) => `https://solscan.io/token/${m}`,
}
