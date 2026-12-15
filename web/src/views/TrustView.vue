<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import type { CrosscheckResp, Health, Summary } from '@/api'
import { fillsLink, get } from '@/api'
import { ago, bps, count, dex, pct, short, utc } from '@/format'
import StatTile from '@/components/StatTile.vue'
import Attribution from '@/components/Attribution.vue'

const cc = ref<CrosscheckResp | null>(null)
const health = ref<Health | null>(null)
const summary = ref<Summary | null>(null)
const error = ref('')

onMounted(async () => {
  try {
    ;[cc.value, health.value, summary.value] = await Promise.all([
      get<CrosscheckResp>('crosscheck', { days: 30 }),
      get<Health>('health'),
      get<Summary>('summary', { days: 7 }),
    ])
  } catch (e) {
    error.value = (e as Error).message
  }
})

const totals = computed(() => {
  const d = cc.value?.by_day ?? []
  return {
    days: d.length,
    pools: d.reduce((s, x) => s + x.pools, 0),
    cg: d.reduce((s, x) => s + x.cg_trades, 0),
    cgm: d.reduce((s, x) => s + x.cg_matched, 0),
    ours: d.reduce((s, x) => s + x.our_legs, 0),
    oursm: d.reduce((s, x) => s + x.our_matched, 0),
  }
})
const latest = computed(() => cc.value?.by_day[0] ?? null)
const latestPools = computed(() => (cc.value?.pools ?? []).filter((p) => p.day_text === latest.value?.day))
</script>

<template>
  <div>
    <div class="page-head">
      <h1>Cross-check</h1>
      <p>
        Every day we take the busiest watched pools and compare our captured swaps with CoinGecko's own trade feed for them, by
        transaction signature: did we see every trade CoinGecko lists, does CoinGecko list ours, and do the amounts agree?
      </p>
    </div>
    <v-alert v-if="error" type="error" variant="tonal" class="mb-4">{{ error }}</v-alert>

    <template v-if="cc">
      <v-alert v-if="!cc.by_day.length" type="info" variant="tonal" class="mb-4">No cross-check has run in the last 30 days.</v-alert>
      <template v-else>
        <v-row dense class="mb-2">
          <v-col cols="6" md="3">
            <StatTile label="CoinGecko's trades we caught" :value="pct(totals.cgm, totals.cg)" :sub="`${count(totals.cgm)} of ${count(totals.cg)}, in slots we captured`" />
          </v-col>
          <v-col cols="6" md="3">
            <StatTile label="Our swaps CoinGecko lists" :value="pct(totals.oursm, totals.ours)" :sub="`${count(totals.oursm)} of ${count(totals.ours)}`" />
          </v-col>
          <v-col cols="6" md="3">
            <StatTile label="Median amount gap, latest day" :value="bps(latest?.amount_gap_bps_median)" :sub="`median over ${latest?.pools} pools`" />
          </v-col>
          <v-col cols="6" md="3">
            <StatTile label="Pool checks" :value="count(totals.pools)" :sub="`over ${totals.days} day${totals.days === 1 ? '' : 's'}`" />
          </v-col>
        </v-row>

        <v-card class="pa-5 mb-4">
          <div class="card-title"><h2>By day</h2></div>
          <v-table density="compact" class="num">
            <thead>
              <tr>
                <th>Day</th><th class="text-right">Pools</th><th class="text-right">CoinGecko trades</th><th class="text-right">we caught</th>
                <th class="text-right">Our swaps</th><th class="text-right">CoinGecko lists</th><th class="text-right">Median amount gap</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="d in cc.by_day" :key="d.day">
                <td>{{ d.day }}</td>
                <td class="text-right">{{ d.pools }}</td>
                <td class="text-right">{{ count(d.cg_trades) }}</td>
                <td class="text-right">{{ pct(d.cg_matched, d.cg_trades) }}</td>
                <td class="text-right">{{ count(d.our_legs) }}</td>
                <td class="text-right">{{ pct(d.our_matched, d.our_legs) }}</td>
                <td class="text-right">{{ bps(d.amount_gap_bps_median) }}</td>
              </tr>
            </tbody>
          </v-table>
        </v-card>

        <v-card class="pa-5 mb-4">
          <div class="card-title"><h2>Pools on {{ latest?.day }}</h2></div>
          <p class="card-sub">
            On Pump.fun and some PumpSwap pools CoinGecko lists pool-side amounts before the venue's fee, where we record what the
            trader paid and got, so the amount gap there is the fee.
          </p>
          <v-table density="compact" class="num">
            <thead>
              <tr>
                <th>Pair</th><th>DEX</th><th>Pool</th><th>Window</th><th class="text-right">CoinGecko trades</th><th class="text-right">we caught</th>
                <th class="text-right">Our swaps</th><th class="text-right">CoinGecko lists</th><th class="text-right">Amount gap p50 / p90</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="p in latestPools" :key="p.pool">
                <td>{{ p.pair }}</td>
                <td class="nw">{{ dex(p.dex) }}</td>
                <td class="nw"><a :href="`https://www.geckoterminal.com/solana/pools/${p.pool}`" target="_blank" rel="noopener" class="mono">{{ short(p.pool) }}</a></td>
                <td class="small nw">{{ p.cg_trades ? `${utc(p.window_start).slice(-9, -4)}–${utc(p.window_end).slice(-9)}` : 'no overlap' }}</td>
                <td class="text-right">{{ count(p.cg_trades) }}</td>
                <td class="text-right">{{ pct(p.cg_matched, p.cg_trades) }}</td>
                <td class="text-right">{{ count(p.our_legs) }}</td>
                <td class="text-right">{{ pct(p.our_matched, p.our_legs) }}</td>
                <td class="text-right">{{ bps(p.amount_gap_bps_median, false) }} / {{ bps(p.amount_gap_bps_p90, false) }}</td>
              </tr>
            </tbody>
          </v-table>
          <Attribution kind="geckoterminal" class="mt-2" />
        </v-card>
      </template>
    </template>

    <v-row>
      <v-col v-if="health" cols="12" md="6">
        <v-card class="pa-5" height="100%">
          <div class="card-title"><h2>Freshness</h2></div>
          <v-table density="compact">
            <tbody>
              <tr><td>Last block captured</td><td>{{ utc(health.freshness.last_block) }}</td><td class="muted">{{ ago(health.freshness.last_block, health.now) }}</td></tr>
              <tr><td>Last CoinGecko price poll</td><td>{{ utc(health.freshness.last_price) }}</td><td class="muted">{{ ago(health.freshness.last_price, health.now) }}</td></tr>
              <tr><td>Last cost run</td><td>{{ utc(health.freshness.last_costs) }}</td><td class="muted">{{ ago(health.freshness.last_costs, health.now) }}</td></tr>
              <tr><td>Watchlist</td><td>{{ health.freshness.watchlist_tokens }} tokens</td><td class="muted">{{ utc(health.freshness.watchlist_as_of) }}</td></tr>
            </tbody>
          </v-table>
        </v-card>
      </v-col>
      <v-col v-if="summary" cols="12" md="6">
        <v-card class="pa-5" height="100%">
          <div class="card-title"><h2>What's left out</h2></div>
          <p class="mb-2">
            This week, <RouterLink :to="fillsLink({ days: 7, outliers: 'only' })">{{ count(summary.outliers) }} fills</RouterLink> had a total cost
            or venue gap beyond ±{{ count(summary.outlier_bps) }} bps, or were dust swaps whose landing cost alone was over
            {{ count(summary.outlier_bps) }} bps, and are left out of medians and rankings
            (of {{ count((summary.all?.fills ?? 0) + summary.outliers) }}). They stay listed, with their transactions.
          </p>
          <p class="mb-0 small muted">
            Every fill links to its transaction on Solscan, so any number here can be checked against the chain.
          </p>
        </v-card>
      </v-col>
    </v-row>
  </div>
</template>

<style scoped>
.nw {
  white-space: nowrap;
}
</style>
