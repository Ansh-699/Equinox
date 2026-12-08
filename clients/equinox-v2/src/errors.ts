/**
 * The program's custom error codes (`programs/equinox-v2/src/error.rs`), with
 * a sentence a trader can act on. `errors.test.ts` fails when the two lists
 * differ.
 */
export const PROGRAM_ERRORS: Record<number, { name: string; message: string }> = {
  0x7000: { name: "InvalidInstruction", message: "The program did not understand the request." },
  0x7001: { name: "InvalidAccount", message: "An account in the request is wrong or not ready yet." },
  0x7002: { name: "Unauthorized", message: "This wallet may not do that." },
  0x7003: { name: "Paused", message: "The exchange is paused." },
  0x7004: { name: "ArithmeticOverflow", message: "The amount is too large." },
  0x7005: { name: "AlreadyInitialized", message: "That account already exists." },
  0x7006: { name: "TooManyMarkets", message: "The exchange is at its market limit." },
  0x7007: { name: "TooManyPositions", message: "This account holds the most positions it can; close one first." },
  0x7008: { name: "MarketHalted", message: "This market is halted." },
  0x7009: { name: "ReduceOnly", message: "This market only accepts orders that reduce a position." },
  0x700a: { name: "StalePrice", message: "The index price is stale; the keeper has not posted a fresh one." },
  0x700b: { name: "PriceMoveTooLarge", message: "The index price moved too far at once." },
  0x700c: { name: "ConfidenceTooWide", message: "The index price is too uncertain to trade on." },
  0x700d: { name: "InvalidPrice", message: "The price is not allowed (check the tick size and the price band)." },
  0x700e: { name: "BookNotReady", message: "The order book for this market is not ready yet." },
  0x700f: { name: "BookFull", message: "This side of the order book is full." },
  0x7010: { name: "BookCorrupt", message: "The order book failed a consistency check." },
  0x7011: { name: "RingFull", message: "Fills are waiting to be applied; try again in a moment." },
  0x7012: { name: "EventsPending", message: "Fills are waiting to be applied; try again in a moment." },
  0x7013: { name: "PostOnlyWouldCross", message: "A post-only order would have matched, so it was refused." },
  0x7014: { name: "SelfTrade", message: "The order would trade against your own resting order." },
  0x7015: { name: "OrderNotFound", message: "That order is no longer on the book." },
  0x7016: { name: "InsufficientMargin", message: "Not enough free collateral for this order." },
  0x7017: { name: "OpenInterestCap", message: "This market is at its open interest limit." },
  0x7018: { name: "CheckpointInProgress", message: "A checkpoint is running; try again in a moment." },
  0x7019: { name: "CheckpointNotInProgress", message: "No checkpoint is running." },
  0x701a: { name: "CheckpointIncomplete", message: "The last checkpoint is not complete yet." },
  0x701b: { name: "CheckpointAhead", message: "The account is ahead of the last complete checkpoint." },
  0x701c: { name: "NothingToCheckpoint", message: "Nothing has changed since the last checkpoint." },
  0x701d: { name: "InsufficientCollateral", message: "Not enough free collateral for that amount." },
  0x701e: { name: "MagicBlockInvalidAccount", message: "A rollup account in the request is wrong." },
  0x701f: { name: "NotImplemented", message: "That is not available." },
  0x7020: { name: "RedeemLocked", message: "The redeem delay has not passed." },
  0x7021: { name: "LpLimit", message: "The LP vault limit would be exceeded." },
  0x7022: { name: "NotLiquidatable", message: "The account is healthy." },
  0x7023: { name: "NoLiquidity", message: "There is no liquidity to fill that." },
  0x7024: { name: "AccountNotEmpty", message: "The account still holds funds or positions." },
  0x7025: { name: "MarketNotClosable", message: "The market cannot be closed yet." },
};

/** The program error in a transaction error or its logs, if there is one. */
export function programError(failure: unknown): { code: number; name: string; message: string } | null {
  const text = typeof failure === "string" ? failure : JSON.stringify(failure, (_, v) => (typeof v === "bigint" ? v.toString() : v));
  const json = /"Custom"\s*:\s*(\d+)/.exec(text);
  const log = /custom program error: 0x([0-9a-f]+)/i.exec(text);
  const n = json ? Number(json[1]) : log ? Number.parseInt(log[1], 16) : null;
  if (n === null) return null;
  const known = PROGRAM_ERRORS[n];
  return known ? { code: n, ...known } : null;
}
