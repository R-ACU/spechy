// Rank rules the page needs for display: rewards per tier (mirrors the promotion rewards in
// src-tauri/src/economy.rs, which stays the single source of truth) and the ladder order. The
// "last rank the player saw" lives in the database, see rankWatch.ts.
import type { BoxId, EarnRates, Promotion, RankPos, RankState } from "../../../lib/ipc";
import { CHAMPION_TIER, RANK_TIER_NAMES } from "./rankArt";

export const RP_PER_DIVISION = 100;

export interface TierReward { coins: number; box: BoxId | null; title: string | null }

/** Box and title per tier (index 0 Bronze is the start and pays nothing). Coins come from the backend (`EarnRates.tierCoins`). */
const TIER_EXTRAS: readonly { box: BoxId | null; title: string | null }[] = [
  { box: null, title: null },
  { box: "basic", title: null },
  { box: "premium", title: null },
  { box: "premium", title: null },
  { box: "mythic", title: null },
  { box: "mythic", title: null },
  { box: null, title: "Champion" },
];

/** Reward for reaching a tier, with the coins the backend pays (boost included). */
export const tierReward = (tier: number, rates: EarnRates): TierReward => ({ coins: rates.tierCoins[tier] ?? 0, ...TIER_EXTRAS[tier] });

export const BOX_NAMES: Record<BoxId, string> = { basic: "Basic box", premium: "Premium box", mythic: "Mythic box" };

export type { RankPos };

/** Position on the ladder: Bronze I = 0, Bronze II = 1, ..., Champion = 18. */
export const rankStep = (r: RankPos) => Math.min(CHAMPION_TIER, r.tier) * 3 + (r.tier >= CHAMPION_TIER ? 0 : r.division ?? 0);

/** The promotions between two ladder positions, in order (what the backend paid on the way). */
export function promotionsBetween(from: RankPos, to: RankPos, rates: EarnRates): Promotion[] {
  const out: Promotion[] = [];
  let tier = from.tier, div = from.tier >= CHAMPION_TIER ? 0 : from.division ?? 0;
  const end = rankStep(to);
  while (tier * 3 + div < end && tier < CHAMPION_TIER) {
    if (div < 2) {
      div += 1;
      out.push({ kind: "division", tier, tierName: RANK_TIER_NAMES[tier], division: div, coins: rates.divisionCoins, boxKey: null, title: null });
    } else {
      tier += 1;
      div = 0;
      const r = tierReward(tier, rates);
      out.push({ kind: "tier", tier, tierName: RANK_TIER_NAMES[tier], division: tier >= CHAMPION_TIER ? null : 0, coins: r.coins, boxKey: r.box, title: r.title });
    }
  }
  return out;
}

// The seen rank used to sit in localStorage under this key, once per origin (dev build and
// installed app apart); it is in the database now. Drop the stale copy.
try { localStorage.removeItem("spechy.rank.seen"); } catch { /* storage blocked */ }

export const posOf = (r: RankState): RankPos => ({ tier: r.tier, division: r.division });
