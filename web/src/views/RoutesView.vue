<script setup lang="ts">
// Every token at once: what fills cost by how they were sent (straight to a DEX, through Jupiter,
// DFlow or another program) or by the DEX they ran on, overall and within each size, since bigger
// trades move the price more and the routes carry different sizes.
import { computed, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import type { BreakdownResp, FillFilter, Group } from '@/api'
import { fillsLink, get, latestOnly } from '@/api'
import { MIN_GROUP, bps, count, dex, pct, route as routeName, usd } from '@/format'
import Attribution from '@/components/Attribution.vue'

const days = ref(7)
const side = ref<string>('all')
const route = useRoute()
const router = useRouter()
const by = ref<'route' | 'dex'>(route.query.by === 'dex' ? 'dex' : 'route')
watch(by, (b) => router.replace({ query: b === 'dex' ? { by: 'dex' } : {} }))

const SIZES = [
  { key: 'lt10', label: 'under $10' },
  { key: '10', label: '$10–100' },
  { key: '100', label: '$100–1k' },
  { key: '1k', label: '$1k–10k' },
  { key: '10k', label: '$10k–100k' },
  { key: '100k', label: '$100k +' },
]
/** A group needs this many fills to be marked cheapest, more than it takes to show a median. */
const MIN_BEST = 20
/** DEX groups beyond the busiest this many fold away; routes are few. */
const MAX_ROWS = 14

const overall = ref<Group[]>([])
const bySize = ref<Record<string, Map<string, Group>>>({})
const loading = ref(false)
const error = ref('')

const filter = computed<FillFilter>(() => ({ days: days.value, side: side.value === 'all' ? undefined : side.value }))

const begin = latestOnly()
async function load() {
  const current = begin()
  loading.value = true
  error.value = ''
  try {
    const f = filter.value
    const [all, ...sized] = await Promise.all([
      get<BreakdownResp>('breakdown', { ...f, by: by.value }),
      ...SIZES.map((s) => get<BreakdownResp>('breakdown', { ...f, by: by.value, size: s.key })),
    ])
    if (!current()) return
    overall.value = all.groups.slice(0, MAX_ROWS)
    bySize.value = Object.fromEntries(SIZES.map((s, i) => [s.key, new Map(sized[i].groups.map((g) => [g.key, g]))]))
  } catch (e) {
    if (current()) error.value = (e as Error).message
  } finally {
    if (current()) loading.value = false
  }
}
watch([filter, by], load, { immediate: true })

const name = (key: string) => (by.value === 'route' ? routeName(key) : dex(key))
const enough = (g: Group | undefined): g is Group => !!g && g.fills >= MIN_GROUP && g.all_in_q[0] !== null
const link = (key: string, size?: string) => fillsLink({ ...filter.value, [by.value]: key, size })
/** Shown, but too few fills to be ranked: such a cell is dimmed and says why it has no tick. */
const thin = (g: Group | undefined) => enough(g) && g.fills < MIN_BEST
const thinNote = (g: Group) => `${count(g.fills)} fills: too few to rank as the cheapest (it takes ${MIN_BEST})`

/** The cheapest group in each size column, among those with enough fills. */
const cheapest = computed(() => {
  const out: Record<string, string> = {}
  for (const s of SIZES) {
    let best: Group | undefined
    for (const g of overall.value) {
      const c = bySize.value[s.key]?.get(g.key)
      if (enough(c) && c.fills >= MIN_BEST && (!best || (c.all_in_q[0] ?? 0) < (best.all_in_q[0] ?? 0))) best = c
    }
    if (best) out[s.key] = best.key
  }
  return out
})
const cheapestAll = computed(() => {
  const ok = overall.value.filter((g) => enough(g) && g.fills >= MIN_BEST)
  return ok.length ? ok.reduce((a, b) => ((b.all_in_q[0] ?? 0) < (a.all_in_q[0] ?? 0) ? b : a)).key : ''
})
const what = computed(() => (by.value === 'route' ? 'route' : 'DEX'))
</script>

<template>
  <div>
    <div class="page-head">
      <h1>Routes and DEXes</h1>
      <p>
        What the same trade costs depending on how it was sent, across every watchlist token: straight to a DEX, through an
        aggregator such as Jupiter or DFlow, or through another program (trading bots, other routers). Switch to DEXes to compare
        the venues the fills ran on.
      </p>
    </div>

    <div class="filters mb-4">
      <v-btn-toggle v-model="by" mandatory density="compact" variant="outlined" divided color="primary">
        <v-btn value="route">By route</v-btn>
        <v-btn value="dex">By DEX</v-btn>
      </v-btn-toggle>
      <v-btn-toggle v-model="days" mandatory density="compact" variant="outlined" divided color="primary">
        <v-btn :value="1">24 h</v-btn>
        <v-btn :value="7">7 days</v-btn>
        <v-btn :value="30">30 days</v-btn>
      </v-btn-toggle>
      <v-btn-toggle v-model="side" mandatory density="compact" variant="outlined" divided color="primary">
        <v-btn value="all">Buys and sells</v-btn>
        <v-btn value="buy">Buys</v-btn>
        <v-btn value="sell">Sells</v-btn>
      </v-btn-toggle>
      <v-progress-circular v-if="loading" indeterminate size="20" width="2" />
    </div>

    <v-alert v-if="error" type="error" variant="tonal" class="mb-4">{{ error }}</v-alert>

    <div :class="{ stale: loading }">
      <v-card class="pa-5 mb-5">
        <div class="card-title"><h2>Median all-in cost by size</h2></div>
        <p class="card-sub">
          Routes and DEXes carry different trades (see median size below), and a bigger trade moves the price more, so compare
          within a column. Each cell is the median all-in cost of that {{ what }}'s fills in that size, with their count; it takes
          {{ MIN_GROUP }} fills to show one. <v-icon icon="mdi-check-bold" size="13" /> marks the cheapest in each size among
          those with at least {{ MIN_BEST }} fills; a dimmed cell has fewer, so it isn't ranked even when its median is lower.
          Click a cell for its fills.
        </p>
        <div class="matrix-wrap">
          <v-table density="compact" class="num matrix">
            <thead>
              <tr>
                <th>{{ by === 'route' ? 'Route' : 'DEX' }}</th>
                <th v-for="s in SIZES" :key="s.key" class="text-right">{{ s.label }}</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="g in overall" :key="g.key">
                <td class="name">{{ name(g.key) }}</td>
                <td
                  v-for="s in SIZES"
                  :key="s.key"
                  class="text-right cell"
                  :class="{ best: cheapest[s.key] === g.key, thin: thin(bySize[s.key]?.get(g.key)) }"
                  :title="thin(bySize[s.key]?.get(g.key)) ? thinNote(bySize[s.key]!.get(g.key)!) : undefined"
                >
                  <template v-if="enough(bySize[s.key]?.get(g.key))">
                    <RouterLink :to="link(g.key, s.key)">
                      <v-icon v-if="cheapest[s.key] === g.key" icon="mdi-check-bold" size="13" aria-label="cheapest in this size" />
                      {{ bps(bySize[s.key]!.get(g.key)!.all_in_q[0]) }}
                    </RouterLink>
                    <div class="n">{{ count(bySize[s.key]!.get(g.key)!.fills) }}</div>
                  </template>
                  <span v-else class="muted" :title="`${count(bySize[s.key]?.get(g.key)?.fills ?? 0)} fills`">·</span>
                </td>
              </tr>
            </tbody>
          </v-table>
        </div>
      </v-card>

      <v-card class="pa-5">
        <div class="card-title">
          <h2>Every size together</h2>
          <v-chip v-if="cheapestAll" size="small" color="secondary" variant="tonal">lowest median: {{ name(cheapestAll) }}</v-chip>
        </div>
        <p class="card-sub">
          Averages split the cost as on a token's page: venue gap is the pool's price before the trade against CoinGecko's, fee +
          impact what the trade paid on top of it. Median size shows which trades each {{ what }} carries.
        </p>
        <div class="matrix-wrap">
          <v-table density="compact" class="num">
            <thead>
              <tr>
                <th>{{ by === 'route' ? 'Route' : 'DEX' }}</th>
                <th class="text-right">Fills</th>
                <th class="text-right">Volume</th>
                <th class="text-right">Median size</th>
                <th class="text-right">Median all-in</th>
                <th class="text-right">p90</th>
                <th class="text-right">Avg venue gap</th>
                <th class="text-right">Avg fee + impact</th>
                <th class="text-right">Avg landing</th>
                <th class="text-right">Sandwiched</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="g in overall" :key="g.key">
                <td class="name"><RouterLink :to="link(g.key)">{{ name(g.key) }}</RouterLink></td>
                <td class="text-right">{{ count(g.fills) }}</td>
                <td class="text-right">{{ usd(g.volume_usd) }}</td>
                <td class="text-right">{{ usd(g.median_notional_usd) }}</td>
                <td class="text-right">{{ enough(g) ? bps(g.all_in_q[0]) : '·' }}</td>
                <td class="text-right">{{ enough(g) ? bps(g.all_in_q[2]) : '·' }}</td>
                <td class="text-right">{{ bps(g.avg_venue_gap) }}</td>
                <td class="text-right">{{ bps(g.avg_fee_impact) }}</td>
                <td class="text-right">{{ bps(g.avg_landing) }}</td>
                <td class="text-right">{{ pct(g.sandwiched_fills, g.fills) }}</td>
              </tr>
            </tbody>
          </v-table>
        </div>
        <p v-if="by === 'dex'" class="small muted mt-2 mb-0">
          A fill whose legs ran on more than one DEX counts as "Several DEXes". The busiest {{ MAX_ROWS }} are shown.
        </p>
        <Attribution kind="ours" class="mt-2" />
      </v-card>
    </div>
  </div>
</template>

<style scoped>
.filters {
  display: flex;
  gap: 12px;
  flex-wrap: wrap;
  align-items: center;
}
.matrix-wrap {
  overflow-x: auto;
}
.name {
  white-space: nowrap;
}
.cell .n {
  font-size: 0.6875rem;
  color: var(--text-secondary);
  line-height: 1.1;
}
.matrix td {
  padding-top: 4px !important;
  padding-bottom: 4px !important;
}
.best a {
  color: var(--solana-green);
  font-weight: 600;
}
.thin {
  opacity: 0.45;
}
</style>
