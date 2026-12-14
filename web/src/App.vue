<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import type { Health } from './api'
import { get } from './api'
import { ago, utc } from './format'
import Attribution from './components/Attribution.vue'

const nav = [
  { to: '/', title: 'Check', icon: 'mdi-magnify' },
  { to: '/index', title: 'Index', icon: 'mdi-chart-bar' },
  { to: '/routes', title: 'Routes', icon: 'mdi-call-split' },
  { to: '/fills', title: 'Fills', icon: 'mdi-format-list-bulleted' },
  { to: '/sandwiches', title: 'Sandwiches', icon: 'mdi-layers-triple-outline' },
  { to: '/trust', title: 'Cross-check', icon: 'mdi-check-decagram-outline' },
  { to: '/method', title: 'Method', icon: 'mdi-book-open-variant' },
]

const health = ref<Health | null>(null)
let timer: number | undefined
async function poll() {
  try {
    health.value = await get<Health>('health')
  } catch {
    health.value = null
  }
}
onMounted(() => {
  poll()
  timer = window.setInterval(poll, 60_000)
})
onUnmounted(() => window.clearInterval(timer))

// fills are costed every 10 minutes for the 20 before, so up to ~30 minutes behind is normal
const lag = computed(() => (health.value ? health.value.now - health.value.freshness.last_fill : null))
const stale = computed(() => lag.value === null || lag.value > 45 * 60)
</script>

<template>
  <v-app>
    <v-app-bar flat color="background" density="comfortable" class="bar">
      <RouterLink to="/" class="brand">
        <span class="logo"><i /><i /><i /></span>
        <span>Fill Tax</span>
      </RouterLink>
      <nav class="nav">
        <v-btn v-for="n in nav" :key="n.to" :to="n.to" variant="text" size="small" :prepend-icon="n.icon" :exact="n.to === '/'">{{ n.title }}</v-btn>
      </nav>
      <v-spacer />
      <v-tooltip v-if="health" location="bottom">
        <template #activator="{ props }">
          <v-chip v-bind="props" size="small" variant="tonal" :color="stale ? 'warning' : undefined" class="mr-3 d-none d-sm-flex" :prepend-icon="stale ? 'mdi-alert-outline' : 'mdi-check-circle-outline'">
            fills to {{ utc(health.freshness.last_fill) }}
          </v-chip>
        </template>
        <div>Last fill costed: {{ ago(health.freshness.last_fill, health.now) }}</div>
        <div>Last block captured: {{ ago(health.freshness.last_block, health.now) }}</div>
        <div>Last CoinGecko price poll: {{ ago(health.freshness.last_price, health.now) }}</div>
        <div>Watchlist: {{ health.freshness.watchlist_tokens }} tokens, {{ utc(health.freshness.watchlist_as_of) }}</div>
      </v-tooltip>
    </v-app-bar>
    <v-main>
      <v-container class="main" fluid>
        <RouterView />
      </v-container>
    </v-main>
    <v-footer color="background" class="foot">
      <div>
        <Attribution kind="both" />
        <div class="attribution mt-1">
          Costs, sandwiches and checks are computed by Fill Tax from Solana transactions. Not investment advice.
          <a href="https://github.com/Redacted-Capital/fill-tax" target="_blank" rel="noopener">Source</a>
        </div>
      </div>
    </v-footer>
  </v-app>
</template>

<style scoped>
.bar {
  border-bottom: 1px solid var(--solana-gray-800);
}
.brand {
  display: flex;
  align-items: center;
  gap: 10px;
  margin: 0 20px 0 16px;
  font-weight: 700;
  font-size: 1.125rem;
  color: #fff;
  text-decoration: none;
  white-space: nowrap;
  flex-shrink: 0;
}
.logo {
  display: inline-flex;
  flex-direction: column;
  gap: 2px;
}
.logo i {
  display: block;
  height: 4px;
  border-radius: 2px;
  background: var(--chart-cost);
}
.logo i:nth-child(1) {
  width: 18px;
}
.logo i:nth-child(2) {
  width: 12px;
}
.logo i:nth-child(3) {
  width: 7px;
  background: var(--chart-gain);
}
.nav {
  display: flex;
  gap: 2px;
  overflow-x: auto;
}
.main {
  max-width: 1320px;
  padding-top: 20px;
}
.foot {
  border-top: 1px solid var(--solana-gray-800);
  padding: 14px 24px;
}
</style>
