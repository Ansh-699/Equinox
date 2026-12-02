/**
 * The keeper's decisions, kept pure so they test without a network: what
 * to consume, when to checkpoint and whom, when to crank funding, whom to
 * liquidate, and what price to post. Health and the price-move rule mirror
 * `risk.rs` and `oracle.rs`; the program re-checks everything, so a wrong
 * guess here costs a failed transaction, never funds.
 */
import {
  BPS,
  FUNDING_SCALE,
  MAX_PRICE_AGE_SECONDS,
  MODE_ACTIVE,
  MODE_REDUCE_ONLY,
  NO_MARKET,
  needsCheckpoint,
  type Checkpoint,
  type Exchange,
  type FillRing,
  type Market,
  type PriceBoard,
  type PriceSlot,
  type UserAccount,
} from "../../../clients/equinox-v2/src/index.ts";
import type { Address } from "@solana/kit";

const abs = (n: bigint) => (n < 0n ? -n : n);
const floorDiv = (a: bigint, b: bigint) => (a >= 0n ? a / b : -((-a + b - 1n) / b));
const ceilDiv = (a: bigint, b: bigint) => -floorDiv(-a, b);
const closed = (exchange: Exchange, market: number) => ((exchange.closedMarkets >> BigInt(market)) & 1n) === 1n;

/** Open market indexes, ascending: what Begin/FinishCheckpoint take. */
export function openMarkets(exchange: Exchange): number[] {
  return Array.from({ length: exchange.marketCount }, (_, i) => i).filter((i) => !closed(exchange, i));
}

// ---- consume ---------------------------------------------------------

/** Distinct maker owners of the unconsumed fills, in ring order, at most `max`. */
export function makersToConsume(ring: FillRing, max: number): Address[] {
  const seen = new Set<Address>();
  for (const event of ring.events.slice(0, max)) seen.add(event.maker);
  return [...seen];
}

// ---- health (risk.rs) ------------------------------------------------

export function initialMarginBps(slot: PriceSlot): bigint {
  const confidenceBps = slot.price > 0n ? (slot.confidence * BPS) / slot.price : 100n;
  const capped = confidenceBps < 100n ? confidenceBps : 100n;
  let leverage = (BigInt(slot.maxLeverage) * (100n - capped)) / 100n;
  if (leverage < 1n) leverage = 1n;
  const leverageBps = (BPS + leverage - 1n) / leverage;
  const imr = BigInt(slot.initialMarginBps);
  return imr > leverageBps ? imr : leverageBps;
}

export type Health = { equity: bigint; initial: bigint; maintenance: bigint; stale: boolean };

export function health(user: UserAccount, board: PriceBoard, now: number): Health {
  const h: Health = { equity: user.collateral, initial: 0n, maintenance: 0n, stale: false };
  for (const pos of user.positions) {
    if (pos.market === NO_MARKET) continue;
    const slot = board.slots[pos.market];
    if (pos.base !== 0n) {
      const owed = ceilDiv(pos.base * (slot.fundingIndex - pos.fundingIndex), FUNDING_SCALE);
      h.equity += pos.base * slot.price - pos.entry - owed;
      const size = abs(pos.base) * slot.price;
      h.initial += (size * initialMarginBps(slot)) / BPS;
      h.maintenance += (size * BigInt(slot.maintenanceMarginBps)) / BPS;
      h.stale ||= now > Number(slot.publishTime) + MAX_PRICE_AGE_SECONDS;
    }
    if (pos.bookEpoch === slot.bookEpoch) h.initial += pos.reservedMargin;
  }
  return h;
}

/**
 * Accounts under maintenance at the index price, worst first. The program
 * triggers on the median of book mid, index and last trade, so this can
 * miss an account the book already condemns or list one it spares; the
 * program's `NotLiquidatable` answer is the final word.
 */
export function liquidationCandidates(users: UserAccount[], board: PriceBoard, now: number, skip: Set<Address>) {
  return users
    .filter((u) => !skip.has(u.owner) && u.positions.some((p) => p.market !== NO_MARKET && p.base !== 0n))
    .map((u) => ({ user: u, h: health(u, board, now) }))
    .filter(({ h }) => !h.stale && h.equity < h.maintenance)
    .sort((a, b) => Number(a.h.equity - a.h.maintenance - (b.h.equity - b.h.maintenance)))
    .map(({ user }) => ({
      owner: user.owner,
      markets: user.positions.filter((p) => p.market !== NO_MARKET && p.base !== 0n).map((p) => p.market),
    }));
}

// ---- checkpoint ------------------------------------------------------

export type CheckpointPolicy = {
  /** Checkpoint at least this often while anything needs one. */
  cadenceSeconds: number;
  /** ...or sooner once this much notional (quote atoms) sits unchecked. */
  notionalAtRisk: bigint;
};

/**
 * Users the running checkpoint `pendingId` still needs (a slot that changed
 * or holds a position, a dirty account, or a slot of a closed market), and
 * the market accounts each takes.
 */
export function checkpointUsers(exchange: Exchange, users: UserAccount[], pendingId: bigint) {
  return users
    .filter((u) => u.ckptId !== pendingId)
    .filter((u) => needsCheckpoint(u) || u.positions.some((p) => p.market !== NO_MARKET && closed(exchange, p.market)))
    .map((u) => ({
      owner: u.owner,
      positionMarkets: u.positions.filter((p) => p.market !== NO_MARKET && !closed(exchange, p.market)).map((p) => p.market),
    }));
}

/** Notional of every position that still waits for a checkpoint. */
export function uncheckedNotional(users: UserAccount[], board: PriceBoard): bigint {
  let total = 0n;
  for (const u of users) {
    for (const p of u.positions) {
      if (p.market !== NO_MARKET && ((p.flags & 1) !== 0 || p.base !== 0n)) total += abs(p.base) * board.slots[p.market].price;
    }
  }
  return total;
}

/** Withdrawal requests above what the last checkpoint vouched for. */
export function withdrawalsWaiting(users: UserAccount[]): number {
  return users.filter((u) => u.withdrawDebitedTotal > u.ckptLimit).length;
}

export type CheckpointDecision =
  | { action: "idle"; reason: string }
  | { action: "resume" }
  | { action: "run"; reason: string };

export function checkpointDecision(args: {
  checkpoint: Checkpoint;
  markets: Market[];
  users: UserAccount[];
  board: PriceBoard;
  now: number;
  policy: CheckpointPolicy;
}): CheckpointDecision {
  const { checkpoint, markets, users, board, now, policy } = args;
  if (checkpoint.inProgress) return { action: "resume" };
  if (markets.some((m) => m.eventsPushed !== m.eventsConsumed)) return { action: "idle", reason: "fills pending: consume first" };
  const due = markets.some((m) => m.needsCount > 0) || checkpoint.dirtyUsers > 0n;
  if (!due) return { action: "idle", reason: "nothing changed" };
  if (withdrawalsWaiting(users) > 0) return { action: "run", reason: "withdrawals waiting" };
  if (now - Number(checkpoint.finishedAt) >= policy.cadenceSeconds) return { action: "run", reason: "cadence" };
  if (uncheckedNotional(users, board) >= policy.notionalAtRisk) return { action: "run", reason: "notional at risk" };
  return { action: "idle", reason: "not due" };
}

// ---- funding ---------------------------------------------------------

export function fundingDue(market: Market, slot: PriceSlot, now: number, intervalSeconds: number): boolean {
  const tradable = market.mode === MODE_ACTIVE || market.mode === MODE_REDUCE_ONLY;
  const fresh = slot.price > 0n && now <= Number(slot.publishTime) + MAX_PRICE_AGE_SECONDS;
  return tradable && fresh && now - Number(market.fundingUpdatedAt) >= intervalSeconds;
}

// ---- reporter (oracle.rs) --------------------------------------------

/** `GET /v1/index/:symbol` as the index service promises it. */
export type IndexQuote = { price: number; confidence: number; asOf: string | number; degraded: boolean };

export type ReporterConfig = {
  /** Quote atoms per lot for a price of 1.0 (for example 1e6 for USDC and 1-unit lots). */
  scale: number;
  /** Quotes older than this are not posted. */
  maxQuoteAgeSeconds: number;
};

const maxMoveBps = (elapsed: number) => Math.min(50 + 10 * Math.max(0, elapsed), 1_000);

export type PostDecision =
  | { post: false; reason: string }
  | { post: true; price: bigint; confidence: bigint; publishTime: number; clamped: boolean };

/**
 * What to post for a quote: converted to atoms, refused when degraded,
 * old or too wide (the program rejects confidence above 1%), and moved at
 * most as far as the program's move cap allows from the last post, so a
 * fast market is followed in steps instead of failing.
 */
export function nextPost(quote: IndexQuote, slot: PriceSlot, now: number, config: ReporterConfig): PostDecision {
  if (quote.degraded) return { post: false, reason: "index degraded" };
  const asOf = typeof quote.asOf === "number" ? quote.asOf : Date.parse(quote.asOf) / 1000;
  if (!Number.isFinite(asOf) || now - asOf > config.maxQuoteAgeSeconds) return { post: false, reason: "quote stale" };
  if (!(quote.price > 0)) return { post: false, reason: "no price" };
  let price = BigInt(Math.round(quote.price * config.scale));
  const confidence = BigInt(Math.round(quote.confidence * config.scale));
  if (price <= 0n) return { post: false, reason: "no price" };
  if (confidence > price / 100n) return { post: false, reason: "confidence above 1%" };
  const publishTime = Math.max(now, Number(slot.publishTime) + 1);
  if (publishTime > now + 2) return { post: false, reason: "last post is ahead of the clock" };
  let clamped = false;
  if (slot.price > 0n) {
    const limit = (slot.price * BigInt(maxMoveBps(publishTime - Number(slot.publishTime)))) / BPS;
    if (price > slot.price + limit) [price, clamped] = [slot.price + limit, true];
    if (price < slot.price - limit) [price, clamped] = [slot.price - limit, true];
  }
  return { post: true, price, confidence: confidence > price / 100n ? price / 100n : confidence, publishTime, clamped };
}
