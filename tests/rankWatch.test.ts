// The rank-up overlay plays exactly once per real promotion: across restarts, with an empty
// localStorage, and with the dev build and the installed app taking turns on one database.
// Run: npm test (bundles with esbuild, runs on node:test).
import { test } from "node:test";
import assert from "node:assert/strict";
import { createRankWatch, type RankWatchState } from "../src/views/games/rank/rankWatch";
import type { EarnRates, RankPos } from "../src/lib/ipc";

const RATES = { divisionCoins: 58, tierCoins: [0, 230, 460, 690, 1035, 1380, 2300] } as unknown as EarnRates;
const NAMES = ["Bronze", "Silver", "Gold", "Platinum", "Diamond", "Master", "Champion"];

/** The database: rank plus `rank_seen` with the same rule as mark_rank_seen_with in economy.rs. */
function backend(tier = 0, division = 0) {
  const step = (r: RankPos) => Math.min(6, r.tier) * 3 + (r.tier >= 6 ? 0 : r.division ?? 0);
  const db = { rank: { tier, division } as RankPos, seen: null as number | null };
  return {
    promoteTo(tier: number, division: number | null) { db.rank = { tier, division }; },
    mark(r: RankPos) {
      const cur = step(db.rank);
      const s = Math.min(step(r), cur);
      if (db.seen == null || s > db.seen || db.seen > cur) db.seen = s;
    },
    state(): RankWatchState {
      const t = db.rank.tier;
      const seen = db.seen == null ? null : { tier: Math.floor(db.seen / 3), division: db.seen >= 18 ? null : db.seen % 3 };
      return {
        rank: { tier: t, tierId: NAMES[t].toLowerCase(), tierName: NAMES[t], division: t >= 6 ? null : db.rank.division, rp: 0, totalRp: 0 },
        rankSeen: seen,
        earnRates: RATES,
      };
    },
  };
}

/** One page load (dev build or installed app): its own memory, nothing in localStorage. */
const page = (db: ReturnType<typeof backend>) => createRankWatch((r) => db.mark(r));

test("first start marks the current rank and celebrates nothing", () => {
  const db = backend(0, 2);
  assert.equal(page(db).check(db.state()), null);
  assert.deepEqual(db.state().rankSeen, { tier: 0, division: 2 });
});

test("a promotion plays once, never again after restarts", () => {
  const db = backend(0, 2);
  page(db).check(db.state());
  db.promoteTo(1, 0); // Bronze III to Silver I (a dictation reward)
  const due = page(db).check(db.state());
  assert.ok(due);
  assert.deepEqual(due.from, { tier: 0, division: 2 });
  assert.deepEqual(due.promotions.map((p) => [p.kind, p.tierName, p.coins]), [["tier", "Silver", 230]]);
  for (let i = 0; i < 5; i++) assert.equal(page(db).check(db.state()), null, `restart ${i + 1}`);
});

test("dev build and installed app share one database: each promotion plays once in total", () => {
  // Measured in Remo's WebView2 storage: http://127.0.0.1:1433 had seen Silver I, http://tauri.localhost
  // still Bronze III, so the installed app would have replayed Silver with its 230 coins.
  const db = backend(0, 0);
  const dev = page(db), app = page(db);
  dev.check(db.state());
  let shown = 0;
  for (const [tier, division] of [[0, 1], [0, 2], [1, 0]] as const) {
    db.promoteTo(tier, division);
    // Remo switches builds between promotions; both open Games.
    for (const p of [dev, app, page(db), page(db)]) if (p.check(db.state())) shown++;
  }
  assert.equal(shown, 3);
});

test("a page with an older view can not bring a promotion back", () => {
  const db = backend(0, 2);
  const stale = page(db);
  stale.check(db.state());
  db.promoteTo(1, 0);
  assert.ok(page(db).check(db.state()));
  // The stale page marks Bronze III again (what its old state said); the database keeps Silver I.
  stale.markSeen({ tier: 0, division: 2 });
  assert.deepEqual(db.state().rankSeen, { tier: 1, division: 0 });
  assert.equal(page(db).check(db.state()), null);
});

test("a results screen marks before it publishes: the watcher does not play it a second time", () => {
  const db = backend(0, 2);
  const p = page(db);
  p.check(db.state());
  const before = db.state(); // the state the backend sent before its own write landed
  db.promoteTo(1, 0);
  p.markSeen({ tier: 1, division: 0 }); // ResultsCard / Developer "Rank up"
  const published = { ...db.state(), rankSeen: before.rankSeen }; // award state: seen not yet stored
  assert.equal(p.check(published), null);
});

test("a reset starts over without an overlay", () => {
  const db = backend(2, 1);
  const p = page(db);
  p.check(db.state());
  db.promoteTo(0, 0);
  assert.equal(p.check(db.state()), null);
  assert.deepEqual(db.state().rankSeen, { tier: 0, division: 0 });
});
