<script setup lang="ts">
// The pre-trade check's form, in two layouts: "hero", the large card the site opens on, and "bar",
// one row above a check's results.
import { computed } from 'vue'
import { count } from '@/format'

export interface Pick {
  mint: string
  symbol: string
  label: string
  fills: number
}

const props = defineProps<{ picks: Pick[]; layout: 'hero' | 'bar'; loading?: boolean }>()
const token = defineModel<string | null>('token', { required: true })
const size = defineModel<string>('size', { required: true })
const side = defineModel<string>('side', { required: true })
const emit = defineEmits<{ submit: [] }>()

const SIZES = [10, 100, 1000, 10000]
const sizeLabel = (v: number) => (v >= 1000 ? `$${v / 1000}k` : `$${v}`)
const popular = computed(() => props.picks.slice(0, 6))
const spendLabel = computed(() => (side.value === 'sell' ? 'You sell, worth' : side.value === 'buy' ? 'You spend' : 'Trade size'))
const ready = computed(() => !!(token.value ?? '').trim() && Number(size.value) > 0)

function pick(mint: string) {
  token.value = mint
  emit('submit')
}
</script>

<template>
  <v-form v-if="layout === 'hero'" class="hero-form" @submit.prevent="emit('submit')">
    <div class="top">
      <v-btn-toggle v-model="side" mandatory density="compact" color="primary" variant="outlined" divided>
        <v-btn value="buy">Buy</v-btn>
        <v-btn value="sell">Sell</v-btn>
      </v-btn-toggle>
      <span class="muted small">based on the last 7 days</span>
    </div>

    <div class="panel">
      <label class="panel-label" for="check-size">{{ spendLabel }}</label>
      <div class="size-row">
        <span class="dollar">$</span>
        <input id="check-size" v-model="size" class="size-input num" type="number" min="0" step="any" inputmode="decimal" />
      </div>
      <div class="chips">
        <v-chip v-for="v in SIZES" :key="v" size="small" variant="outlined" :color="Number(size) === v ? 'primary' : undefined" @click="size = String(v)">
          {{ sizeLabel(v) }}
        </v-chip>
      </div>
    </div>

    <div class="panel">
      <div class="panel-label">{{ side === 'sell' ? 'of token' : 'on token' }}</div>
      <v-combobox
        v-model="token"
        :items="picks"
        item-title="label"
        item-value="mint"
        :return-object="false"
        placeholder="Symbol, name or mint"
        variant="plain"
        density="compact"
        class="token-input"
        hide-details
        clearable
        aria-label="Token"
      >
        <template #item="{ props: p, item }">
          <v-list-item v-bind="p" :subtitle="`${count(item.raw.fills)} fills this week`" />
        </template>
      </v-combobox>
    </div>

    <v-btn type="submit" color="primary" block size="x-large" :loading="loading" :disabled="!ready" class="go">
      Check what it really costs
    </v-btn>

    <div v-if="popular.length" class="popular">
      <span class="muted small">Most traded this week:</span>
      <v-chip v-for="p in popular" :key="p.mint" size="small" variant="tonal" @click="pick(p.mint)">{{ p.symbol }}</v-chip>
    </div>
  </v-form>

  <v-card v-else class="pa-4 mb-5">
    <v-form @submit.prevent="emit('submit')">
      <v-row dense align="center">
        <v-col cols="12" md="5">
          <v-combobox
            v-model="token"
            :items="picks"
            item-title="label"
            item-value="mint"
            :return-object="false"
            label="Token (symbol or mint)"
            density="comfortable"
            hide-details
            clearable
          >
            <template #item="{ props: p, item }">
              <v-list-item v-bind="p" :subtitle="`${count(item.raw.fills)} fills this week`" />
            </template>
          </v-combobox>
        </v-col>
        <v-col cols="6" md="2">
          <v-text-field v-model="size" label="Size" prefix="$" type="number" min="0" density="comfortable" hide-details />
        </v-col>
        <v-col cols="6" md="3">
          <v-btn-toggle v-model="side" mandatory density="comfortable" color="primary" variant="outlined" divided>
            <v-btn value="buy">Buy</v-btn>
            <v-btn value="sell">Sell</v-btn>
            <v-btn value="either">Either</v-btn>
          </v-btn-toggle>
        </v-col>
        <v-col cols="12" md="2">
          <v-btn type="submit" color="primary" block size="large" :loading="loading">Check</v-btn>
        </v-col>
      </v-row>
    </v-form>
  </v-card>
</template>

<style scoped>
.hero-form {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 4px;
}
.panel {
  background: var(--solana-gray-900);
  border: 1px solid var(--solana-gray-800);
  border-radius: var(--radius-md);
  padding: 12px 16px;
}
.panel:focus-within {
  border-color: var(--solana-gray-600);
}
.panel-label {
  display: block;
  font-size: 0.8125rem;
  color: var(--text-secondary);
}
.size-row {
  display: flex;
  align-items: baseline;
  gap: 4px;
}
.dollar {
  font-size: 2rem;
  font-weight: 600;
  color: var(--text-secondary);
}
.size-input {
  flex: 1;
  min-width: 0;
  font: inherit;
  font-size: 2rem;
  font-weight: 600;
  color: var(--text-primary);
  background: transparent;
  border: 0;
  outline: none;
  padding: 2px 0;
  appearance: textfield;
  -moz-appearance: textfield;
}
.size-input::-webkit-outer-spin-button,
.size-input::-webkit-inner-spin-button {
  -webkit-appearance: none;
  margin: 0;
}
.chips {
  display: flex;
  gap: 6px;
  flex-wrap: wrap;
  margin-top: 4px;
}
.token-input :deep(input) {
  font-size: 1.25rem;
  font-weight: 600;
}
.go {
  margin-top: 6px;
}
.popular {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  margin-top: 4px;
}
</style>
