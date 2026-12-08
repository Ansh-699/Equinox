/**
 * What the v2 terminal shows, computed from decoded accounts. The margin
 * arithmetic mirrors `risk::health` in programs/equinox-v2 so the numbers
 * agree with what the program will accept; funding owed is not included, so
 * equity and free collateral are estimates.
 */
import { NO_MARKET, type BookOrder, type BookPage, type PriceSlot, type Receipt, type UserAccount, type WithdrawTicket } from "@/clients/equinox-v2/src";

export const ATOMS_PER_USDC = 1_000_000;
/** `risk::MAX_PRICE_AGE`: older index prices put a market into reduce-only. */
export const MAX_PRICE_AGE_SECONDS = 10;
export const BID = 0;
export const ASK = 1;

const BPS = 10_000n;

/**
 * The margin rate the program applies to a market: the larger of the market's own initial margin
 * and 1 / the leverage it allows, which shrinks linearly from `maxLeverage` to 1x as the index
 * price's confidence widens to 1% of the price (`risk::initial_margin_bps`).
 */
export function initialMarginBps(slot: PriceSlot): bigint {
  const confidenceBps = slot.price > 0n ? (slot.confidence * BPS) / slot.price : 100n;
  const capped = confidenceBps > 100n ? 100n : confidenceBps;
  const allowed = (BigInt(slot.maxLeverage) * (100n - capped)) / 100n;
  const leverage = allowed < 1n ? 1n : allowed;
  const leverageBps = (BPS + leverage - 1n) / leverage;
  const own = BigInt(slot.initialMarginBps);
  return own > leverageBps ? own : leverageBps;
}

/** Atoms of the collateral (6 decimals) as dollars. */
export const usd = (atoms: bigint): number => Number(atoms) / ATOMS_PER_USDC;
/** An on-chain price (atoms per lot) as dollars per share. */
export const priceUsd = (price: bigint, scale: number): number => Number(price) / scale;
/** A size in lots as shares. */
export const sharesOf = (lots: bigint, scale: number): number => (Number(lots) * scale) / ATOMS_PER_USDC;

/** Dollars per share, rounded down to an on-chain tick; null when it is not a positive price. */
export function priceFromUsd(dollars: number, scale: number, tick: bigint): bigint | null {
  if (!Number.isFinite(dollars) || dollars <= 0) return null;
  const raw = BigInt(Math.round(dollars * scale));
  const rounded = (raw / tick) * tick;
  return rounded > 0n ? rounded : null;
}

/** Shares to whole lots (a multiple of the market's lot size), or null when it rounds to nothing. */
export function lotsFromShares(shares: number, scale: number, lot: bigint): bigint | null {
  if (!Number.isFinite(shares) || shares <= 0) return null;
  const raw = BigInt(Math.round((shares * ATOMS_PER_USDC) / scale));
  const rounded = (raw / lot) * lot;
  return rounded > 0n ? rounded : null;
}

export interface Level {
  price: bigint;
  quantity: bigint;
  orders: number;
  /** Lots of this level that belong to the viewer. */
  mine: bigint;
}

/** Orders on pages of the market's current epoch, for one side. */
function liveOrders(pages: readonly BookPage[], side: number, epoch: number): BookOrder[] {
  return pages.filter((p) => p.side === side && p.epoch === epoch).flatMap((p) => p.orders.filter((o) => o.quantity > 0n));
}

/** Price levels, best first: asks ascending, bids descending. */
export function bookSide(pages: readonly BookPage[], side: number, epoch: number, owner?: string): Level[] {
  const levels = new Map<bigint, Level>();
  for (const o of liveOrders(pages, side, epoch)) {
    const level = levels.get(o.price) ?? { price: o.price, quantity: 0n, orders: 0, mine: 0n };
    level.quantity += o.quantity;
    level.orders += 1;
    if (owner && o.owner === owner) level.mine += o.quantity;
    levels.set(o.price, level);
  }
  return [...levels.values()].sort((a, b) => (side === ASK ? Number(a.price - b.price) : Number(b.price - a.price)));
}

export interface MyOrder extends BookOrder { side: number }

/** The viewer's resting orders, newest last. */
export function myOrders(pages: readonly BookPage[], epoch: number, owner: string): MyOrder[] {
  return [BID, ASK]
    .flatMap((side) => liveOrders(pages, side, epoch).filter((o) => o.owner === owner).map((o) => ({ ...o, side })))
    .sort((a, b) => Number(a.sequence - b.sequence));
}

export function topOfBook(bids: readonly Level[], asks: readonly Level[]) {
  const bid = bids[0]?.price ?? null;
  const ask = asks[0]?.price ?? null;
  return { bid, ask, mid: bid !== null && ask !== null ? (bid + ask) / 2n : null, spread: bid !== null && ask !== null ? ask - bid : null };
}

export interface PositionView {
  market: number;
  /** Signed lots: positive long, negative short. */
  base: bigint;
  /** `entry` is the position's cost in atoms, so the average price is entry / base. */
  averagePrice: bigint | null;
  mark: bigint | null;
  /** Unrealised PnL in atoms at the index price. */
  pnl: bigint;
  /** Notional at the index price, in atoms. */
  notional: bigint;
  initialMargin: bigint;
  reserved: bigint;
  openOrders: number;
}

export function positionViews(user: UserAccount | null, slots: ReadonlyMap<number, PriceSlot>): PositionView[] {
  if (!user) return [];
  return user.positions
    .filter((p) => p.market !== NO_MARKET && (p.base !== 0n || p.openOrders > 0))
    .map((p) => {
      const slot = slots.get(p.market);
      const mark = slot && slot.price > 0n ? slot.price : null;
      const abs = p.base < 0n ? -p.base : p.base;
      const notional = mark === null ? 0n : abs * mark;
      return {
        market: p.market,
        base: p.base,
        averagePrice: p.base === 0n ? null : p.entry / p.base,
        mark,
        pnl: mark === null || p.base === 0n ? 0n : p.base * mark - p.entry,
        notional,
        initialMargin: slot ? (notional * initialMarginBps(slot)) / BPS : 0n,
        reserved: slot && p.bookEpoch === slot.bookEpoch ? p.reservedMargin : 0n,
        openOrders: p.openOrders,
      };
    });
}

export interface AccountSummary {
  /** Credited collateral, after realised PnL and fees. */
  collateral: bigint;
  /** Deposited on L1 but not yet credited: the next order credits it. */
  pendingDeposit: bigint;
  pnl: bigint;
  equity: bigint;
  /** Margin held by positions and open orders. */
  margin: bigint;
  /** What can leave or back a new order, estimated. */
  free: bigint;
  /** Withdrawn so far, asked for and not yet paid, in atoms. */
  paid: bigint;
  withdrawing: bigint;
}

export function accountSummary(
  user: UserAccount | null,
  receipt: Receipt | null,
  ticket: WithdrawTicket | null,
  slots: ReadonlyMap<number, PriceSlot>,
): AccountSummary {
  const collateral = user?.collateral ?? 0n;
  const pendingDeposit = receipt && user && receipt.depositedTotal > user.creditedDeposits ? receipt.depositedTotal - user.creditedDeposits : 0n;
  const views = positionViews(user, slots);
  const pnl = views.reduce((sum, v) => sum + v.pnl, 0n);
  const margin = views.reduce((sum, v) => sum + v.initialMargin + v.reserved, 0n);
  const equity = collateral + pnl;
  const spare = equity - margin;
  // The program never lets unrealised profit leave, so free is capped at collateral.
  const free = spare < 0n ? 0n : spare > collateral ? (collateral < 0n ? 0n : collateral) : spare;
  const requested = ticket?.requestedTotal ?? 0n;
  const paid = receipt?.paidTotal ?? 0n;
  return { collateral, pendingDeposit, pnl, equity, margin, free, paid, withdrawing: requested > paid ? requested - paid : 0n };
}

export interface MarketStatus {
  state: "open" | "reduce-only" | "locked" | "halted" | "no-price";
  label: string;
}

/** `now` is in seconds. A locked market refuses orders during a checkpoint. */
export function marketStatus(mode: number, checkpointLock: number, slot: PriceSlot | undefined, now: number): MarketStatus {
  if (mode >= 2) return { state: "halted", label: "Halted" };
  if (!slot || slot.price <= 0n) return { state: "no-price", label: "No index price yet" };
  if (checkpointLock !== 0) return { state: "locked", label: "Checkpoint running" };
  if (mode === 1 || now > Number(slot.publishTime) + MAX_PRICE_AGE_SECONDS) {
    return { state: "reduce-only", label: mode === 1 ? "Reduce only" : "Index price stale: reduce only" };
  }
  return { state: "open", label: "Open" };
}

export interface OrderInput {
  side: number;
  price: bigint | null;
  quantity: bigint | null;
  /** Index price in atoms, the marking price for margin. */
  mark: bigint | null;
  imrBps: bigint;
  free: bigint;
  /** Signed lots the account already holds in this market. */
  position: bigint;
  status: MarketStatus["state"];
}

/** A reason the order should not be sent, or null. The program has the final say. */
export function orderProblem(o: OrderInput): string | null {
  if (o.status === "halted") return "This market is halted.";
  if (o.status === "no-price") return "Waiting for an index price.";
  if (o.status === "locked") return "A checkpoint is running; try again in a moment.";
  if (o.price === null) return "Enter a price.";
  if (o.quantity === null) return "Enter a size.";
  const delta = o.side === BID ? o.quantity : -o.quantity;
  const reducing = (o.position > 0n && delta < 0n) || (o.position < 0n && delta > 0n);
  if (o.status === "reduce-only" && !reducing) return "This market is reduce-only right now.";
  if (reducing) return null;
  const required = (o.quantity * o.price * o.imrBps) / BPS;
  if (required > o.free) return `Needs about $${usd(required).toFixed(2)} of free collateral.`;
  return null;
}

export function shortAddress(address: string): string {
  return `${address.slice(0, 4)}…${address.slice(-4)}`;
}

export const formatUsd = (value: number, digits = 2): string =>
  value.toLocaleString("en-US", { style: "currency", currency: "USD", minimumFractionDigits: digits, maximumFractionDigits: digits });

export const formatShares = (value: number): string =>
  value.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 4 });

export interface IndexPoint { t: number; price: number }
export interface Candle { t: number; o: number; h: number; l: number; c: number }

/**
 * OHLC candles from index samples. Each candle opens at the previous close, so a series with one
 * sample a minute still draws bodies at the one-minute resolution instead of flat dashes.
 */
export function candlesFromPoints(points: readonly IndexPoint[], seconds: number): Candle[] {
  const candles: Candle[] = [];
  for (const point of points) {
    const t = Math.floor(point.t / seconds) * seconds;
    const last = candles[candles.length - 1];
    if (last && last.t === t) {
      last.h = Math.max(last.h, point.price);
      last.l = Math.min(last.l, point.price);
      last.c = point.price;
    } else {
      const open = last ? last.c : point.price;
      candles.push({ t, o: open, h: Math.max(open, point.price), l: Math.min(open, point.price), c: point.price });
    }
  }
  return candles;
}

/** High, low and change over the trailing day of samples, and how many hours they really cover. */
export function windowStats(points: readonly IndexPoint[], seconds = 86_400) {
  if (points.length < 2) return null;
  const end = points[points.length - 1];
  const window = points.filter((point) => point.t > end.t - seconds);
  const first = window[0];
  const prices = window.map((point) => point.price);
  const change = end.price - first.price;
  return {
    high: Math.max(...prices), low: Math.min(...prices), change, changePct: first.price > 0 ? (change / first.price) * 100 : 0,
    hours: Math.max(1, Math.round((end.t - first.t) / 3_600)),
  };
}
