<script setup lang="ts">
// Credit for data shown nearby, as CoinGecko's attribution guide asks: CoinGecko for prices,
// GeckoTerminal for on-chain pool data. Fill Tax's own numbers say so.
defineProps<{ kind: 'coingecko' | 'geckoterminal' | 'both' | 'ours' }>()
</script>

<template>
  <div class="attribution">
    <template v-if="kind === 'coingecko' || kind === 'both'">
      Data provided by <a href="https://www.coingecko.com/en/api" target="_blank" rel="noopener">CoinGecko</a><span v-if="kind === 'both'"> · </span>
    </template>
    <template v-if="kind === 'geckoterminal' || kind === 'both'">
      On-chain data provided by <a href="https://www.geckoterminal.com" target="_blank" rel="noopener">GeckoTerminal</a>
    </template>
    <template v-if="kind === 'ours'">
      Computed by Fill Tax from Solana transactions, against prices from
      <a href="https://www.coingecko.com/en/api" target="_blank" rel="noopener">CoinGecko</a>
    </template>
  </div>
</template>
