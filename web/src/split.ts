// The cost split of a group of fills ("Where it goes"), shared by the check and the token page.
// Each row carries an explanation for its (i) tooltip; the wording follows the Method page.

import type { Agg, N } from './api'
import type { BarRow } from './components/SignedBars.vue'
import { bps, count } from './format'

/** `median` is the headline the page shows for the same fills, to tell it apart from the average. */
export function splitRows(a: Agg, median?: N): BarRow[] {
  return [
    {
      label: 'Venue gap',
      sub: "pool's price before the trade vs CoinGecko's",
      value: a.avg_venue_gap,
      info:
        "How far the pool's price just before the trade was from CoinGecko's price. Negative: the pool was better than " +
        "CoinGecko's price for the trader (cheaper to buy, richer to sell), so the trade started ahead. Positive: it started " +
        "behind. CoinGecko's on-chain price follows recent trades, which already paid their fees and impact, so when most " +
        "recent trades were buys the pool's own price can sit below it: buyers start ahead and sellers behind.",
    },
    {
      label: 'Fee + price impact',
      sub: `incl. platform and bot fees, ${bps(a.avg_platform_fee)}`,
      value: a.avg_fee_impact,
      info:
        "What the trade paid on top of the pool's own price before it: the pool's fee, the price moving against the trade as " +
        'it fills (more for bigger trades), and fees sent to platforms, bots, routers or token creators. Together with the venue ' +
        "gap it is how far the trade's price ended up from CoinGecko's.",
    },
    {
      label: 'Sandwich loss',
      value: a.avg_sandwich,
      info:
        "How far a bot's front-run moved the pool's price just before the trade, when the same bot bought before it and sold " +
        'after it in the same block. Zero for fills that were not sandwiched, so the average is small unless sandwiches are common.',
    },
    {
      label: 'Unsplit',
      sub: `${count(a.unsplit_fills)} fills through pools we can't price`,
      value: a.avg_unsplit,
      info:
        "Swaps on pools whose price before the trade can't be read (some private market makers and order books, Raydium " +
        'LaunchLab, Meteora DBC, Pump.fun curves quoted in a token other than SOL), or routed through a token CoinGecko has no ' +
        'price for. Their venue gap and fee + impact are counted here together.',
    },
    {
      label: 'Residual',
      sub: "what the legs don't explain",
      value: a.avg_residual,
      info:
        "The fill's total cost minus the parts above: dust left in tokens the route passed through, or legs in the same " +
        'transaction that were not the trader\'s. Shown rather than hidden; small when the split is working.',
    },
    {
      label: 'Landing',
      sub: 'priority fee + tip',
      value: a.avg_landing,
      info:
        "The priority fee and any tip to a landing service (Jito and others), at SOL's price, as a share of the trade. The " +
        "5,000-lamport base fee is left out. It's paid on top of the swap, so it's added to make the all-in cost.",
    },
    {
      label: 'All-in, average',
      sub: median !== undefined && median !== null ? `the headline is the median: ${bps(median)}` : undefined,
      value: a.avg_all_in,
      emphasis: true,
      info:
        'The rows above added up: the average all-in cost of these fills. The headline is their median instead, the cost the ' +
        'middle fill paid. The split uses averages because averages add up and medians do not. A few very cheap or very ' +
        'expensive fills pull the average away from the median, which is why the two differ.',
    },
  ]
}
