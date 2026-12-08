import { describe, expect, it } from "vitest";
import { NO_MARKET, type BookPage, type PriceSlot, type Receipt, type UserAccount, type WithdrawTicket } from "@/clients/equinox-v2/src";
import {
  accountSummary, ASK, BID, bookSide, candlesFromPoints, windowStats, initialMarginBps, lotsFromShares, shortAddress, marketStatus, myOrders, orderProblem, positionViews, priceFromUsd, priceUsd, sharesOf, topOfBook,
} from "./model";

const SCALE = 10_000; // one lot = 0.01 share; $76.84 per share = 768,400 atoms per lot
const alice = "AliceAliceAliceAliceAliceAliceAliceAliceAlic";
const bob = "BobBobBobBobBobBobBobBobBobBobBobBobBobBobBobBo";

const order = (price: bigint, quantity: bigint, owner: string, sequence: bigint) =>
  ({ slot: 0, side: 0, sequence, quantity, clientOrderId: 1n, owner, reserve: 0n, price }) as unknown as BookPage["orders"][number];
const page = (side: number, epoch: number, orders: BookPage["orders"]) => ({ side, page: 0, epoch, market: "m", orders }) as unknown as BookPage;
const slot = (price: bigint, extra: Partial<PriceSlot> = {}) =>
  ({ price, confidence: 0n, publishTime: 1_000n, initialMarginBps: 1000, maxLeverage: 10, maintenanceMarginBps: 500, bookEpoch: 3, ...extra }) as unknown as PriceSlot;
const position = (extra: Record<string, unknown>) =>
  ({ market: 1, flags: 0, bookEpoch: 3, openOrders: 0, base: 0n, entry: 0n, reservedMargin: 0n, ...extra });
const userWith = (collateral: bigint, positions: unknown[], creditedDeposits = 0n) =>
  ({ collateral, creditedDeposits, positions: [...positions, ...Array(8 - positions.length).fill(position({ market: NO_MARKET }))] }) as unknown as UserAccount;

describe("units", () => {
  it("turns dollars per share into ticked atoms and back", () => {
    expect(priceFromUsd(76.84, SCALE, 100n)).toBe(768_400n);
    expect(priceFromUsd(76.849, SCALE, 100n)).toBe(768_400n); // rounds down to the tick
    expect(priceUsd(768_400n, SCALE)).toBe(76.84);
    expect(priceFromUsd(0, SCALE, 100n)).toBeNull();
    expect(priceFromUsd(Number.NaN, SCALE, 100n)).toBeNull();
    expect(priceFromUsd(0.001, SCALE, 100n)).toBeNull(); // below one tick
  });

  it("turns shares into lots and back", () => {
    expect(lotsFromShares(1, SCALE, 1n)).toBe(100n);
    expect(lotsFromShares(0.25, SCALE, 1n)).toBe(25n);
    expect(lotsFromShares(0.001, SCALE, 1n)).toBeNull();
    expect(lotsFromShares(1.07, SCALE, 5n)).toBe(105n); // a multiple of the lot size
    expect(sharesOf(250n, SCALE)).toBe(2.5);
  });
});

describe("order book", () => {
  const pages = [
    page(BID, 3, [order(768_000n, 30n, bob, 4n), order(768_000n, 10n, alice, 6n), order(767_000n, 5n, bob, 5n)]),
    page(BID, 2, [order(999_000n, 99n, bob, 1n)]), // a voided epoch
    page(ASK, 3, [order(769_000n, 7n, bob, 8n), order(768_500n, 2n, alice, 9n)]),
  ];

  it("groups by price, best first, ignoring pages from another epoch", () => {
    const bids = bookSide(pages, BID, 3, alice);
    expect(bids.map((l) => [l.price, l.quantity, l.orders, l.mine])).toEqual([[768_000n, 40n, 2, 10n], [767_000n, 5n, 1, 0n]]);
    expect(bookSide(pages, ASK, 3).map((l) => l.price)).toEqual([768_500n, 769_000n]);
  });

  it("reports the top of book", () => {
    const top = topOfBook(bookSide(pages, BID, 3), bookSide(pages, ASK, 3));
    expect(top).toEqual({ bid: 768_000n, ask: 768_500n, mid: 768_250n, spread: 500n });
    expect(topOfBook([], [])).toEqual({ bid: null, ask: null, mid: null, spread: null });
  });

  it("lists only the viewer's live orders in time order", () => {
    expect(myOrders(pages, 3, alice).map((o) => [o.side, o.price, o.sequence])).toEqual([[BID, 768_000n, 6n], [ASK, 768_500n, 9n]]);
    expect(myOrders(pages, 2, alice)).toEqual([]);
  });
});

describe("positions and account", () => {
  // Long 100 lots (1 share) bought at 768,400 per lot: the cost basis is 76,840,000 atoms.
  const long = position({ base: 100n, entry: 76_840_000n });
  const slots = new Map([[1, slot(770_000n)]]);

  it("marks a long to the index and takes the average from the cost basis", () => {
    const [view] = positionViews(userWith(1_000_000_000n, [long]), slots);
    expect(view).toMatchObject({ base: 100n, averagePrice: 768_400n, mark: 770_000n, pnl: 160_000n, notional: 77_000_000n, initialMargin: 7_700_000n });
  });

  it("marks a short the other way", () => {
    const short = position({ base: -100n, entry: -76_840_000n });
    expect(positionViews(userWith(0n, [short]), slots)[0].pnl).toBe(-160_000n);
  });

  it("drops empty slots and counts reserves only for the current book epoch", () => {
    const resting = position({ base: 0n, openOrders: 2, reservedMargin: 500n, bookEpoch: 3 });
    const old = position({ market: 2, base: 0n, openOrders: 1, reservedMargin: 900n, bookEpoch: 1 });
    const views = positionViews(userWith(10n, [resting, old]), new Map([[1, slot(1n)], [2, slot(1n)]]));
    expect(views.map((v) => [v.market, v.reserved])).toEqual([[1, 500n], [2, 0n]]);
  });

  it("estimates free collateral, never above collateral or below zero", () => {
    const summary = accountSummary(userWith(100_000_000n, [long]), null, null, slots);
    expect(summary).toMatchObject({ collateral: 100_000_000n, pnl: 160_000n, equity: 100_160_000n, margin: 7_700_000n, free: 92_460_000n });
    expect(accountSummary(userWith(5_000_000n, [long]), null, null, slots).free).toBe(0n);
    const up = new Map([[1, slot(900_000n)]]);
    expect(accountSummary(userWith(10_000_000n, [long]), null, null, up).free).toBe(10_000_000n); // profit cannot leave
  });

  it("shows a deposit the rollup has not credited yet and a withdrawal not yet paid", () => {
    const receipt = { depositedTotal: 500_000_000n, paidTotal: 100_000_000n } as unknown as Receipt;
    const ticket = { requestedTotal: 150_000_000n } as unknown as WithdrawTicket;
    const summary = accountSummary(userWith(0n, [], 200_000_000n), receipt, ticket, slots);
    expect(summary.pendingDeposit).toBe(300_000_000n);
    expect(summary.withdrawing).toBe(50_000_000n);
    expect(summary.paid).toBe(100_000_000n);
  });
});

describe("market status", () => {
  const fresh = slot(1n, { publishTime: 1_000n });
  it("is open with a fresh price, then reduce-only once the price is older than 10 s", () => {
    expect(marketStatus(0, 0, fresh, 1_005).state).toBe("open");
    expect(marketStatus(0, 0, fresh, 1_011).state).toBe("reduce-only");
  });
  it("reports halts, locks and a missing price", () => {
    expect(marketStatus(2, 0, fresh, 1_000).state).toBe("halted");
    expect(marketStatus(0, 1, fresh, 1_000).state).toBe("locked");
    expect(marketStatus(1, 0, fresh, 1_000).state).toBe("reduce-only");
    expect(marketStatus(0, 0, slot(0n), 1_000).state).toBe("no-price");
    expect(marketStatus(0, 0, undefined, 1_000).state).toBe("no-price");
  });
});

describe("order checks", () => {
  const base = { side: BID, price: 768_400n, quantity: 100n, mark: 768_400n, imrBps: 1000n, free: 100_000_000n, position: 0n, status: "open" as const };
  it("accepts an order the free collateral covers", () => {
    expect(orderProblem(base)).toBeNull(); // needs 7,684,000 atoms
  });
  it("refuses one it cannot cover, with the amount", () => {
    expect(orderProblem({ ...base, free: 1_000_000n })).toBe("Needs about $7.68 of free collateral.");
  });
  it("lets a reducing order through without margin, including in reduce-only", () => {
    expect(orderProblem({ ...base, side: ASK, position: 100n, free: 0n, status: "reduce-only" })).toBeNull();
    expect(orderProblem({ ...base, status: "reduce-only" })).toBe("This market is reduce-only right now.");
  });
  it("asks for missing fields and refuses locked or halted markets", () => {
    expect(orderProblem({ ...base, status: "no-price" })).toBe("Waiting for an index price.");
    expect(orderProblem({ ...base, price: null })).toBe("Enter a price.");
    expect(orderProblem({ ...base, quantity: null })).toBe("Enter a size.");
    expect(orderProblem({ ...base, status: "locked" })).toMatch(/checkpoint/);
    expect(orderProblem({ ...base, status: "halted" })).toMatch(/halted/);
  });
});

describe("initial margin rate", () => {
  // The rates the devnet program charged on Dec 8 2026: SpaceX 20%, Tesla 12.5%, Anthropic 10%.
  it("grows with the index confidence, as the program does", () => {
    expect(initialMarginBps(slot(1_000_000n, { confidence: 5_000n }))).toBe(2000n); // 0.5% -> 5x
    expect(initialMarginBps(slot(1_000_000n, { confidence: 2_000n }))).toBe(1250n); // 0.2% -> 8x
    expect(initialMarginBps(slot(1_000_000n, { confidence: 0n }))).toBe(1000n);
  });
  it("never goes below the market's own rate and bottoms out at 1x", () => {
    expect(initialMarginBps(slot(1_000_000n, { initialMarginBps: 3000 }))).toBe(3000n);
    expect(initialMarginBps(slot(1_000_000n, { confidence: 50_000n }))).toBe(10_000n); // 5% is capped at 1%: 1x
    expect(initialMarginBps(slot(0n))).toBe(10_000n);
  });
  it("charges a position at that rate", () => {
    const long = position({ base: 100n, entry: 76_840_000n });
    const wide = new Map([[1, slot(770_000n, { confidence: 3_850n })]]); // 0.5% of the price
    expect(positionViews(userWith(0n, [long]), wide)[0].initialMargin).toBe(15_400_000n); // 20% of 77,000,000
  });
});

describe("small helpers", () => {
  it("shows no positions without an account", () => {
    expect(positionViews(null, new Map())).toEqual([]);
  });
  it("shortens an address to its first and last four characters", () => {
    expect(shortAddress("BVX6PY3KWr9W3tdfjFbagugwt5gpSZVTJeWK3zvLsWGg")).toBe("BVX6…sWGg");
  });
});

describe("edge cases the mutation run found untested", () => {
  it("rejects a size that is not a number", () => {
    expect(lotsFromShares(Number.NaN, SCALE, 1n)).toBeNull();
    expect(lotsFromShares(Number.POSITIVE_INFINITY, SCALE, 1n)).toBeNull();
  });
  it("lists my orders oldest first across both sides", () => {
    const pages = [page(BID, 3, [order(760_000n, 5n, alice, 9n)]), page(ASK, 3, [order(770_000n, 5n, alice, 4n)])];
    expect(myOrders(pages, 3, alice).map((o) => [o.sequence, o.side])).toEqual([[4n, ASK], [9n, BID]]);
  });
  it("carries the open order count of a position", () => {
    const views = positionViews(userWith(0n, [position({ base: 0n, entry: 0n, openOrders: 2 })]), new Map([[1, slot(770_000n)]]));
    expect(views[0].openOrders).toBe(2);
  });
});

describe("index history", () => {
  const points = [{ t: 60, price: 10 }, { t: 120, price: 12 }, { t: 150, price: 11 }, { t: 185, price: 9 }];
  it("buckets samples into candles that open at the previous close", () => {
    expect(candlesFromPoints(points, 60)).toEqual([
      { t: 60, o: 10, h: 10, l: 10, c: 10 },
      { t: 120, o: 10, h: 12, l: 10, c: 11 },
      { t: 180, o: 11, h: 11, l: 9, c: 9 },
    ]);
    expect(candlesFromPoints(points, 300)).toEqual([{ t: 0, o: 10, h: 12, l: 9, c: 9 }]);
    expect(candlesFromPoints([], 60)).toEqual([]);
  });
  it("reports the high, low and change of the trailing window, and the hours it covers", () => {
    expect(windowStats(points)).toEqual({ high: 12, low: 9, change: -1, changePct: -10, hours: 1 });
    // Only samples inside the window count: the last 70 s here.
    expect(windowStats(points, 70)).toMatchObject({ high: 12, low: 9, change: -3 });
    const day = [{ t: 0, price: 5 }, { t: 7_200, price: 6 }, { t: 90_000, price: 8 }];
    expect(windowStats(day)).toEqual({ high: 8, low: 6, change: 2, changePct: (2 / 6) * 100, hours: 23 });
    expect(windowStats([{ t: 1, price: 5 }])).toBeNull();
  });
});
