/**
 * Decoders for the program's `repr(C)` accounts. Offsets are checked
 * against the Rust layouts in `fixtures/v2.json`.
 */
import { getAddressDecoder, type Address } from "@solana/kit";
import { BOOK_NODES_PER_PAGE, BOOK_PAGE_SIZE, MAX_MARKETS, MAX_POSITIONS, NO_MARKET, RING_CAPACITY } from "./constants.ts";

export const SIZES = {
  Exchange: 424,
  Receipt: 96,
  Position: 64,
  UserAccount: 640,
  WithdrawTicket: 80,
  Checkpoint: 80,
  PriceSlot: 56,
  PriceBoard: 16 + 56 * MAX_MARKETS,
  Market: 256,
  LpConfig: 576,
  TradingSession: 104,
  FillRingHeader: 64,
  FillEvent: 88,
} as const;

const DISC = {
  Exchange: "EQ2EXCHG",
  Receipt: "EQ2RCPT_",
  UserAccount: "EQ2USER_",
  WithdrawTicket: "EQ2TICKT",
  Checkpoint: "EQ2CKPT_",
  PriceBoard: "EQ2PRICE",
  Market: "EQ2MRKT_",
  LpConfig: "EQ2LPCFG",
  TradingSession: "EQ2SESSN",
  FillRingHeader: "EQ2FILLS",
  BookPage: "EQ2BOOK_",
} as const;

class View {
  readonly v: DataView;
  readonly bytes: Uint8Array;
  constructor(bytes: Uint8Array) {
    this.bytes = bytes;
    this.v = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  }
  u8 = (o: number) => this.v.getUint8(o);
  u16 = (o: number) => this.v.getUint16(o, true);
  u32 = (o: number) => this.v.getUint32(o, true);
  u64 = (o: number) => this.v.getBigUint64(o, true);
  i64 = (o: number) => this.v.getBigInt64(o, true);
  key = (o: number): Address => getAddressDecoder().decode(this.bytes.subarray(o, o + 32));
}

function view(bytes: Uint8Array, size: number, disc?: string): View {
  if (bytes.length < size) throw new Error(`account too short: ${bytes.length} < ${size}`);
  if (disc && new TextDecoder().decode(bytes.subarray(0, 8)) !== disc) throw new Error(`not a ${disc} account`);
  return new View(bytes);
}

export function decodeExchange(bytes: Uint8Array) {
  const r = view(bytes, SIZES.Exchange, DISC.Exchange);
  return {
    pause: r.u8(12),
    takerFeeBps: r.u16(14),
    makerFeeBps: r.u16(16),
    marketCount: r.u16(18),
    admin: r.key(24),
    guardian: r.key(56),
    reporters: [r.key(88), r.key(120)],
    keeper: r.key(152),
    collateralMint: r.key(184),
    vault: r.key(216),
    validator: r.key(248),
    closedMarkets: r.u64(296),
  };
}
export type Exchange = ReturnType<typeof decodeExchange>;

/** L1 deposit and payout totals; the rollup credits `depositedTotal - user.creditedDeposits`. */
export function decodeReceipt(bytes: Uint8Array) {
  const r = view(bytes, SIZES.Receipt, DISC.Receipt);
  return { owner: r.key(16), depositedTotal: r.u64(48), paidTotal: r.u64(56) };
}
export type Receipt = ReturnType<typeof decodeReceipt>;

/** `requestedTotal` equals the user's `withdrawDebitedTotal` once a request has committed. */
export function decodeWithdrawTicket(bytes: Uint8Array) {
  const r = view(bytes, SIZES.WithdrawTicket, DISC.WithdrawTicket);
  return { owner: r.key(16), requestedTotal: r.u64(48) };
}
export type WithdrawTicket = ReturnType<typeof decodeWithdrawTicket>;

export const isClosed = (exchange: Exchange, market: number) => (exchange.closedMarkets >> BigInt(market)) & 1n;

function decodePosition(r: View, o: number) {
  return {
    market: r.u16(o),
    flags: r.u8(o + 2),
    bookEpoch: r.u32(o + 4),
    openOrders: r.u32(o + 8),
    base: r.i64(o + 16),
    entry: r.i64(o + 24),
    reservedMargin: r.i64(o + 32),
    fundingIndex: r.i64(o + 40),
    ckptSeen: r.u64(o + 48),
    openLots: r.u64(o + 56),
  };
}
export type Position = ReturnType<typeof decodePosition>;

export function decodeUserAccount(bytes: Uint8Array) {
  const r = view(bytes, SIZES.UserAccount, DISC.UserAccount);
  const positions = Array.from({ length: MAX_POSITIONS }, (_, i) => decodePosition(r, 128 + i * SIZES.Position));
  return {
    owner: r.key(16),
    collateral: r.i64(48),
    creditedDeposits: r.u64(56),
    withdrawDebitedTotal: r.u64(64),
    ckptId: r.u64(72),
    ckptLimit: r.u64(80),
    ckptDeposits: r.u64(88),
    lpShares: r.u64(96),
    lpRedeemShares: r.u64(104),
    lpRedeemAt: r.i64(112),
    flags: r.u8(120),
    positions,
  };
}
export type UserAccount = ReturnType<typeof decodeUserAccount>;

/** Mirrors `UserAccount::needs_checkpoint` in the program. */
export function needsCheckpoint(user: UserAccount): boolean {
  return (user.flags & 1) !== 0 || user.positions.some((p) => p.market !== NO_MARKET && ((p.flags & 1) !== 0 || p.base !== 0n));
}

export function decodeCheckpoint(bytes: Uint8Array) {
  const r = view(bytes, SIZES.Checkpoint, DISC.Checkpoint);
  return {
    inProgress: r.u8(10),
    completeId: r.u64(16),
    pendingId: r.u64(24),
    finishedAt: r.i64(32),
    usersWritten: r.u64(40),
    dirtyUsers: r.u64(48),
    dirtyRemaining: r.u64(56),
  };
}
export type Checkpoint = ReturnType<typeof decodeCheckpoint>;

export function decodePriceBoard(bytes: Uint8Array) {
  const r = view(bytes, SIZES.PriceBoard, DISC.PriceBoard);
  const slots = Array.from({ length: MAX_MARKETS }, (_, i) => {
    const o = 16 + i * SIZES.PriceSlot;
    return {
      price: r.i64(o),
      confidence: r.u64(o + 8),
      publishTime: r.i64(o + 16),
      sequence: r.u64(o + 24),
      initialMarginBps: r.u16(o + 32),
      maintenanceMarginBps: r.u16(o + 34),
      maxLeverage: r.u16(o + 36),
      mode: r.u8(o + 38),
      bookEpoch: r.u32(o + 40),
      fundingIndex: r.i64(o + 48),
    };
  });
  return { slots };
}
export type PriceBoard = ReturnType<typeof decodePriceBoard>;
export type PriceSlot = PriceBoard["slots"][number];

export function decodeMarket(bytes: Uint8Array) {
  const r = view(bytes, SIZES.Market, DISC.Market);
  return {
    mode: r.u8(10),
    checkpointLock: r.u8(11),
    bookKind: r.u8(12),
    index: r.u16(14),
    bookEpoch: r.u32(16),
    needsCount: r.u32(20),
    ckptRemaining: r.u32(24),
    initialMarginBps: r.u16(28),
    maintenanceMarginBps: r.u16(30),
    maxLeverage: r.u16(32),
    tickSize: r.u64(40),
    lotSize: r.u64(48),
    maxOpenInterest: r.u64(56),
    openInterestLong: r.u64(64),
    openInterestShort: r.u64(72),
    orderSequence: r.u64(80),
    eventsPushed: r.u64(88),
    eventsConsumed: r.u64(96),
    feesAccrued: r.i64(104),
    lastTradePrice: r.i64(112),
    fundingIndex: r.i64(120),
    fundingUpdatedAt: r.i64(128),
    fundingPremiumBps: r.i64(136),
  };
}
export type Market = ReturnType<typeof decodeMarket>;

export function decodeLpConfig(bytes: Uint8Array) {
  const r = view(bytes, SIZES.LpConfig, DISC.LpConfig);
  return {
    strategy: r.key(16),
    bandBps: r.u16(48),
    redeemDelay: r.i64(56),
    maxPosition: Array.from({ length: MAX_MARKETS }, (_, i) => r.u64(64 + i * 8)),
  };
}

export function decodeTradingSession(bytes: Uint8Array) {
  const r = view(bytes, SIZES.TradingSession, DISC.TradingSession);
  return { actions: r.u8(10), owner: r.key(16), key: r.key(48), expiresAt: r.i64(80) };
}

/** Header and the unconsumed events of a fill ring, oldest first. */
export function decodeFillRing(bytes: Uint8Array) {
  const r = view(bytes, SIZES.FillRingHeader + RING_CAPACITY * SIZES.FillEvent, DISC.FillRingHeader);
  // `head` is the next event to consume, `tail` the next to write.
  const head = r.u64(48);
  const tail = r.u64(56);
  const events = [];
  for (let seq = head; seq < tail; seq++) events.push(fillEventAt(r, Number(seq % BigInt(RING_CAPACITY))));
  return { epoch: r.u32(12), market: r.key(16), head, tail, events };
}

/** The event in ring slot `slot`, consumed or not. */
export function decodeFillEvent(ring: Uint8Array, slot: number) {
  return fillEventAt(view(ring, SIZES.FillRingHeader + RING_CAPACITY * SIZES.FillEvent, DISC.FillRingHeader), slot);
}

function fillEventAt(r: View, slot: number) {
  const o = SIZES.FillRingHeader + slot * SIZES.FillEvent;
  return {
    maker: r.key(o),
    price: r.i64(o + 32),
    quantity: r.u64(o + 40),
    reserveRelease: r.u64(o + 48),
    clientOrderId: r.u64(o + 56),
    sequence: r.u64(o + 64),
    bookEpoch: r.u32(o + 72),
    makerSide: r.u8(o + 76),
    orderDone: r.u8(o + 77),
  };
}
export type FillRing = ReturnType<typeof decodeFillRing>;

const BOOK_HEADER = 64;
const BOOK_NODE = 88;
const NODE_LEAF = 2;

/**
 * One book page: its header and every resting order on it. Orders are the
 * nodes tagged leaf; inner nodes and free slots are skipped, so the result
 * is unordered (sort by price, then `sequence`). A page whose `epoch` is not
 * the market's `bookEpoch` holds voided orders from before a book reset.
 * Offsets mirror `Leaf` and `BookPageHeader` in programs/equinox-v2 (the
 * program asserts them at compile time).
 */
export function decodeBookPage(bytes: Uint8Array) {
  const r = view(bytes, BOOK_PAGE_SIZE, DISC.BookPage);
  const orders = [];
  for (let slot = 0; slot < BOOK_NODES_PER_PAGE; slot++) {
    const o = BOOK_HEADER + slot * BOOK_NODE;
    if (r.u8(o) !== NODE_LEAF) continue;
    orders.push({
      slot,
      side: r.u8(o + 1),
      sequence: r.u64(o + 16),
      quantity: r.u64(o + 24),
      clientOrderId: r.u64(o + 32),
      owner: r.key(o + 40),
      reserve: r.u64(o + 72),
      price: r.i64(o + 80),
    });
  }
  return { side: r.u8(10), page: r.u8(11), epoch: r.u32(12), market: r.key(16), orders };
}
export type BookPage = ReturnType<typeof decodeBookPage>;
export type BookOrder = BookPage["orders"][number];
