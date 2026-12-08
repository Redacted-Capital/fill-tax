<script setup lang="ts">
// Median all-in cost by hour of day (UTC): one column per hour from a zero baseline, a tooltip
// per column, and a table view with every value.
import { computed, ref } from 'vue'
import type { FillFilter, Group } from '@/api'
import { fillsLink } from '@/api'
import { bps, count } from '@/format'

const props = defineProps<{ groups: Group[]; filter: FillFilter }>()
const asTable = ref(false)

const hours = computed(() =>
  Array.from({ length: 24 }, (_, h) => {
    const g = props.groups.find((x) => Number(x.key) === h)
    const v = g?.all_in_q?.[0]
    return { h, g, v: v !== null && v !== undefined && Number.isFinite(v) ? v : null }
  }),
)

const scale = computed(() => {
  const vals = hours.value.map((x) => x.v).filter((v): v is number => v !== null)
  const lo = Math.min(0, ...vals)
  const hi = Math.max(0, ...vals)
  return { lo, hi, span: hi - lo || 1 }
})

function col(v: number) {
  const { lo, span } = scale.value
  return { bottom: `${((Math.min(v, 0) - lo) / span) * 100}%`, height: `${Math.max((Math.abs(v) / span) * 100, 0.8)}%` }
}

const zero = computed(() => `${(-scale.value.lo / scale.value.span) * 100}%`)
const label = (h: number) => `${String(h).padStart(2, '0')}:00`
</script>

<template>
  <div>
    <div class="d-flex justify-end mb-1">
      <v-btn size="x-small" variant="text" :prepend-icon="asTable ? 'mdi-chart-bar' : 'mdi-table'" @click="asTable = !asTable">
        {{ asTable ? 'Chart' : 'Table' }}
      </v-btn>
    </div>
    <div v-if="!asTable" class="hc" role="img" :aria-label="`Median all-in cost by hour, UTC`">
      <div class="hc-y">
        <span class="num">{{ bps(scale.hi) }}</span>
        <span v-if="scale.lo < 0" class="num">{{ bps(scale.lo) }}</span>
      </div>
      <div class="hc-plot">
        <div class="hc-zero" :style="{ bottom: zero }" />
        <div v-for="x in hours" :key="x.h" class="hc-slot">
          <v-tooltip v-if="x.v !== null && x.g" location="top">
            <template #activator="{ props: act }">
              <RouterLink v-bind="act" :to="fillsLink({ ...filter, hour: x.h })" class="hc-col" :class="x.v >= 0 ? 'pos' : 'neg'" :style="col(x.v)" :aria-label="`${label(x.h)} UTC: ${bps(x.v)}`" />
            </template>
            {{ label(x.h) }} UTC: median all-in {{ bps(x.v) }} · {{ count(x.g.fills) }} fills
          </v-tooltip>
        </div>
      </div>
      <div class="hc-x">
        <span v-for="x in hours" :key="x.h" class="num">{{ x.h % 3 === 0 ? String(x.h).padStart(2, '0') : '' }}</span>
      </div>
    </div>
    <v-table v-else density="compact" class="num">
      <thead>
        <tr><th>Hour (UTC)</th><th class="text-right">Fills</th><th class="text-right">Median all-in</th><th class="text-right">p90 all-in</th></tr>
      </thead>
      <tbody>
        <tr v-for="x in hours.filter((y) => y.g)" :key="x.h">
          <td><RouterLink :to="fillsLink({ ...filter, hour: x.h })">{{ label(x.h) }}</RouterLink></td>
          <td class="text-right">{{ count(x.g!.fills) }}</td>
          <td class="text-right">{{ bps(x.g!.all_in_q[0]) }}</td>
          <td class="text-right">{{ bps(x.g!.all_in_q[2]) }}</td>
        </tr>
      </tbody>
    </v-table>
  </div>
</template>

<style scoped>
.hc {
  display: grid;
  grid-template-columns: 64px 1fr;
  grid-template-rows: 150px 18px;
  column-gap: 8px;
}
.hc-y {
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  align-items: flex-end;
  font-size: 0.6875rem;
  color: var(--text-secondary);
}
.hc-plot {
  position: relative;
  display: flex;
  gap: 2px;
  border-left: 1px solid var(--chart-grid);
}
.hc-zero {
  position: absolute;
  left: 0;
  right: 0;
  height: 1px;
  background: var(--chart-axis);
}
.hc-slot {
  position: relative;
  flex: 1;
  display: flex;
  justify-content: center;
}
.hc-col {
  position: absolute;
  width: min(70%, 24px);
}
.hc-col.pos {
  background: var(--chart-cost);
  border-radius: 4px 4px 0 0;
}
.hc-col.neg {
  background: var(--chart-gain);
  border-radius: 0 0 4px 4px;
}
.hc-x {
  grid-column: 2;
  display: flex;
  gap: 2px;
  font-size: 0.6875rem;
  color: var(--text-secondary);
}
.hc-x span {
  flex: 1;
  text-align: center;
}
</style>
