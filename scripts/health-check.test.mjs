/** evaluate() flags every outage mode seen on devnet, and stays quiet when healthy. */
import assert from "node:assert/strict";
import test from "node:test";
import { evaluate, sendAlerts } from "./health-check.mjs";

const limits = { minSolKeeper: 1, minSolBot: 0.1, maxOracleAgeS: 30, maxPythAgeS: 120, maxTickAgeS: 30, maxCommitAgeS: 25200, maxSourceAgeS: 900, maxLandedAgeS: 120, skip: [] };
const now = 1_800_000_000_000;
const healthy = () => ({
  nowMs: now,
  status: { running: true, healthy: true, healthReasons: [], lastTickAt: now - 1000, marketOpen: true, markets: {
    "A-PERP": { reporter: { source: "PreStocks A", sourceAsOf: null, lastLandedAt: now - 3_000 }, keeper: { lastCommitAt: now - 60_000 } },
    "S-PERP": { reporter: { source: "Equinox Index S (http://127.0.0.1:8787)", sourceAsOf: now / 1000 - 120, stopped: null, lastLandedAt: now - 3_000 }, keeper: { lastCommitLandedAt: now - 5 * 3600_000 } },
  } },
  balances: { keeper: { address: "K", sol: 5 }, maker: { address: "M", sol: 1 }, taker: { address: "T", sol: 1 } },
  snapshots: { "A-PERP": now / 1000 - 4, "S-PERP": now / 1000 - 3 },
});

test("healthy system has no problems", () => assert.deepEqual(evaluate(healthy(), limits), []));

test("each failure mode is reported", () => {
  const cases = {
    "not running": (h) => { h.status.running = false; },
    "last tick": (h) => { h.status.lastTickAt = now - 120_000; },
    "keeper wallet": (h) => { h.balances.keeper.sol = 0.000654; },
    "maker wallet": (h) => { h.balances.maker.sol = 0.01; },
    "oracle snapshot 117": (h) => { h.snapshots["A-PERP"] = now / 1000 - 117 * 3600; },
    "unreadable": (h) => { h.snapshots["A-PERP"] = null; },
    "rollup commit": (h) => { h.status.markets["A-PERP"].keeper.lastCommitAt = now - 9 * 24 * 3600_000; },
  };
  for (const [expected, mutate] of Object.entries(cases)) {
    const h = healthy(); mutate(h);
    assert.ok(evaluate(h, limits).some((p) => p.includes(expected.split(" ")[0] === "oracle" ? "oracle snapshot" : expected.split(" ")[0])), expected);
  }
});

test("index markets: a stale or stopped source, posts that stopped landing, the service's own reasons", () => {
  const cases = {
    "price source 1000s old": (h) => { h.status.markets["S-PERP"].reporter.sourceAsOf = now / 1000 - 1000; },
    "price source unreadable (index unreachable": (h) => { Object.assign(h.status.markets["S-PERP"].reporter, { sourceAsOf: null, stopped: "index unreachable: timeout" }); },
    "S-PERP last landed price post 300s ago": (h) => { h.status.markets["S-PERP"].reporter.lastLandedAt = now - 300_000; },
    "market maker: SPACEX-PERP: no price post has landed since start": (h) => { Object.assign(h.status, { healthy: false, healthReasons: ["SPACEX-PERP: no price post has landed since start"] }); },
    // The keeper cycle is 6 h and the limit 7 h: 8 h without a landed commit is a problem, 5 h is not.
    "S-PERP last rollup commit 480 min": (h) => { h.status.markets["S-PERP"].keeper.lastCommitLandedAt = now - 8 * 3600_000; },
  };
  for (const [expected, mutate] of Object.entries(cases)) {
    const h = healthy(); mutate(h);
    const problems = evaluate(h, limits);
    assert.ok(problems.some((p) => p.includes(expected)), `${expected}: ${problems.join(" | ")}`);
  }
  // A PreStocks market has no source age to check, and a null landing time (fresh restart) is unknown.
  const h = healthy();
  h.status.markets["S-PERP"].reporter.lastLandedAt = null;
  assert.deepEqual(evaluate(h, limits), []);
});

test("a Pyth market is only checked while its session is open; reporter markets always", () => {
  const h = healthy();
  h.status.marketOpen = false;
  h.status.markets["T-PERP"] = { keeper: {} }; // Pyth-priced, no reporter
  h.snapshots["T-PERP"] = 1;
  assert.deepEqual(evaluate(h, limits), []);
  h.snapshots["A-PERP"] = 1; // reporter market, stale
  assert.equal(evaluate(h, limits).length, 1);
  h.snapshots["A-PERP"] = now / 1000 - 4;
  // Pyth markets tolerate their ~30 s refresh cadence but not minutes of silence.
  const p = healthy();
  p.status.markets = { "T-PERP": { keeper: {} } };
  p.snapshots = { "T-PERP": now / 1000 - 60 };
  assert.deepEqual(evaluate(p, limits), []);
  p.snapshots["T-PERP"] = now / 1000 - 300;
  assert.equal(evaluate(p, limits).length, 1);
});

test("a null last commit (fresh restart) is unknown, and skipped markets are ignored", () => {
  const h = healthy();
  h.status.markets["A-PERP"].keeper.lastCommitAt = null;
  assert.deepEqual(evaluate(h, limits), []);
  h.snapshots["A-PERP"] = null;
  assert.deepEqual(evaluate(h, { ...limits, skip: ["A-PERP"] }), []);
});

test("alerts go out as plain text and as JSON, and a dead webhook does not throw", async () => {
  const posts = [];
  const post = async (url, init) => { posts.push({ url, type: init.headers["content-type"], body: init.body }); if (url.includes("dead")) throw new Error("ECONNREFUSED"); };
  await sendAlerts("Equinox health check failed:\n- x", { ALERT_WEBHOOK: "https://ntfy.sh/topic", ALERT_WEBHOOK_URL: "https://dead.example/hook" }, post);
  assert.deepEqual(posts.map((p) => [p.url, p.type.split(";")[0]]), [["https://ntfy.sh/topic", "text/plain"], ["https://dead.example/hook", "application/json"]]);
  assert.equal(posts[0].body, "Equinox health check failed:\n- x");
  assert.equal(JSON.parse(posts[1].body).content, "Equinox health check failed:\n- x");
  posts.length = 0;
  await sendAlerts("m", {}, post);
  assert.equal(posts.length, 0);
});
