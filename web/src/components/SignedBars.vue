<script setup lang="ts">
// Horizontal bars from one zero baseline, for values that can be either sign (bps against
// CoinGecko's price): cost to the right, better-than-reference to the left. Each row's value is
// printed in its own column; hovering a bar shows the row's detail.
import { computed } from 'vue'
import type { RouteLocationRaw } from 'vue-router'
import type { N } from '@/api'
import { bps } from '@/format'

export interface BarRow {
  label: string
  value: N
  sub?: string
  to?: RouteLocationRaw
  emphasis?: boolean
  tip?: string
  /** what the row means, behind an (i) next to its label */
  info?: string
  /** shown in place of a missing value */
  empty?: string
}

const props = withDefaults(defineProps<{ rows: BarRow[]; title: string; legend?: boolean; labelWidth?: string }>(), {
  legend: true,
  labelWidth: '42%',
})

const scale = computed(() => {
  const vals = props.rows.map((r) => r.value).filter((v): v is number => v !== null && Number.isFinite(v))
  const lo = Math.min(0, ...vals)
  const hi = Math.max(0, ...vals)
  const span = hi - lo || 1
  return { lo, span, zero: (-lo / span) * 100 }
})

function bar(v: number) {
  const { lo, span } = scale.value
  return { left: `${((Math.min(v, 0) - lo) / span) * 100}%`, width: `${Math.max((Math.abs(v) / span) * 100, 0.4)}%` }
}

const hasNegative = computed(() => props.rows.some((r) => r.value !== null && r.value < 0))
</script>

<template>
  <div class="sb" role="table" :aria-label="title">
    <div v-for="r in rows" :key="r.label" class="sb-row" :class="{ em: r.emphasis }" role="row" :style="{ gridTemplateColumns: `${labelWidth} 1fr 84px` }">
      <div class="sb-label" role="rowheader">
        <RouterLink v-if="r.to" :to="r.to">{{ r.label }}</RouterLink>
        <span v-else>{{ r.label }}</span>
        <v-tooltip v-if="r.info" location="top" max-width="340" open-on-click :text="r.info">
          <template #activator="{ props: act }">
            <v-icon v-bind="act" icon="mdi-information-outline" size="15" class="sb-info" tabindex="0" role="button" :aria-label="`What ${r.label} means`" />
          </template>
        </v-tooltip>
        <div v-if="r.sub" class="sb-sub">{{ r.sub }}</div>
      </div>
      <div class="sb-track" role="cell">
        <div class="sb-zero" :style="{ left: `${scale.zero}%` }" />
        <v-tooltip v-if="r.value !== null && Number.isFinite(r.value) && r.value !== 0" location="top" :text="`${r.label}: ${bps(r.value)}${r.tip ? ` · ${r.tip}` : ''}`">
          <template #activator="{ props: act }">
            <div v-bind="act" class="sb-bar" :class="r.value >= 0 ? 'pos' : 'neg'" :style="bar(r.value)" tabindex="0" />
          </template>
        </v-tooltip>
      </div>
      <div class="sb-value num" role="cell" :class="{ muted: r.value === null && r.empty }">{{ r.value === null && r.empty ? r.empty : bps(r.value) }}</div>
    </div>
    <div v-if="legend" class="sb-key">
      <span><i class="sw pos" /> cost: worse than CoinGecko's price</span>
      <span v-if="hasNegative"><i class="sw neg" /> better than CoinGecko's price</span>
    </div>
  </div>
</template>

<style scoped>
.sb-row {
  display: grid;
  align-items: center;
  gap: 12px;
  padding: 5px 0;
}
.sb-row + .sb-row {
  border-top: 1px solid var(--chart-grid);
}
.sb-row.em {
  font-weight: 600;
}
.sb-label {
  font-size: 0.875rem;
  min-width: 0;
  overflow-wrap: anywhere;
}
.sb-info {
  margin-left: 5px;
  vertical-align: -2px;
  color: var(--text-secondary);
  cursor: help;
}
.sb-info:hover,
.sb-info:focus-visible {
  color: var(--text-primary);
}
.sb-sub {
  font-size: 0.75rem;
  color: var(--text-secondary);
  font-weight: 400;
}
.sb-track {
  position: relative;
  height: 22px;
}
.sb-zero {
  position: absolute;
  top: 0;
  bottom: 0;
  width: 1px;
  background: var(--chart-axis);
}
.sb-bar {
  position: absolute;
  top: 5px;
  height: 12px;
  cursor: default;
}
.sb-bar.pos {
  background: var(--chart-cost);
  border-radius: 0 4px 4px 0;
}
.sb-bar.neg {
  background: var(--chart-gain);
  border-radius: 4px 0 0 4px;
}
.sb-value {
  text-align: right;
  font-size: 0.875rem;
  color: var(--text-primary);
  white-space: nowrap;
}
.sb-key {
  display: flex;
  gap: 18px;
  flex-wrap: wrap;
  margin-top: 10px;
  font-size: 0.75rem;
  color: var(--text-secondary);
}
.sw {
  display: inline-block;
  width: 10px;
  height: 10px;
  border-radius: 2px;
  margin-right: 5px;
  vertical-align: -1px;
}
.sw.pos {
  background: var(--chart-cost);
}
.sw.neg {
  background: var(--chart-gain);
}
</style>
