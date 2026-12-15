<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import type { SandwichesResp } from '@/api'
import { get, latestOnly } from '@/api'
import { ago, bps, count, dex, short, solscan, usd, utc } from '@/format'
import Attribution from '@/components/Attribution.vue'

const route = useRoute()
const days = ref(7)
const data = ref<SandwichesResp | null>(null)
const error = ref('')
const loading = ref(false)
const token = computed(() => (typeof route.query.token === 'string' ? route.query.token : undefined))

const begin = latestOnly()
watch(
  [days, token],
  async () => {
    const current = begin()
    loading.value = true
    error.value = ''
    try {
      const d = await get<SandwichesResp>('sandwiches', { days: days.value, token: token.value })
      if (current()) data.value = d
    } catch (e) {
      if (current()) error.value = (e as Error).message
    } finally {
      if (current()) loading.value = false
    }
  },
  { immediate: true },
)
</script>

<template>
  <div>
    <div class="page-head">
      <h1>Sandwiches</h1>
      <p>
        One wallet buys on a pool, someone else's trade fills at the worse price, and the same wallet sells back in the same block
        for more than it paid. The victim's loss is how far the front-run moved the pool's price before their trade.
      </p>
    </div>
    <div class="filters mb-3">
      <v-btn-toggle v-model="days" mandatory density="compact" variant="outlined" divided color="primary">
        <v-btn :value="1">24 h</v-btn>
        <v-btn :value="7">7 days</v-btn>
        <v-btn :value="30">30 days</v-btn>
      </v-btn-toggle>
      <v-chip v-if="token" size="small" variant="tonal" closable :to="{ path: '/sandwiches' }">token {{ short(token, 5) }}</v-chip>
    </div>
    <v-alert v-if="error" type="error" variant="tonal" class="mb-4">{{ error }}</v-alert>
    <v-card v-if="data" class="pa-5" :class="{ stale: loading }">
      <p v-if="data.total === 0" class="mb-0">No sandwiches found on watchlist pools in the last {{ data.days }} days.</p>
      <template v-else>
        <p class="mb-3">
          {{ count(data.total) }} sandwiches in the last {{ data.days }} days; victims lost {{ usd(data.victim_loss_usd) }} in all
          <span v-if="data.total > data.sandwiches.length" class="muted">(newest {{ data.sandwiches.length }} listed)</span>.
        </p>
        <v-table density="compact" class="num">
          <thead>
            <tr>
              <th>Time</th><th>Pool</th><th>Attacker</th><th>Front-run</th><th>Victims</th><th>Back-run</th>
              <th class="text-right">Price move</th><th class="text-right">Victims' loss</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="s in data.sandwiches" :key="s.front_signature">
              <td :title="utc(s.block_time)">{{ ago(s.block_time) }}</td>
              <td>
                {{ s.symbol_in }} → {{ s.symbol_out }}
                <div class="muted small">{{ dex(s.dex) }} · <a :href="solscan.account(s.pool)" target="_blank" rel="noopener">{{ short(s.pool) }}</a></div>
              </td>
              <td><a :href="solscan.account(s.attacker)" target="_blank" rel="noopener" class="mono">{{ short(s.attacker) }}</a></td>
              <td><a :href="solscan.tx(s.front_signature)" target="_blank" rel="noopener" class="mono">{{ short(s.front_signature) }}</a></td>
              <td>
                <div v-for="v in s.victim_signatures" :key="v"><a :href="solscan.tx(v)" target="_blank" rel="noopener" class="mono">{{ short(v) }}</a></div>
              </td>
              <td><a :href="solscan.tx(s.back_signature)" target="_blank" rel="noopener" class="mono">{{ short(s.back_signature) }}</a></td>
              <td class="text-right">{{ bps(s.front_move_bps) }}</td>
              <td class="text-right">{{ usd(s.victim_loss_usd) }}</td>
            </tr>
          </tbody>
        </v-table>
      </template>
      <Attribution kind="ours" class="mt-3" />
    </v-card>
  </div>
</template>

<style scoped>
.filters {
  display: flex;
  gap: 12px;
  align-items: center;
}
</style>
