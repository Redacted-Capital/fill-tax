<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import type { Agg, BreakdownResp, FillFilter, Group, TokenPage } from '@/api'
import { fillsLink, get } from '@/api'
import { MIN_GROUP, bps, count, group, pct, plural, price, route as routeName, usd, utc, ago, solscan } from '@/format'
import SignedBars, { type BarRow } from '@/components/SignedBars.vue'
import StatTile from '@/components/StatTile.vue'
import FillsTable from '@/components/FillsTable.vue'
import Attribution from '@/components/Attribution.vue'

const route = useRoute()
const days = ref(7)
const page = ref<TokenPage | null>(null)
const by = ref<Record<string, Group[]>>({})
const error = ref('')
const loading = ref(false)
const sort = ref('newest')

const mint = computed(() => String(route.params.mint))
const filter = computed<FillFilter>(() => ({ days: days.value, token: mint.value }))

watch(
  filter,
  async (f) => {
    loading.value = true
    error.value = ''
    try {
      const [p, ...groups] = await Promise.all([
        get<TokenPage>(`token/${f.token}`, { days: f.days }),
        ...['size', 'route', 'side'].map((b) => get<BreakdownResp>('breakdown', { ...f, by: b })),
      ])
      page.value = p
      by.value = Object.fromEntries(groups.map((g) => [g.by, g.groups]))
    } catch (e) {
      error.value = (e as Error).message
    } finally {
      loading.value = false
    }
  },
  { immediate: true },
)

const info = computed(() => page.value?.token.info)
const all = computed(() => page.value?.all ?? null)

function split(a: Agg): BarRow[] {
  return [
    { label: 'Venue gap', sub: "pool's price before the trade vs CoinGecko's", value: a.avg_venue_gap },
    { label: 'Fee + price impact', sub: `incl. platform and bot fees, ${bps(a.avg_platform_fee)}`, value: a.avg_fee_impact },
    { label: 'Sandwich loss', value: a.avg_sandwich },
    { label: 'Unsplit', sub: `${count(a.unsplit_fills)} fills through pools we can't price`, value: a.avg_unsplit },
    { label: 'Residual', value: a.avg_residual },
    { label: 'Landing', sub: 'priority fee + tip', value: a.avg_landing },
    { label: 'All-in, average', value: a.avg_all_in, emphasis: true },
  ]
}

function rows(groups: Group[] | undefined, label: (g: Group) => string, key: keyof FillFilter): BarRow[] {
  return (groups ?? []).map((g) => {
    const enough = g.fills >= MIN_GROUP
    return {
      label: label(g),
      value: enough ? g.all_in_q[0] : null,
      empty: 'too few',
      sub: enough ? `${plural(g.fills, 'fill')} · p90 ${bps(g.all_in_q[2])}` : plural(g.fills, 'fill'),
      to: fillsLink({ ...filter.value, [key]: g.key }),
    }
  })
}
</script>

<template>
  <div>
    <v-alert v-if="error" type="error" variant="tonal" class="mb-4">{{ error }}</v-alert>
    <div v-if="page" :class="{ stale: loading }">
      <div class="page-head head">
        <div>
          <h1>{{ page.token.symbol }} <span class="muted name">{{ info?.name }}</span></h1>
          <div class="links small mt-2">
            <v-chip size="small" variant="tonal">{{ group(info?.grp) }}</v-chip>
            <span v-if="!page.token.on_watchlist" class="muted">not on today's watchlist</span>
            <a :href="solscan.token(page.token.mint)" target="_blank" rel="noopener" class="mono">{{ page.token.mint }}</a>
            <a v-if="info?.cg_id" :href="`https://www.coingecko.com/en/coins/${info.cg_id}`" target="_blank" rel="noopener">CoinGecko</a>
            <a v-if="info?.top_pool" :href="`https://www.geckoterminal.com/solana/pools/${info.top_pool}`" target="_blank" rel="noopener">Top pool on GeckoTerminal</a>
          </div>
        </div>
        <div class="right">
          <v-btn color="primary" :to="{ path: '/', query: { token: page.token.mint, usd: '100', side: 'buy' } }" prepend-icon="mdi-magnify">Check a trade</v-btn>
        </div>
      </div>

      <v-row dense class="mb-2">
        <v-col cols="12" md="4">
          <v-card class="pa-4" height="100%">
            <div class="muted small">CoinGecko price</div>
            <div class="price">{{ page.price ? price(page.price.price_usd) : 'n/a' }}</div>
            <div v-if="page.price" class="muted small">{{ ago(page.price.ts) }} ({{ utc(page.price.ts) }})</div>
            <div class="muted small mt-1">
              <span v-if="info && info.liquidity_usd > 0">Pool liquidity {{ usd(info.liquidity_usd) }} · </span>
              <span v-if="info && info.volume_24h_usd > 0">24 h volume {{ usd(info.volume_24h_usd) }}</span>
              <span v-if="info"> (watchlist of {{ utc(info.as_of) }})</span>
            </div>
            <Attribution kind="both" class="mt-2" />
          </v-card>
        </v-col>
        <template v-if="all">
          <v-col cols="6" md="2"><StatTile label="Fills priced" :value="count(all.fills)" :sub="`${count(all.traders)} traders`" :to="fillsLink(filter)" /></v-col>
          <v-col cols="6" md="2"><StatTile label="Median all-in" :value="bps(all.all_in_q[0])" :sub="`p90 ${bps(all.all_in_q[2])}`" /></v-col>
          <v-col cols="6" md="2"><StatTile label="Volume" :value="usd(all.volume_usd)" :sub="`median size ${usd(all.median_notional_usd)}`" /></v-col>
          <v-col cols="6" md="2">
            <StatTile label="Sandwiched" :value="pct(all.sandwiched_fills, all.fills)" :sub="`${count(all.sandwiched_fills)} fills`" :to="fillsLink({ ...filter, sandwiched: true })" />
          </v-col>
        </template>
      </v-row>

      <div class="filters mb-3">
        <v-btn-toggle v-model="days" mandatory density="compact" variant="outlined" divided color="primary">
          <v-btn :value="1">24 h</v-btn>
          <v-btn :value="7">7 days</v-btn>
          <v-btn :value="30">30 days</v-btn>
        </v-btn-toggle>
        <span v-if="page.outliers" class="small muted">
          <RouterLink :to="fillsLink({ ...filter, outliers: 'only' })">{{ count(page.outliers) }} outliers</RouterLink> left out
        </span>
      </div>

      <v-alert v-if="!all" type="info" variant="tonal" class="mb-4">No priced fills of {{ page.token.symbol }} in this window.</v-alert>
      <v-row v-else>
        <v-col cols="12" md="6">
          <v-card class="pa-5" height="100%">
            <div class="card-title"><h2>Where the cost goes</h2></div>
            <p class="card-sub">Average per fill; the parts add up to the average all-in cost.</p>
            <SignedBars :rows="split(all)" title="Average cost split" />
          </v-card>
        </v-col>
        <v-col cols="12" md="6">
          <v-card class="pa-5 mb-4">
            <div class="card-title"><h2>By size</h2></div>
            <SignedBars :rows="rows(by.size, (g) => g.label, 'size')" title="Median all-in by size" :legend="false" label-width="38%" />
          </v-card>
          <v-card class="pa-5 mb-4">
            <div class="card-title"><h2>By route</h2></div>
            <SignedBars :rows="rows(by.route, (g) => routeName(g.key), 'route')" title="Median all-in by route" :legend="false" label-width="38%" />
          </v-card>
          <v-card class="pa-5">
            <div class="card-title"><h2>Buys and sells</h2></div>
            <SignedBars :rows="rows(by.side, (g) => (g.key === 'buy' ? 'Buys' : 'Sells'), 'side')" title="Median all-in by side" label-width="38%" />
          </v-card>
        </v-col>
        <v-col cols="12">
          <v-card class="pa-5">
            <div class="card-title">
              <h2>Fills</h2>
              <v-select
                v-model="sort"
                :items="[
                  { title: 'Newest', value: 'newest' },
                  { title: 'Costliest', value: 'costliest' },
                  { title: 'Cheapest', value: 'cheapest' },
                  { title: 'Largest', value: 'largest' },
                ]"
                density="compact"
                hide-details
                variant="outlined"
                class="sort"
              />
            </div>
            <FillsTable :filter="filter" :sort="sort" hide-token />
            <Attribution kind="ours" class="mt-2" />
          </v-card>
        </v-col>
      </v-row>
    </div>
  </div>
</template>

<style scoped>
.head {
  display: flex;
  justify-content: space-between;
  gap: 16px;
  flex-wrap: wrap;
}
.name {
  font-weight: 400;
  font-size: 1.25rem;
}
.links {
  display: flex;
  gap: 14px;
  align-items: center;
  flex-wrap: wrap;
}
.price {
  font-size: 1.5rem;
  font-weight: 600;
  margin-top: 4px;
}
.filters {
  display: flex;
  gap: 16px;
  align-items: center;
  flex-wrap: wrap;
}
.sort {
  max-width: 180px;
}
</style>
