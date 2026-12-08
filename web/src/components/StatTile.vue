<script setup lang="ts">
// One figure: a label, its value, an optional line under it, and a link to the fills behind it.
import type { RouteLocationRaw } from 'vue-router'

defineProps<{ label: string; value: string; sub?: string; to?: RouteLocationRaw }>()
</script>

<template>
  <v-card class="tile pa-4" height="100%">
    <div class="tile-label">{{ label }}</div>
    <div class="tile-value">
      <RouterLink v-if="to" :to="to">{{ value }}</RouterLink>
      <span v-else>{{ value }}</span>
    </div>
    <div v-if="sub" class="tile-sub">{{ sub }}</div>
  </v-card>
</template>

<style scoped>
.tile-label {
  font-size: 0.8125rem;
  color: var(--text-secondary);
}
.tile-value {
  font-size: 1.5rem;
  font-weight: 600;
  margin-top: 4px;
  color: var(--text-primary);
}
.tile-value a {
  color: inherit;
}
.tile-sub {
  font-size: 0.75rem;
  color: var(--text-secondary);
  margin-top: 2px;
}
</style>
