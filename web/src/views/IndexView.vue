<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import type { BreakdownResp, FillFilter, Group, Summary, TokenAgg, TokensResp } from '@/api'
import { fillsLink, get, latestOnly } from '@/api'
import { MIN_GROUP, bps, count, dex, group, pct, plural, route as routeName, usd, utc } from '@/format'
import SignedBars, { type BarRow } from '@/components/SignedBars.vue'
import HourColumns from '@/components/HourColumns.vue'
import StatTile from '@/components/StatTile.vue'
import Attribution from '@/components/Attribution.vue'

const days = ref(7)
const side = ref<string>('all')
const minFills = ref(20)
const search = ref('')

const summary = ref<Summary | null>(null)
const tokens = ref<TokenAgg[]>([])
const by = ref<Record<string, Group[]>>({})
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
    const [s, t, ...groups] = await Promise.all([
      get<Summary>('summary', f),
      get<TokensResp>('tokens', f),
      ...['size', 'route', 'dex', 'hour'].map((b) => get<BreakdownResp>('breakdown', { ...f, by: b })),
    ])
    if (!current()) return
    summary.value = s
    tokens.value = t.tokens
    by.value = Object.fromEntries(groups.map((g) => [g.by, g.groups]))
  } catch (e) {
    if (current()) error.value = (e as Error).message
  } finally {
    if (current()) loading.value = false
  }
}
watch(filter, load, { immediate: true })

const all = computed(() => summary.value?.all ?? null)

function rows(groups: Group[] | undefined, label: (g: Group) => string, key: keyof FillFilter, cap = 12): BarRow[] {
  return (groups ?? []).slice(0, cap).map((g) => {
    const enough = g.fills >= MIN_GROUP
    return {
      label: label(g),
      value: enough ? g.all_in_q[0] : null,
      empty: 'too few',
      sub: enough ? `${plural(g.fills, 'fill')} · p90 ${bps(g.all_in_q[2])}` : plural(g.fills, 'fill'),
      to: fillsLink({ ...filter.value, [key]: g.key }),
      tip: `${plural(g.fills, 'fill')}, ${usd(g.volume_usd)}`,
    }
  })
}

const worst = computed(() =>
  tokens.value
    .filter((t) => t.fills >= minFills.value && t.all_in_q[0] !== null)
    .sort((a, b) => (b.all_in_q[0] ?? 0) - (a.all_in_q[0] ?? 0))
    .slice(0, 15),
)

const tokenHeaders = [
  { title: 'Token', key: 'symbol', value: (t: TokenAgg) => t.token.symbol },
  { title: 'Group', key: 'grp', value: (t: TokenAgg) => group(t.token.info?.grp) },
  { title: 'Fills', key: 'fills', align: 'end' as const },
  { title: 'Volume', key: 'volume_usd', align: 'end' as const },
  { title: 'Median all-in', key: 'p50', align: 'end' as const, value: (t: TokenAgg) => t.all_in_q[0] ?? -Infinity },
  { title: 'p90 all-in', key: 'p90', align: 'end' as const, value: (t: TokenAgg) => t.all_in_q[2] ?? -Infinity },
  { title: 'Avg venue gap', key: 'avg_venue_gap', align: 'end' as const },
  { title: 'Avg fee + impact', key: 'avg_fee_impact', align: 'end' as const },
  { title: 'Sandwiched', key: 'sandwiched_fills', align: 'end' as const },
]
</script>

<template>
  <div>
    <div class="page-head">
      <h1>Cost index</h1>
      <p>
        What watchlist swaps cost against CoinGecko's price, by size, route, DEX and hour. Every figure links to the fills behind it.
      </p>
    </div>

    <div class="filters mb-4">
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

    <div v-if="summary" :class="{ stale: loading }">
      <v-alert v-if="!all" type="info" variant="tonal" class="mb-4">No priced fills in this window yet.</v-alert>
      <template v-else>
        <p class="small muted mb-3">
          {{ count(all.fills) }} fills from {{ utc(all.first_fill) }} to {{ utc(all.last_fill) }}.
          <RouterLink :to="fillsLink({ ...filter, outliers: 'only' })">{{ count(summary.outliers) }} outliers</RouterLink>
          are left out: fills beyond ±{{ count(summary.outlier_bps) }} bps in total cost or venue gap, and dust fills whose landing
          cost alone is over {{ count(summary.outlier_bps) }} bps (see <RouterLink to="/method#outliers">Method</RouterLink>).
        </p>
        <v-row dense class="mb-2">
          <v-col cols="6" md="2"><StatTile label="Fills priced" :value="count(all.fills)" :to="fillsLink(filter)" /></v-col>
          <v-col cols="6" md="2"><StatTile label="Volume" :value="usd(all.volume_usd)" :sub="`${count(all.traders)} traders`" /></v-col>
          <v-col cols="6" md="2"><StatTile label="Median all-in" :value="bps(all.all_in_q[0])" :sub="`p90 ${bps(all.all_in_q[2])}`" :to="fillsLink({ ...filter })" /></v-col>
          <v-col cols="6" md="2"><StatTile label="Median size" :value="usd(all.median_notional_usd)" /></v-col>
          <v-col cols="6" md="2"><StatTile label="Tokens" :value="count(summary.tokens)" /></v-col>
          <v-col cols="6" md="2">
            <StatTile
              label="Sandwiched fills"
              :value="count(all.sandwiched_fills)"
              :sub="`${pct(all.sandwiched_fills, all.fills)} of fills`"
              :to="fillsLink({ ...filter, sandwiched: true })"
            />
          </v-col>
        </v-row>

        <v-row>
          <v-col cols="12" md="6">
            <v-card class="pa-5" height="100%">
              <div class="card-title"><h2>By size</h2></div>
              <p class="card-sub">Median all-in cost by the value given. Groups with fewer than {{ MIN_GROUP }} fills show none.</p>
              <SignedBars :rows="rows(by.size, (g) => g.label, 'size')" title="Median all-in cost by size" label-width="38%" />
            </v-card>
          </v-col>
          <v-col cols="12" md="6">
            <v-card class="pa-5" height="100%">
              <div class="card-title"><h2>By route</h2><RouterLink to="/routes" class="small">Compare size by size →</RouterLink></div>
              <p class="card-sub">Sent straight to a DEX, through an aggregator, or through another program (bots, routers).</p>
              <SignedBars :rows="rows(by.route, (g) => routeName(g.key), 'route')" title="Median all-in cost by route" label-width="38%" />
            </v-card>
          </v-col>
          <v-col cols="12" md="6">
            <v-card class="pa-5" height="100%">
              <div class="card-title"><h2>By DEX</h2><RouterLink :to="{ path: '/routes', query: { by: 'dex' } }" class="small">Compare size by size →</RouterLink></div>
              <p class="card-sub">Fills whose legs all ran on one DEX; the rest are "several DEXes". Busiest 12.</p>
              <SignedBars :rows="rows(by.dex, (g) => dex(g.key), 'dex')" title="Median all-in cost by DEX" label-width="38%" />
            </v-card>
          </v-col>
          <v-col cols="12" md="6">
            <v-card class="pa-5" height="100%">
              <div class="card-title"><h2>By hour</h2></div>
              <p class="card-sub">Median all-in cost by hour of the day (UTC). Click a column for its fills.</p>
              <HourColumns :groups="by.hour ?? []" :filter="filter" />
            </v-card>
          </v-col>

          <v-col cols="12">
            <v-card class="pa-5">
              <div class="card-title">
                <h2>Worst-priced tokens</h2>
                <v-select v-model="minFills" :items="[5, 10, 20, 50, 100]" density="compact" hide-details variant="outlined" class="minfills" label="at least, fills" />
              </div>
              <p class="card-sub">Highest median all-in cost in the window, among tokens with enough fills to say.</p>
              <v-table v-if="worst.length" density="compact" class="num">
                <thead>
                  <tr>
                    <th>Token</th><th>Group</th><th class="text-right">Fills</th><th class="text-right">Median all-in</th>
                    <th class="text-right">p90</th><th class="text-right">Avg venue gap</th><th class="text-right">Avg fee + impact</th><th class="text-right">Sandwiched</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="t in worst" :key="t.key">
                    <td><RouterLink :to="`/token/${t.key}`">{{ t.token.symbol }}</RouterLink></td>
                    <td>{{ group(t.token.info?.grp) }}</td>
                    <td class="text-right"><RouterLink :to="fillsLink({ ...filter, token: t.key })">{{ count(t.fills) }}</RouterLink></td>
                    <td class="text-right">{{ bps(t.all_in_q[0]) }}</td>
                    <td class="text-right">{{ bps(t.all_in_q[2]) }}</td>
                    <td class="text-right">{{ bps(t.avg_venue_gap) }}</td>
                    <td class="text-right">{{ bps(t.avg_fee_impact) }}</td>
                    <td class="text-right">{{ pct(t.sandwiched_fills, t.fills) }}</td>
                  </tr>
                </tbody>
              </v-table>
              <p v-else class="muted mb-0">No token has {{ minFills }} fills in this window yet.</p>
            </v-card>
          </v-col>

          <v-col cols="12">
            <v-card class="pa-5">
              <div class="card-title">
                <h2>All tokens</h2>
                <v-text-field v-model="search" density="compact" hide-details variant="outlined" prepend-inner-icon="mdi-magnify" placeholder="Filter" class="search" />
              </div>
              <v-data-table :headers="tokenHeaders" :items="tokens" :search="search" density="compact" class="num" :items-per-page="25" :sort-by="[{ key: 'fills', order: 'desc' }]">
                <template #[`item.symbol`]="{ item }"><RouterLink :to="`/token/${item.key}`">{{ item.token.symbol }}</RouterLink></template>
                <template #[`item.fills`]="{ item }"><RouterLink :to="fillsLink({ ...filter, token: item.key })">{{ count(item.fills) }}</RouterLink></template>
                <template #[`item.volume_usd`]="{ item }">{{ usd(item.volume_usd) }}</template>
                <template #[`item.p50`]="{ item }">{{ bps(item.all_in_q[0]) }}</template>
                <template #[`item.p90`]="{ item }">{{ bps(item.all_in_q[2]) }}</template>
                <template #[`item.avg_venue_gap`]="{ item }">{{ bps(item.avg_venue_gap) }}</template>
                <template #[`item.avg_fee_impact`]="{ item }">{{ bps(item.avg_fee_impact) }}</template>
                <template #[`item.sandwiched_fills`]="{ item }">{{ pct(item.sandwiched_fills, item.fills) }}</template>
              </v-data-table>
              <Attribution kind="ours" class="mt-2" />
            </v-card>
          </v-col>
        </v-row>
      </template>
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
.minfills {
  max-width: 150px;
}
.search {
  max-width: 240px;
}
</style>
