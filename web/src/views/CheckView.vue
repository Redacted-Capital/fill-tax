<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import type { Check, FillFilter, Summary, TokensResp } from '@/api'
import { fillsLink, get, latestOnly } from '@/api'
import { bps, count, dex, group, pct, route as routeName, usd } from '@/format'
import SignedBars from '@/components/SignedBars.vue'
import { splitRows } from '@/split'
import Attribution from '@/components/Attribution.vue'
import CheckForm, { type Pick } from '@/components/CheckForm.vue'
import StatTile from '@/components/StatTile.vue'

const route = useRoute()
const router = useRouter()

const picks = ref<Pick[]>([])
const token = ref<string | null>(null)
const size = ref<string>('100')
const side = ref<string>('buy')

const result = ref<Check | null>(null)
const loading = ref(false)
const error = ref('')

onMounted(async () => {
  try {
    const r = await get<TokensResp>('tokens', { days: 7 })
    picks.value = r.tokens
      .map((t) => ({
        mint: t.token.mint,
        symbol: t.token.symbol,
        label: `${t.token.symbol} · ${t.token.info?.name ?? t.token.mint}`,
        fills: t.fills,
      }))
      .sort((a, b) => b.fills - a.fills)
    // like a swap page opening on a pair: the most traded token is filled in, so one click gives a check
    if (!token.value && picks.value.length) token.value = picks.value[0].mint
  } catch {
    /* the picker still takes a typed symbol or mint */
  }
})

// the landing's figures: the same 7-day summary as the cost index
const summary = ref<Summary | null>(null)
const landing = computed(() => typeof route.query.token !== 'string' || typeof route.query.usd !== 'string')
watch(
  landing,
  async (on) => {
    if (!on || summary.value) return
    try {
      summary.value = await get<Summary>('summary', { days: 7 })
    } catch {
      /* the figures are left out */
    }
  },
  { immediate: true },
)
const all = computed(() => summary.value?.all ?? null)

const explore = [
  { to: '/index', icon: 'mdi-chart-bar', title: 'Cost index', text: 'Which tokens, sizes, routes, DEXes and hours cost the most.' },
  { to: '/routes', icon: 'mdi-call-split', title: 'Routes and DEXes', text: 'Every token at once: direct vs Jupiter, DFlow and bots, or DEX by DEX, size by size.' },
  { to: '/fills', icon: 'mdi-format-list-bulleted', title: 'Fills', text: 'Every costed swap with its cost split, filterable, each linked to its transaction.' },
  { to: '/sandwiches', icon: 'mdi-layers-triple-outline', title: 'Sandwiches', text: 'Front-runs caught on watchlist pools, the bots behind them and what victims lost.' },
  { to: '/trust', icon: 'mdi-check-decagram-outline', title: 'Cross-check', text: "Our swaps matched trade by trade against CoinGecko's own trade feed." },
  { to: '/method', icon: 'mdi-book-open-variant', title: 'Method', text: 'How each number is worked out, and where it stops being reliable.' },
]

function submit() {
  const t = (token.value ?? '').trim()
  const usdv = Number(size.value)
  if (!t || !(usdv > 0)) return
  router.push({ query: { token: t, usd: String(usdv), side: side.value === 'either' ? undefined : side.value } })
}

/** A check the visitor has moved on from doesn't overwrite the newer one. */
const begin = latestOnly()
watch(
  () => route.query,
  async (q) => {
    const current = begin()
    if (typeof q.token !== 'string' || typeof q.usd !== 'string') {
      result.value = null
      error.value = ''
      loading.value = false
      return
    }
    token.value = q.token
    size.value = q.usd
    side.value = typeof q.side === 'string' ? q.side : 'either'
    loading.value = true
    error.value = ''
    try {
      const r = await get<Check>('check', { token: q.token, usd: q.usd, side: q.side })
      if (current()) result.value = r
    } catch (e) {
      if (!current()) return
      error.value = (e as Error).message
      result.value = null
    } finally {
      if (current()) loading.value = false
    }
  },
  { immediate: true },
)

const s = computed(() => result.value?.sample ?? null)
const th = computed(() => result.value?.thresholds)
const bandFilter = computed<FillFilter>(() => {
  const r = result.value
  if (!r) return {}
  return { token: r.token.mint, side: r.side ?? undefined, min_usd: r.band.min_usd ?? undefined, max_usd: r.band.max_usd ?? undefined }
})
const doing = computed(() => (result.value?.side === 'buy' ? 'buying' : result.value?.side === 'sell' ? 'selling' : 'trading'))
const usdCost = (b: number | null | undefined) =>
  b === null || b === undefined || !result.value ? null : (result.value.usd * b) / 1e4
const thin = computed(() => !!s.value && !!th.value && s.value.fills < th.value.min_sample)
const sizeNote = computed(() => {
  const r = result.value
  const m = s.value?.median_notional_usd
  if (!r || !m || r.band.factor === 2) return ''
  if (m < r.usd / 2) return `These fills are mostly smaller than your trade (median ${usd(m)}): expect more price impact than they show.`
  if (m > r.usd * 2) return `These fills are mostly larger than your trade (median ${usd(m)}): expect less price impact than they show.`
  return ''
})


const routeRows = computed(() => result.value?.routes ?? [])
const venueRows = computed(() => result.value?.venues ?? [])
</script>

<template>
  <div>
    <template v-if="landing">
      <section class="landing">
        <h1 class="headline">What will this swap really cost you?</h1>
        <p class="lede">
          Fill Tax prices every swap of long-tail Solana tokens against CoinGecko's price, live from the chain. Tell it what you're
          about to trade and see what similar trades really paid: the all-in cost, the cheapest route, the sandwich risk and the
          slippage to set.
        </p>
        <v-card class="pa-5 check-card">
          <CheckForm v-model:token="token" v-model:size="size" v-model:side="side" :picks="picks" layout="hero" :loading="loading" @submit="submit" />
        </v-card>
      </section>

      <section v-if="all && summary" class="mb-8">
        <div class="section-head">
          <h2>The last 7 days</h2>
          <Attribution kind="ours" />
        </div>
        <v-row dense>
          <v-col cols="6" md="3"><StatTile label="Swaps priced" :value="count(all.fills)" :sub="`${count(all.traders)} traders, ${usd(all.volume_usd)}`" :to="fillsLink({ days: 7 })" /></v-col>
          <v-col cols="6" md="3"><StatTile label="Tokens" :value="count(summary.tokens)" sub="with costed swaps" to="/index" /></v-col>
          <v-col cols="6" md="3"><StatTile label="Median all-in cost" :value="bps(all.all_in_q[0])" :sub="`one in ten paid over ${bps(all.all_in_q[2])}`" to="/index" /></v-col>
          <v-col cols="6" md="3"><StatTile label="Sandwiches caught" :value="count(summary.sandwiches)" :sub="`victims lost ${usd(summary.victim_loss_usd)}`" to="/sandwiches" /></v-col>
        </v-row>
      </section>

      <section class="mb-8">
        <div class="section-head"><h2>How a cost is worked out</h2></div>
        <v-row dense>
          <v-col cols="12" md="4">
            <v-card class="pa-4" height="100%">
              <div class="step">1</div>
              <h3>Every swap, as it lands</h3>
              <p class="small mb-0">
                A watchlist of long-tail Solana tokens is rebuilt daily from CoinGecko. Every transaction touching one is streamed
                from a Solana gRPC feed, and the swaps in it are read from its token movements.
              </p>
            </v-card>
          </v-col>
          <v-col cols="12" md="4">
            <v-card class="pa-4" height="100%">
              <div class="step">2</div>
              <h3>Priced against CoinGecko</h3>
              <p class="small mb-0">
                What the trader gave and got is valued at CoinGecko's price at that block. The difference is the fill's cost, in
                basis points of what they gave.
              </p>
            </v-card>
          </v-col>
          <v-col cols="12" md="4">
            <v-card class="pa-4" height="100%">
              <div class="step">3</div>
              <h3>Split into where it went</h3>
              <p class="small mb-0">
                Venue gap, fee and price impact, sandwich loss and landing fees. The check answers from fills of your token, side
                and size.
              </p>
            </v-card>
          </v-col>
        </v-row>
      </section>

      <section class="mb-4">
        <div class="section-head"><h2>Dig deeper</h2></div>
        <v-row dense>
          <v-col v-for="e in explore" :key="e.to" cols="12" sm="6" md="4">
            <v-card :to="e.to" class="pa-4 explore" height="100%">
              <div class="explore-title"><v-icon :icon="e.icon" size="20" /> {{ e.title }}</div>
              <p class="small muted mb-0 mt-1">{{ e.text }}</p>
            </v-card>
          </v-col>
        </v-row>
      </section>
    </template>

    <template v-else>
      <CheckForm v-model:token="token" v-model:size="size" v-model:side="side" :picks="picks" layout="bar" :loading="loading" @submit="submit" />

      <v-alert v-if="error" type="warning" variant="tonal" class="mb-4">{{ error }}</v-alert>

      <div v-if="result" :class="{ stale: loading }">
        <v-alert v-if="result.alternatives.length" type="info" variant="tonal" density="compact" class="mb-4">
          Several tokens use this symbol; showing the most traded. Others:
          <RouterLink v-for="a in result.alternatives" :key="a.mint" :to="{ query: { ...route.query, token: a.mint } }" class="mr-2">
            {{ a.symbol }} ({{ a.mint.slice(0, 6) }}…)
          </RouterLink>
        </v-alert>

        <v-card v-if="!s" class="pa-5">
          <h2>{{ result.token.symbol }}</h2>
          <p class="mb-0">
            No priced {{ result.side ?? '' }} fills of {{ result.token.symbol }} in the last {{ result.days }} days, so there is nothing to
            base a check on yet.
          </p>
        </v-card>

        <v-row v-else>
          <v-col cols="12" md="5">
            <v-card class="pa-5" height="100%">
              <div class="card-title">
                <h2>
                  <RouterLink :to="`/token/${result.token.mint}`">{{ result.token.symbol }}</RouterLink>: {{ doing }} {{ usd(result.usd) }}
                </h2>
              </div>
              <div class="muted small">Expected all-in cost (median of similar fills)</div>
              <div class="hero">{{ bps(s.all_in_q[0]) }}</div>
              <div class="hero-sub">≈ {{ usd(usdCost(s.all_in_q[0])) }} on {{ usd(result.usd) }}</div>
              <div class="small muted mt-1">Average of the same fills: {{ bps(s.avg_all_in) }}, split under "Where it goes".</div>
              <p class="mt-3 mb-2">
                Half of similar fills cost less than this. One in four cost more than
                <span class="nw">{{ bps(s.all_in_q[1]) }} ({{ usd(usdCost(s.all_in_q[1])) }})</span>, one in ten more than
                <span class="nw">{{ bps(s.all_in_q[2]) }} ({{ usd(usdCost(s.all_in_q[2])) }})</span>.
              </p>
              <p v-if="(s.all_in_q[0] ?? 0) < 0" class="small mb-2">
                A negative cost means the trader got more than CoinGecko's price said the tokens were worth: the pool was cheaper than
                CoinGecko's price for buyers, or richer for sellers.
              </p>
              <p class="small muted mb-2">
                From
                <RouterLink :to="fillsLink(bandFilter)">{{ count(s.fills) }} {{ result.side ?? '' }} fills</RouterLink>
                <template v-if="result.band.factor"> of {{ usd(result.band.min_usd) }} to {{ usd(result.band.max_usd) }}</template>
                <template v-else> of every size</template>
                in the last {{ result.days }} days (median size {{ usd(s.median_notional_usd) }}, {{ count(s.traders) }} traders).
              </p>
              <v-alert v-if="thin" type="warning" variant="tonal" density="compact" class="mb-2">
                Thin sample: {{ s.fills }} fills, where we want {{ th?.min_sample }}. Treat these numbers as a rough guide.
              </v-alert>
              <v-alert v-if="sizeNote" type="warning" variant="tonal" density="compact" class="mb-2">{{ sizeNote }}</v-alert>
              <Attribution kind="ours" />
            </v-card>
          </v-col>

          <v-col cols="12" md="7">
            <v-card class="pa-5" height="100%">
              <div class="card-title"><h2>Where it goes</h2></div>
              <p class="card-sub">
                Each row is an average over the same fills, so the rows add up to their average all-in cost
                ({{ bps(s.avg_all_in) }}). The headline is their median ({{ bps(s.all_in_q[0]) }}): averages add up and medians
                don't, and a few very cheap or very expensive fills pull the average away from the median. Hover or tap
                <v-icon icon="mdi-information-outline" size="14" /> for what each row means.
              </p>
              <SignedBars :rows="splitRows(s, s.all_in_q[0])" title="Average cost split of similar fills" />
            </v-card>
          </v-col>

          <v-col cols="12" md="6">
            <v-card class="pa-5" height="100%">
              <div class="card-title">
                <h2>Routes</h2>
                <v-chip v-if="result.cheapest_route" size="small" color="secondary" variant="tonal">
                  cheapest seen: {{ routeName(result.cheapest_route) }}
                </v-chip>
              </div>
              <p class="card-sub">How the similar fills were sent. A route needs {{ th?.min_route }} fills to be ranked.</p>
              <v-table density="compact" class="num">
                <thead>
                  <tr><th>Route</th><th class="text-right">Fills</th><th class="text-right">Median all-in</th><th class="text-right">p90</th></tr>
                </thead>
                <tbody>
                  <tr v-for="r in routeRows" :key="r.key">
                    <td><RouterLink :to="fillsLink({ ...bandFilter, route: r.key })">{{ routeName(r.key) }}</RouterLink></td>
                    <td class="text-right">{{ count(r.fills) }}</td>
                    <td class="text-right">{{ r.fills >= (th?.min_route ?? 5) ? bps(r.all_in_q[0]) : '·' }}</td>
                    <td class="text-right">{{ r.fills >= (th?.min_route ?? 5) ? bps(r.all_in_q[2]) : '·' }}</td>
                  </tr>
                </tbody>
              </v-table>
            </v-card>
          </v-col>

          <v-col cols="12" md="6">
            <v-card class="pa-5" height="100%">
              <div class="card-title">
                <h2>Venues</h2>
                <v-chip v-if="result.cheapest_venue" size="small" color="secondary" variant="tonal">cheapest seen: {{ dex(result.cheapest_venue) }}</v-chip>
              </div>
              <p class="card-sub">The DEXes the similar fills went through, in order.</p>
              <v-table density="compact" class="num">
                <thead>
                  <tr><th>DEX path</th><th class="text-right">Fills</th><th class="text-right">Median all-in</th><th class="text-right">p90</th></tr>
                </thead>
                <tbody>
                  <tr v-for="r in venueRows" :key="r.key">
                    <td>
                      <RouterLink v-if="!r.key.includes(' > ')" :to="fillsLink({ ...bandFilter, dex: r.key })">{{ dex(r.key) }}</RouterLink>
                      <span v-else>{{ dex(r.key) }}</span>
                    </td>
                    <td class="text-right">{{ count(r.fills) }}</td>
                    <td class="text-right">{{ r.fills >= (th?.min_route ?? 5) ? bps(r.all_in_q[0]) : '·' }}</td>
                    <td class="text-right">{{ r.fills >= (th?.min_route ?? 5) ? bps(r.all_in_q[2]) : '·' }}</td>
                  </tr>
                </tbody>
              </v-table>
            </v-card>
          </v-col>

          <v-col cols="12" md="6">
            <v-card class="pa-5" height="100%">
              <div class="card-title"><h2>Sandwich risk</h2></div>
              <p class="mb-1">
                <RouterLink :to="fillsLink({ ...bandFilter, sandwiched: true })">{{ count(result.sandwich.band_sandwiched) }}</RouterLink>
                of {{ count(result.sandwich.band_fills) }} similar fills were sandwiched
                ({{ pct(result.sandwich.band_sandwiched, result.sandwich.band_fills) }}).
              </p>
              <p class="mb-1">
                All sizes: {{ count(result.sandwich.token_sandwiched) }} of {{ count(result.sandwich.token_fills) }}
                ({{ pct(result.sandwich.token_sandwiched, result.sandwich.token_fills) }}).
              </p>
              <p v-if="result.sandwich.median_loss_bps !== null" class="mb-1">
                A sandwiched fill lost a median {{ bps(result.sandwich.median_loss_bps) }} to the front-run.
              </p>
              <p class="small muted mb-0">
                A sandwich here is a buy and a sell on the same pool by one wallet in the same block, around someone else's trade, the
                sell returning more than the buy cost. <RouterLink :to="{ path: '/sandwiches', query: { token: result.token.mint } }">See them</RouterLink>.
              </p>
            </v-card>
          </v-col>

          <v-col cols="12" md="6">
            <v-card class="pa-5" height="100%">
              <div class="card-title"><h2>Suggested slippage</h2></div>
              <template v-if="result.slippage.suggested_bps !== null">
                <div class="hero-sm">{{ bps(result.slippage.suggested_bps) }} <span class="muted">({{ (result.slippage.suggested_bps / 100).toFixed(2) }}%)</span></div>
                <p class="mt-2 mb-1">
                  Fee, price impact and sandwich loss of {{ count(result.slippage.fills) }} fully priced similar fills: median
                  {{ bps(result.slippage.p50) }}, p90 {{ bps(result.slippage.p90) }}. Your quote already includes the typical fee and
                  impact, so the tolerance has to cover the gap between a typical and a bad fill (p90 minus median), rounded up to 5 bps
                  and at least {{ th?.slippage_floor_bps }} bps.
                </p>
                <p class="small muted mb-0">
                  It doesn't cover the price moving between your quote and your block: widen it for a fast-moving token. A much looser
                  setting mostly gives a sandwich bot room to take the difference.
                </p>
              </template>
              <p v-else class="mb-0">
                Not enough fully priced similar fills for a suggestion: {{ count(result.slippage.fills) }}, where it takes
                {{ th?.min_slippage }}.
              </p>
            </v-card>
          </v-col>

          <v-col cols="12">
            <v-card class="pa-5">
              <div class="card-title"><h2>{{ result.token.symbol }}</h2><span class="muted">{{ result.token.info?.name }}</span></div>
              <div class="facts small">
                <div><span class="muted">Group</span> {{ group(result.token.info?.grp) }}</div>
                <div v-if="result.token.info && result.token.info.liquidity_usd > 0"><span class="muted">Pool liquidity</span> {{ usd(result.token.info.liquidity_usd) }}</div>
                <div v-if="result.token.info && result.token.info.volume_24h_usd > 0"><span class="muted">24 h volume</span> {{ usd(result.token.info.volume_24h_usd) }}</div>
                <div v-if="result.token.info?.cg_id">
                  <a :href="`https://www.coingecko.com/en/coins/${result.token.info.cg_id}`" target="_blank" rel="noopener">CoinGecko page</a>
                </div>
                <div><RouterLink :to="`/token/${result.token.mint}`">All of {{ result.token.symbol }}'s fills and costs</RouterLink></div>
              </div>
              <Attribution kind="both" class="mt-2" />
            </v-card>
          </v-col>
        </v-row>
      </div>

      <v-card v-else-if="loading" class="pa-5">
        <v-progress-linear indeterminate color="primary" class="mb-3" />
        <p class="mb-0 muted">Checking {{ route.query.token }}: reading similar fills from the last 7 days.</p>
      </v-card>
    </template>
  </div>
</template>

<style scoped>
.landing {
  max-width: 560px;
  margin: 24px auto 40px;
  text-align: center;
}
.headline {
  font-size: 2.5rem;
  line-height: 1.15;
}
.lede {
  margin: 12px auto 24px;
  color: var(--solana-gray-300);
}
.check-card {
  text-align: left;
  border: 1px solid var(--solana-gray-800);
}
.section-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  margin-bottom: 10px;
}
.step {
  width: 26px;
  height: 26px;
  border-radius: 50%;
  display: grid;
  place-items: center;
  font-weight: 700;
  font-size: 0.8125rem;
  background: var(--solana-gray-800);
  color: var(--text-primary);
  margin-bottom: 10px;
}
.step + h3 {
  margin-bottom: 6px;
}
.explore {
  border: 1px solid transparent;
  transition: border-color 0.15s;
}
.explore:hover {
  border-color: var(--solana-gray-600);
}
.explore-title {
  display: flex;
  align-items: center;
  gap: 8px;
  font-weight: 600;
  color: var(--text-primary);
}
@media (max-width: 600px) {
  .headline {
    font-size: 1.875rem;
  }
}
.hero {
  font-size: 3rem;
  font-weight: 700;
  line-height: 1.1;
  margin-top: 4px;
}
.hero-sub {
  color: var(--text-secondary);
  font-size: 1rem;
}
.hero-sm {
  font-size: 2rem;
  font-weight: 700;
}
.nw {
  white-space: nowrap;
}
.facts {
  display: flex;
  gap: 8px 28px;
  flex-wrap: wrap;
}
</style>
