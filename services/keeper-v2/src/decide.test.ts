import { readFileSync } from "node:fs";
import { address, type Address } from "@solana/kit";
import { describe, expect, it } from "vitest";

import * as v2 from "../../../clients/equinox-v2/src/index.ts";
import {
  checkpointDecision,
  checkpointUsers,
  fundingDue,
  health,
  liquidationCandidates,
  makersToConsume,
  nextPost,
  openMarkets,
  type CheckpointPolicy,
} from "./decide.ts";

const fixture = JSON.parse(readFileSync(new URL("../../../clients/equinox-v2/fixtures/v2.json", import.meta.url), "utf8"));
const sample = (name: string) => new Uint8Array(Buffer.from(fixture.samples[name].hex, "hex"));
const A = address("7v54NWdBtkjuAFJrLGsS2SXnuk8nKam81mZJeeYxVFi9");
const B = address("mBKqcnGotbsSb5vNrdyhzZ5EhqZdids9QYiTRckvi7v");
const C = address("FB6f3Bktmk3mTZc1YHHcAsJFPomYvNmGePcgRvom1h3E");

const emptyPosition = (): v2.Position => ({
  market: v2.NO_MARKET, flags: 0, bookEpoch: 0, openOrders: 0, base: 0n, entry: 0n, reservedMargin: 0n, fundingIndex: 0n, ckptSeen: 0n, openLots: 0n,
});

function user(owner: Address, collateral: bigint, positions: Partial<v2.Position>[] = [], extra: Partial<v2.UserAccount> = {}): v2.UserAccount {
  const slots = Array.from({ length: v2.MAX_POSITIONS }, (_, i) => ({ ...emptyPosition(), ...(positions[i] ?? {}) }));
  return {
    owner, collateral, creditedDeposits: 0n, withdrawDebitedTotal: 0n, ckptId: 0n, ckptLimit: 0n, ckptDeposits: 0n,
    lpShares: 0n, lpRedeemShares: 0n, lpRedeemAt: 0n, flags: 0, positions: slots, ...extra,
  };
}

function board(price: bigint, publishTime: number, extra: Partial<v2.PriceSlot> = {}): v2.PriceBoard {
  const slot: v2.PriceSlot = {
    price, confidence: 0n, publishTime: BigInt(publishTime), sequence: 1n, initialMarginBps: 1000, maintenanceMarginBps: 500,
    maxLeverage: 10, mode: 0, bookEpoch: 0, fundingIndex: 0n, ...extra,
  };
  return { slots: Array.from({ length: v2.MAX_MARKETS }, () => ({ ...slot })) };
}

const exchange = (marketCount: number, closedMarkets = 0n) => ({ ...v2.decodeExchange(sample("exchange")), marketCount, closedMarkets });

describe("health mirrors risk.rs", () => {
  it("matches hand-computed numbers for the fixture's liquidated account", () => {
    const alice = v2.decodeUserAccount(sample("user"));
    const prices = v2.decodePriceBoard(sample("priceBoard"));
    // 0.59934 collateral + 5 lots * 0.93 - 5.0 entry; 5% and 10% of 4.65.
    expect(health(alice, prices, Number(prices.slots[0].publishTime))).toEqual({
      equity: 249_340n, initial: 465_000n, maintenance: 232_500n, stale: false,
    });
  });

  it("counts funding owed, rounding the payer up", () => {
    const u = user(A, 1_000n, [{ market: 0, base: 3n, entry: 3_000n, fundingIndex: 0n }]);
    const b = board(1_000n, 100, { fundingIndex: 1_000_001n });
    // 3 * 1_000_001 / 1e6 = 3.000003, owed 4.
    expect(health(u, b, 100).equity).toBe(1_000n - 4n);
  });

  it("raises initial margin with a wide confidence and counts reservations of the live epoch only", () => {
    const u = user(A, 10_000n, [{ market: 0, base: 1n, entry: 1_000n, reservedMargin: 50n, bookEpoch: 7 }]);
    // 0.5% confidence halves leverage 10 -> 5: 20% initial margin.
    const wide = board(1_000n, 100, { confidence: 5n, bookEpoch: 7 });
    expect(health(u, wide, 100).initial).toBe(200n + 50n);
    expect(health(u, board(1_000n, 100, { bookEpoch: 8 }), 100).initial).toBe(100n);
  });
});

describe("liquidation scan", () => {
  const b = board(1_000_000n, 100);
  const under = user(A, 10_000n, [{ market: 0, base: 1n, entry: 1_050_000n }]); // equity -40k
  const worse = user(B, 0n, [{ market: 0, base: 1n, entry: 1_100_000n }]); // equity -100k
  const fine = user(C, 1_000_000n, [{ market: 0, base: 1n, entry: 1_000_000n }]);

  it("lists accounts under maintenance, worst first, with their markets", () => {
    expect(liquidationCandidates([under, fine, worse], b, 100, new Set())).toEqual([
      { owner: B, markets: [0] },
      { owner: A, markets: [0] },
    ]);
  });

  it("skips stale prices and accounts that refused recently", () => {
    expect(liquidationCandidates([under], b, 111, new Set())).toEqual([]);
    expect(liquidationCandidates([under, worse], b, 100, new Set([B]))).toEqual([{ owner: A, markets: [0] }]);
  });
});

describe("checkpoint decision", () => {
  const policy: CheckpointPolicy = { cadenceSeconds: 60, notionalAtRisk: 10_000_000n };
  const ckpt = (extra: Partial<v2.Checkpoint> = {}): v2.Checkpoint => ({
    inProgress: 0, completeId: 1n, pendingId: 1n, finishedAt: 1_000n, usersWritten: 0n, dirtyUsers: 0n, dirtyRemaining: 0n, ...extra,
  });
  const market = (extra: Partial<v2.Market> = {}) => ({ ...v2.decodeMarket(sample("market")), eventsPushed: 2n, eventsConsumed: 2n, needsCount: 1, ...extra });
  const b = board(1_000_000n, 1_000);
  const holder = user(A, 0n, [{ market: 0, base: 2n }]);
  const decide = (extra: Partial<Parameters<typeof checkpointDecision>[0]>) =>
    checkpointDecision({ checkpoint: ckpt(), markets: [market()], users: [holder], board: b, now: 1_010, policy, ...extra });

  it("resumes a checkpoint already running", () => {
    expect(decide({ checkpoint: ckpt({ inProgress: 1 }) })).toEqual({ action: "resume" });
  });

  it("waits for fills and for something to change", () => {
    expect(decide({ markets: [market({ eventsPushed: 3n })], now: 1_060 })).toEqual({ action: "idle", reason: "fills pending: consume first" });
    expect(decide({ markets: [market({ needsCount: 0 })] })).toEqual({ action: "idle", reason: "nothing changed" });
    expect(decide({})).toEqual({ action: "idle", reason: "not due" });
  });

  it("runs for waiting withdrawals, on the cadence, or when enough notional is unchecked", () => {
    expect(decide({ users: [user(A, 0n, [], { withdrawDebitedTotal: 5n, ckptLimit: 4n })] })).toEqual({ action: "run", reason: "withdrawals waiting" });
    expect(decide({ now: 1_060 })).toEqual({ action: "run", reason: "cadence" });
    expect(decide({ users: [user(A, 0n, [{ market: 0, base: 10n }])] })).toEqual({ action: "run", reason: "notional at risk" });
    // A dirty account alone (LP move, liquidation reward) also makes it due.
    expect(decide({ markets: [market({ needsCount: 0 })], checkpoint: ckpt({ dirtyUsers: 1n }), now: 1_060 }).action).toBe("run");
  });

  it("includes changed, holding, dirty and closed-slot users once, without closed markets", () => {
    const ex = exchange(3, 0b10n);
    const users = [
      user(A, 0n, [{ market: 0, base: 1n }, { market: 1, base: 0n }, { market: 2, flags: v2.POSITION_DIRTY }]),
      user(B, 0n, [{ market: 1 }]), // only a closed market's slot
      user(C, 0n, [{ market: 0 }], { flags: v2.USER_DIRTY, ckptId: 9n }), // already written in run 9
      user(address("11111111111111111111111111111112"), 5n), // flat and clean
    ];
    expect(checkpointUsers(ex, users, 9n)).toEqual([
      { owner: A, positionMarkets: [0, 2] },
      { owner: B, positionMarkets: [] },
    ]);
    expect(openMarkets(ex)).toEqual([0, 2]);
  });
});

describe("consume and funding", () => {
  it("passes each maker once, in ring order", () => {
    const ring = { ...v2.decodeFillRing(sample("ring")) };
    const event = (maker: Address) => ({ ...v2.decodeFillEvent(sample("ring"), 0), maker });
    ring.events = [event(B), event(A), event(B), event(C)];
    expect(makersToConsume(ring, 3)).toEqual([B, A]);
  });

  it("cranks funding on its interval while the price is fresh and the market trades", () => {
    const m = { ...v2.decodeMarket(sample("market")), fundingUpdatedAt: 1_000n, mode: v2.MODE_ACTIVE };
    const slot = board(1_000n, 1_055).slots[0];
    expect(fundingDue(m, slot, 1_059, 60)).toBe(false);
    expect(fundingDue(m, slot, 1_060, 60)).toBe(true);
    expect(fundingDue(m, slot, 1_066, 60)).toBe(false); // price 11 s old
    expect(fundingDue({ ...m, mode: v2.MODE_HALTED }, slot, 1_060, 60)).toBe(false);
  });
});

describe("reporter", () => {
  const cfg = { scale: 1_000_000, maxQuoteAgeSeconds: 5 };
  const slot = board(100_000_000n, 1_000).slots[0];
  // oracle.rs check_post, for checking what we post.
  const accepted = (price: bigint, publishTime: number) => {
    const limit = BigInt(Math.min(50 + 10 * (publishTime - 1_000), 1_000));
    const moved = (price > slot.price ? price - slot.price : slot.price - price) * 10_000n;
    return moved <= limit * slot.price;
  };

  it("posts the index price in atoms with its confidence", () => {
    expect(nextPost({ price: 100.25, confidence: 0.05, asOf: 1_001, degraded: false }, slot, 1_001, cfg)).toEqual({
      post: true, price: 100_250_000n, confidence: 50_000n, publishTime: 1_001, clamped: false,
    });
    expect(nextPost({ price: 100, confidence: 0, asOf: new Date(1_001_000).toISOString(), degraded: false }, slot, 1_001, cfg).post).toBe(true);
  });

  it("refuses degraded, old, missing or wide quotes", () => {
    const base = { price: 100, confidence: 0, asOf: 1_001, degraded: false };
    expect(nextPost({ ...base, degraded: true }, slot, 1_001, cfg)).toEqual({ post: false, reason: "index degraded" });
    expect(nextPost({ ...base, asOf: 990 }, slot, 1_001, cfg)).toEqual({ post: false, reason: "quote stale" });
    expect(nextPost({ ...base, price: 0 }, slot, 1_001, cfg)).toEqual({ post: false, reason: "no price" });
    expect(nextPost({ ...base, confidence: 1.01 }, slot, 1_001, cfg)).toEqual({ post: false, reason: "confidence above 1%" });
  });

  it("steps toward a far price by exactly the program's move cap, both ways", () => {
    for (const target of [150, 50]) {
      const d = nextPost({ price: target, confidence: 0, asOf: 1_001, degraded: false }, slot, 1_001, cfg);
      if (!d.post) throw new Error(d.reason);
      expect(d.clamped).toBe(true);
      // One second allows 0.6%.
      expect(d.price).toBe(target > 100 ? 100_600_000n : 99_400_000n);
      expect(accepted(d.price, d.publishTime)).toBe(true);
      expect(accepted(d.price + (target > 100 ? 1n : -1n), d.publishTime)).toBe(false);
    }
  });

  it("never reuses or runs ahead of a publish time", () => {
    const d = nextPost({ price: 100, confidence: 0, asOf: 1_000, degraded: false }, slot, 1_000, cfg);
    expect(d.post && d.publishTime).toBe(1_001);
    expect(nextPost({ price: 100, confidence: 0, asOf: 997, degraded: false }, board(100_000_000n, 1_002).slots[0], 997, cfg))
      .toEqual({ post: false, reason: "last post is ahead of the clock" });
  });
});
