<script setup lang="ts">
import Attribution from '@/components/Attribution.vue'
</script>

<template>
  <div class="prose">
    <div class="page-head">
      <h1>Method</h1>
      <p>How Fill Tax gets from Solana transactions to the numbers on this site, and where those numbers stop being reliable.</p>
    </div>

    <v-card class="pa-6">
      <h2>What is captured</h2>
      <p>
        A watchlist of long-tail Solana tokens is rebuilt every day from CoinGecko's on-chain pool and coin megafilters: tokens in
        pools with at least $25,000 of liquidity and of daily volume, tokenized stocks that pools are quoted in, and Solana tokens
        listed on major exchanges as a comparison group. Stablecoins, liquid staking tokens and copycat symbols are left out.
      </p>
      <p>
        Every successful transaction that touches a watchlist token, or one of the pools whose swap instructions don't name the
        mint, is streamed from a Yellowstone gRPC feed as it lands. Swaps are found from the token movements under each program
        call, so new DEXes and private market makers show up without code for each.
      </p>

      <h2>The reference price</h2>
      <p>
        Each token's USD price comes from CoinGecko's on-chain token price (<code>/onchain/simple/networks/solana/token_price</code>),
        polled every 60 seconds in batches of 100 tokens. A fill is valued at the price interpolated to its block time between the
        polls either side, and not at all if no poll is within three intervals (3 minutes).
      </p>
      <p>
        CoinGecko's price for a token comes from its top pools and recent trades, not from the pool a fill hit at that moment. So
        the venue gap of a single fill can be either sign, and a negative cost is real: the trader got more than CoinGecko's price
        said the tokens were worth.
      </p>

      <h2>How a fill's cost is split</h2>
      <p>
        A trader fill is a transaction in which one wallet gives one asset and gets another, one of them a watchlist token. Its
        cost is the value given minus the value received, at CoinGecko's prices, in basis points (0.01%) of the value given.
        Positive is a cost.
      </p>
      <ul>
        <li><strong>Venue gap</strong>: the pool's price just before the trade against CoinGecko's price.</li>
        <li>
          <strong>Fee + price impact</strong>: what the pool paid out against its own price before the trade, plus fees the swap
          sent to third parties and platform or bot fees the trader paid.
        </li>
        <li><strong>Sandwich loss</strong>: how far a front-run in the same block moved the pool's price before the trade.</li>
        <li>
          <strong>Unsplit</strong>: for swaps on pools whose price before the trade we can't read (some private market makers and
          order books, Raydium LaunchLab, Meteora DBC, Pump.fun curves quoted in a token other than SOL), or routes through a token
          without a CoinGecko price, venue gap and fee + impact are shown together.
        </li>
        <li><strong>Residual</strong>: what the legs don't explain. It is shown, not hidden.</li>
        <li>
          <strong>Landing</strong>: the priority fee plus any tip to a landing service, valued at SOL's price. The base fee of 5,000
          lamports per signature is left out. <strong>All-in</strong> is the total plus landing.
        </li>
      </ul>
      <p>
        The pool's price before a swap comes from its vault balances or from the pool's own swap event (Orca Whirlpool, Raydium
        CLMM, CPMM and AMM v4, Meteora DLMM and DAMM v2, PancakeSwap v3, Byreal, Pump.fun and PumpSwap). A pool price that doesn't
        bracket the swap's own fill is dropped and the swap counts as unsplit.
      </p>
      <p>
        Rent a trader deposits to open accounts (token accounts, a DEX's per-user account) is taken out of what they paid, since it
        can be reclaimed. Rent paid to open someone else's account stays in, as a cost.
      </p>

      <h2>Medians, averages and samples</h2>
      <p>
        Headline costs are medians, with the 75th and 90th percentiles for the bad cases. Cost splits show averages instead, because
        averages of the parts add up to the average total and medians don't. Percentiles are exact up to 8,192 fills in a group and
        estimated from a random sample of 8,192 above that.
      </p>
      <h3 id="outliers">Outliers</h3>
      <p>
        Fills whose total cost or venue gap is beyond ±2,000 bps (20%) are left out of medians, averages and rankings, and listed
        separately with their transactions. That far from CoinGecko's price the reference is usually the problem: a price from a thin
        or stale pool, or a token quoted in another token whose own price is off. Some are real (a huge order on a thin curve), and
        they stay one click away. So are dust fills whose landing cost is over 2,000 bps: a normal priority fee on a swap worth a
        fraction of a cent comes to millions of bps, and a single one would swamp every average it is in.
      </p>

      <h2>The pre-trade check</h2>
      <p>
        For a token, a size and a side, the check takes the last 7 days of fills of that token on that side whose value is within a
        factor of 2 of the size, then 4, then 10, and uses the narrowest band with at least 30 fills. With fewer than 30 in every band
        it uses the widest band if it has 5 fills, else every size, and says so.
      </p>
      <ul>
        <li><strong>Expected all-in cost</strong>: the median all-in cost of those fills, with the 75th and 90th percentiles.</li>
        <li><strong>Cheapest route and venue seen</strong>: the lowest median all-in cost among routes or DEX paths with at least 5 fills.</li>
        <li><strong>Sandwich rate</strong>: the share of those fills, and of the token's fills of every size, that were sandwiched.</li>
        <li>
          <strong>Suggested slippage</strong>: from fully priced fills in the band (at least 20), the 90th percentile of fee + impact +
          sandwich loss minus its median, rounded up to 5 bps, and never under 10 bps. A swap quote already includes the typical fee
          and impact, so the tolerance only has to cover how much worse a bad fill gets. It doesn't cover the price moving between
          quote and block, so a fast-moving token needs more; a much looser setting mostly gives sandwich bots room.
        </li>
      </ul>

      <h2>Sandwiches</h2>
      <p>
        A sandwich is a buy and a sell on one pool by the same wallet in the same block, the sell returning more than the buy cost,
        with someone else's trade in the buy's direction between them. Volume bots that buy and sell back at a loss aren't counted.
      </p>

      <h2>The cross-check</h2>
      <p>
        Every day the busiest watched pools are compared with CoinGecko's own trade feed for them, by transaction signature: the
        share of CoinGecko's trades (in slots we captured) that we have, the share of ours that CoinGecko lists, and how far the
        amounts differ. On Pump.fun and some PumpSwap pools CoinGecko lists pool-side amounts before the venue's fee, so the gap
        there is the fee.
      </p>

      <h2>Limits</h2>
      <ul>
        <li>Failed transactions aren't captured, so a swap that failed on slippage costs nothing here.</li>
        <li>The landing cost of a fill is its own priority fee and tip; retries that never landed aren't seen.</li>
        <li>Arbitrage round trips (a wallet ending with no change in long-tail tokens) aren't trader fills and are left out.</li>
        <li>Times are block times, in UTC.</li>
      </ul>

      <h2>Data</h2>
      <p>
        Token prices, the watchlist, pool lists and the trade feed for the cross-check come from the CoinGecko API, with on-chain data
        from GeckoTerminal. Swaps come from Solana mainnet. The costs, sandwiches, checks and suggestions are computed by Fill Tax;
        CoinGecko doesn't endorse them. The code is open source.
      </p>
      <Attribution kind="both" />
    </v-card>
  </div>
</template>
