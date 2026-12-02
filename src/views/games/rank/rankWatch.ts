// Decides when a promotion nobody showed yet gets its rank-up overlay. The "last rank the player
// saw" lives in the database (`EconomyState.rankSeen`, econ_meta `rank_seen`), never in the page's
// localStorage: localStorage is per origin, so the dev build (http://127.0.0.1:1433) and the
// installed app (http://tauri.localhost) each kept their own copy and replayed every promotion
// the other one had already shown. The in-memory `local` only covers the moment between a
// caller marking a rank and the next state from the backend carrying it.
import type { EarnRates, Promotion, RankPos, RankState } from "../../../lib/ipc";
import { promotionsBetween, rankStep } from "./rankRules";

export interface RankWatchState { rank: RankState; rankSeen: RankPos | null; earnRates: EarnRates }
export interface RankUpDue { from: RankPos; promotions: Promotion[] }

export interface RankWatch {
  /** The player has seen this rank (its promotions are shown by the caller, or skipped). */
  markSeen(r: RankPos): void;
  /** A new economy state: the promotions to celebrate now, or null. Marks them seen. */
  check(s: RankWatchState): RankUpDue | null;
}

const pos = (r: RankPos): RankPos => ({ tier: r.tier, division: r.division });

/** `persist` stores the seen rank in the backend (shared by every build that opens the database). */
export function createRankWatch(persist: (r: RankPos) => void): RankWatch {
  let local: RankPos | null = null;

  const markSeen = (r: RankPos) => {
    local = pos(r);
    persist(local);
  };

  /** The higher of what this page marked and what the backend knows (another build may be ahead). */
  const seen = (backend: RankPos | null): RankPos | null => {
    if (!backend) return local;
    if (!local) return backend;
    return rankStep(backend) > rankStep(local) ? backend : local;
  };

  return {
    markSeen,
    check(s) {
      const cur = pos(s.rank);
      const last = seen(s.rankSeen);
      if (!last || rankStep(cur) < rankStep(last)) {
        // Nothing stored yet (first run, or first start after the move to the database), or a
        // reset: start counting here, nothing to celebrate.
        markSeen(cur);
        return null;
      }
      if (rankStep(cur) === rankStep(last)) return null;
      markSeen(cur);
      return { from: last, promotions: promotionsBetween(last, cur, s.earnRates) };
    },
  };
}
