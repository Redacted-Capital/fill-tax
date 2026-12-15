<script setup lang="ts">
// The fills behind a number: paged from the API with the same filters the number used.
import { ref, watch } from 'vue'
import type { Fill, FillFilter, FillsResp } from '@/api'
import { get, latestOnly } from '@/api'
import { amount, bps, dex, route, short, solscan, usd, utc, ago } from '@/format'

const props = withDefaults(defineProps<{ filter: FillFilter; sort?: string; perPage?: number; hideToken?: boolean }>(), {
  sort: 'newest',
  perPage: 25,
  hideToken: false,
})

const data = ref<FillsResp | null>(null)
const loading = ref(false)
const error = ref('')
const page = ref(1)
const itemsPerPage = ref(props.perPage)
const expanded = ref<string[]>([])

// the expand toggle comes first: the table is wider than its card, so a last column is off screen
const headers = [
  { title: '', key: 'data-table-expand' },
  { title: 'Time', key: 'block_time', sortable: false },
  ...(props.hideToken ? [] : [{ title: 'Token', key: 'symbol', sortable: false }]),
  { title: 'Side', key: 'side', sortable: false },
  { title: 'Size', key: 'notional_usd', sortable: false, align: 'end' as const },
  { title: 'Route', key: 'route', sortable: false },
  { title: 'All-in', key: 'all_in', sortable: false, align: 'end' as const },
  { title: 'Venue gap', key: 'venue_gap_bps', sortable: false, align: 'end' as const },
  { title: 'Fee + impact', key: 'fee_impact_bps', sortable: false, align: 'end' as const },
  { title: 'Sandwich', key: 'sandwich_bps', sortable: false, align: 'end' as const },
  { title: 'Unsplit', key: 'unsplit_bps', sortable: false, align: 'end' as const },
  { title: 'Residual', key: 'residual_bps', sortable: false, align: 'end' as const },
  { title: 'Landing', key: 'landing_bps', sortable: false, align: 'end' as const },
  { title: 'Transaction', key: 'signature', sortable: false },
]

const allIn = (f: Fill) => f.total_bps + (f.landing_bps ?? 0)

const begin = latestOnly()
async function load() {
  const current = begin()
  loading.value = true
  error.value = ''
  try {
    const d = await get<FillsResp>('fills', {
      ...props.filter,
      sort: props.sort,
      limit: itemsPerPage.value,
      offset: (page.value - 1) * itemsPerPage.value,
    })
    if (current()) data.value = d
  } catch (e) {
    if (current()) error.value = (e as Error).message
  } finally {
    if (current()) loading.value = false
  }
}

watch(
  () => [JSON.stringify(props.filter), props.sort],
  () => {
    page.value = 1
    load()
  },
  { immediate: true },
)

function onOptions(o: { page: number; itemsPerPage: number }) {
  if (o.page !== page.value || o.itemsPerPage !== itemsPerPage.value) {
    page.value = o.page
    itemsPerPage.value = o.itemsPerPage
    load()
  }
}

defineExpose({ reload: load })
</script>

<template>
  <div>
    <v-alert v-if="error" type="error" variant="tonal" density="compact" class="mb-2">{{ error }}</v-alert>
    <v-data-table-server
      v-model:expanded="expanded"
      :headers="headers"
      :items="data?.fills ?? []"
      :items-length="data?.total ?? 0"
      :loading="loading"
      :page="page"
      :items-per-page="itemsPerPage"
      :items-per-page-options="[10, 25, 50, 100]"
      item-value="signature"
      show-expand
      density="compact"
      class="fills num"
      :class="{ stale: loading && data }"
      no-data-text="No fills match these filters."
      @update:options="onOptions"
    >
      <template #[`item.block_time`]="{ item }">
        <span :title="utc(item.block_time)">{{ ago(item.block_time) }}</span>
      </template>
      <template #[`item.symbol`]="{ item }">
        <RouterLink :to="`/token/${item.token}`">{{ item.symbol }}</RouterLink>
      </template>
      <template #[`item.side`]="{ item }">{{ item.side }}</template>
      <template #[`item.notional_usd`]="{ item }">{{ usd(item.notional_usd) }}</template>
      <template #[`item.route`]="{ item }">
        <div class="route">{{ route(item.route) }}</div>
        <div class="muted small">{{ dex([...new Set(item.dexes)].join(' > ')) }}</div>
      </template>
      <template #[`item.all_in`]="{ item }"><strong>{{ bps(allIn(item), false) }}</strong></template>
      <template #[`item.venue_gap_bps`]="{ item }">{{ item.unpriced_legs ? '·' : bps(item.venue_gap_bps, false) }}</template>
      <template #[`item.fee_impact_bps`]="{ item }">{{ item.unpriced_legs ? '·' : bps(item.fee_impact_bps, false) }}</template>
      <template #[`item.sandwich_bps`]="{ item }">{{ item.sandwiched ? bps(item.sandwich_bps, false) : '·' }}</template>
      <template #[`item.unsplit_bps`]="{ item }">{{ item.unpriced_legs ? bps(item.unsplit_bps, false) : '·' }}</template>
      <template #[`item.residual_bps`]="{ item }">{{ bps(item.residual_bps, false) }}</template>
      <template #[`item.landing_bps`]="{ item }">{{ bps(item.landing_bps, false) }}</template>
      <template #[`item.signature`]="{ item }">
        <a :href="solscan.tx(item.signature)" target="_blank" rel="noopener" class="mono">{{ short(item.signature, 5) }}</a>
      </template>
      <template #expanded-row="{ columns, item }">
        <tr>
          <td :colspan="columns.length" class="details">
            <div class="grid">
              <div><span class="muted">Transaction</span> <a :href="solscan.tx(item.signature)" target="_blank" rel="noopener" class="mono">{{ short(item.signature, 8) }}</a></div>
              <div><span class="muted">Gave</span> {{ amount(item.amount_given) }} {{ item.given_symbol }}</div>
              <div><span class="muted">Got</span> {{ amount(item.amount_received) }} {{ item.received_symbol }}</div>
              <div><span class="muted">Value given</span> {{ usd(item.notional_usd) }}</div>
              <div><span class="muted">Trader</span> <a :href="solscan.account(item.trader)" target="_blank" rel="noopener" class="mono">{{ short(item.trader, 6) }}</a></div>
              <div><span class="muted">Swap legs</span> {{ item.n_legs }}<span v-if="item.unpriced_legs">, {{ item.unpriced_legs }} without a pool price</span></div>
              <div><span class="muted">Platform and bot fees</span> {{ bps(item.platform_fee_bps) }} (inside fee + impact)</div>
              <div><span class="muted">Priority fee</span> {{ (item.priority_fee / 1e9).toFixed(6) }} SOL</div>
              <div><span class="muted">Tip</span> {{ item.tip_lamports ? `${(item.tip_lamports / 1e9).toFixed(6)} SOL to ${item.tip_service || 'a known tip account'}` : 'none' }}</div>
              <div><span class="muted">CoinGecko price age</span> {{ item.price_age_s }} s</div>
              <div><span class="muted">Block time</span> {{ utc(item.block_time) }}, slot {{ item.slot.toLocaleString('en-US') }}</div>
            </div>
          </td>
        </tr>
      </template>
    </v-data-table-server>
    <div class="muted small mt-1">bps of the value given; positive is a cost. "·" means the part doesn't apply to that fill.</div>
  </div>
</template>

<style scoped>
.fills :deep(td),
.fills :deep(th) {
  white-space: nowrap;
}
.route {
  line-height: 1.2;
}
.details {
  background: rgba(255, 255, 255, 0.02);
  padding: 10px 16px !important;
}
/* the row spans the whole table, which is wider than its card: keep the details in view */
.grid {
  position: sticky;
  left: 16px;
  max-width: min(1180px, calc(100vw - 96px));
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
  gap: 4px 24px;
  font-size: 0.8125rem;
  white-space: normal;
}
</style>
