<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import type { Agg, Check, FillFilter, TokensResp } from '@/api'
import { fillsLink, get } from '@/api'
import { bps, count, dex, group, pct, route as routeName, usd } from '@/format'
import SignedBars, { type BarRow } from '@/components/SignedBars.vue'
import Attribution from '@/components/Attribution.vue'

const route = useRoute()
const router = useRouter()

interface Pick {
  mint: string
  label: string
  fills: number
}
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
      .map((t) => ({ mint: t.token.mint, label: `${t.token.symbol} · ${t.token.info?.name ?? t.token.mint}`, fills: t.fills }))
      .sort((a, b) => b.fills - a.fills)
  } catch {
    /* the picker still takes a typed symbol or mint */
  }
})

function submit() {
  const t = (token.value ?? '').trim()
  const usdv = Number(size.value)
  if (!t || !(usdv > 0)) return
  router.push({ query: { token: t, usd: String(usdv), side: side.value === 'either' ? undefined : side.value } })
}

watch(
  () => route.query,
  async (q) => {
    if (typeof q.token !== 'string' || typeof q.usd !== 'string') {
      result.value = null
      return
    }
    token.value = q.token
    size.value = q.usd
    side.value = typeof q.side === 'string' ? q.side : 'either'
    loading.value = true
    error.value = ''
    try {
      result.value = await get<Check>('check', { token: q.token, usd: q.usd, side: q.side })
    } catch (e) {
      error.value = (e as Error).message
      result.value = null
    } finally {
      loading.value = false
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

function split(a: Agg): BarRow[] {
  return [
    { label: 'Venue gap', sub: "pool's price before the trade vs CoinGecko's", value: a.avg_venue_gap },
    { label: 'Fee + price impact', sub: `incl. platform and bot fees, ${bps(a.avg_platform_fee)}`, value: a.avg_fee_impact },
    { label: 'Sandwich loss', value: a.avg_sandwich },
    { label: 'Unsplit', sub: `${count(a.unsplit_fills)} fills through pools we can't price`, value: a.avg_unsplit },
    { label: 'Residual', sub: "what the legs don't explain", value: a.avg_residual },
    { label: 'Landing', sub: 'priority fee + tip', value: a.avg_landing },
    { label: 'All-in, average', value: a.avg_all_in, emphasis: true },
  ]
}

const routeRows = computed(() => result.value?.routes ?? [])
const venueRows = computed(() => result.value?.venues ?? [])
</script>

<template>
  <div>
    <div class="page-head">
      <h1>Pre-trade check</h1>
      <p>
        Before you swap a long-tail Solana token: what similar trades really cost against CoinGecko's price, the cheapest route
        seen, how often they got sandwiched and a slippage setting to match.
      </p>
    </div>

    <v-card class="pa-4 mb-5">
      <v-form @submit.prevent="submit">
        <v-row dense align="center">
          <v-col cols="12" md="5">
            <v-combobox
              v-model="token"
              :items="picks"
              item-title="label"
              item-value="mint"
              :return-object="false"
              label="Token (symbol or mint)"
              density="comfortable"
              hide-details
              clearable
            >
              <template #item="{ props: p, item }">
                <v-list-item v-bind="p" :subtitle="`${count(item.raw.fills)} fills this week`" />
              </template>
            </v-combobox>
          </v-col>
          <v-col cols="6" md="2">
            <v-text-field v-model="size" label="Size" prefix="$" type="number" min="0" density="comfortable" hide-details />
          </v-col>
          <v-col cols="6" md="3">
            <v-btn-toggle v-model="side" mandatory density="comfortable" color="primary" variant="outlined" divided>
              <v-btn value="buy">Buy</v-btn>
              <v-btn value="sell">Sell</v-btn>
              <v-btn value="either">Either</v-btn>
            </v-btn-toggle>
          </v-col>
          <v-col cols="12" md="2">
            <v-btn type="submit" color="primary" block size="large" :loading="loading">Check</v-btn>
          </v-col>
        </v-row>
      </v-form>
    </v-card>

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
              Average per fill, so the parts add up to the average all-in cost. The headline uses the median, which an occasional
              expensive fill doesn't move.
            </p>
            <SignedBars :rows="split(s)" title="Average cost split of similar fills" />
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

    <v-card v-else-if="!loading && !error" class="pa-5">
      <p class="mb-0 muted">Pick a token and a size. The tokens listed have priced fills this week, most traded first.</p>
    </v-card>
  </div>
</template>

<style scoped>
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
