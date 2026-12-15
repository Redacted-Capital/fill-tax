<script setup lang="ts">
import { computed, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import type { FillFilter } from '@/api'
import { fillsLink, filterFromQuery } from '@/api'
import { dex, route as routeName, short, usd } from '@/format'
import FillsTable from '@/components/FillsTable.vue'
import Attribution from '@/components/Attribution.vue'

const route = useRoute()
const router = useRouter()
const sort = ref('newest')

const filter = computed<FillFilter>(() => filterFromQuery(route.query))

const SIZE_LABELS: Record<string, string> = {
  lt10: 'under $10',
  '10': '$10 to $100',
  '100': '$100 to $1k',
  '1k': '$1k to $10k',
  '10k': '$10k to $100k',
  '100k': '$100k and up',
}

const chips = computed(() => {
  const f = filter.value
  const c: { key: keyof FillFilter; text: string }[] = []
  c.push({ key: 'days', text: `last ${f.days ?? 7} days` })
  if (f.token) c.push({ key: 'token', text: `token ${short(f.token, 5)}` })
  if (f.side) c.push({ key: 'side', text: f.side === 'buy' ? 'buys' : 'sells' })
  if (f.size) c.push({ key: 'size', text: SIZE_LABELS[f.size] ?? f.size })
  if (f.min_usd !== undefined) c.push({ key: 'min_usd', text: `at least ${usd(f.min_usd)}` })
  if (f.max_usd !== undefined) c.push({ key: 'max_usd', text: `at most ${usd(f.max_usd)}` })
  if (f.route) c.push({ key: 'route', text: routeName(f.route) })
  if (f.dex) c.push({ key: 'dex', text: dex(f.dex) })
  if (f.hour !== undefined) c.push({ key: 'hour', text: `${String(f.hour).padStart(2, '0')}:00 UTC` })
  if (f.sandwiched !== undefined) c.push({ key: 'sandwiched', text: f.sandwiched ? 'sandwiched' : 'not sandwiched' })
  if (f.unsplit !== undefined) c.push({ key: 'unsplit', text: f.unsplit ? 'unsplit' : 'fully split' })
  return c
})

function drop(key: keyof FillFilter) {
  const f = { ...filter.value }
  delete f[key]
  router.replace(fillsLink(f))
}

const outliers = computed({
  get: () => filter.value.outliers ?? 'exclude',
  set: (v: string) => router.replace(fillsLink({ ...filter.value, outliers: v === 'exclude' ? undefined : (v as 'only' | 'include') })),
})
</script>

<template>
  <div>
    <div class="page-head">
      <h1>Fills</h1>
      <p>
        Trader fills of watchlist tokens with their cost against CoinGecko's price, in bps of the value given. Open a row for the
        amounts and fees, or the transaction on Solscan.
      </p>
    </div>
    <div class="bar mb-3">
      <v-chip v-for="c in chips" :key="c.key" :closable="c.key !== 'days'" size="small" variant="tonal" @click:close="drop(c.key)">{{ c.text }}</v-chip>
      <v-spacer />
      <v-btn-toggle v-model="outliers" mandatory density="compact" variant="outlined" divided color="primary">
        <v-btn value="exclude">Without outliers</v-btn>
        <v-btn value="only">Outliers only</v-btn>
        <v-btn value="include">All</v-btn>
      </v-btn-toggle>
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
    <v-alert v-if="outliers === 'only'" type="info" variant="tonal" density="compact" class="mb-3">
      Outliers: fills whose total cost or venue gap is beyond ±2,000 bps of CoinGecko's price, where the reference price is usually
      the problem (stale, or from a thin pool) rather than what the trader paid, and dust fills whose landing cost alone is over
      2,000 bps, where a normal priority fee dwarfs a swap worth cents. Medians and averages leave them out.
      <RouterLink to="/method#outliers">More</RouterLink>
    </v-alert>
    <v-card class="pa-4">
      <FillsTable :filter="filter" :sort="sort" />
      <Attribution kind="ours" class="mt-2" />
    </v-card>
  </div>
</template>

<style scoped>
.bar {
  display: flex;
  gap: 8px;
  align-items: center;
  flex-wrap: wrap;
}
.sort {
  max-width: 160px;
}
</style>
