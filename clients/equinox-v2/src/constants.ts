/**
 * Program identity, seeds and enums of `programs/equinox-v2`. The Rust
 * crate is the source of truth; `fixtures/v2.json` is generated from it.
 */
import { address, type Address } from "@solana/kit";

export const PROGRAM_ID = address("CyMyBKkjLAxMQ83keByHf1K8WFWf8DvR2qLmFKCjuyNZ");
export const DELEGATION_PROGRAM_ID = address("DELeGGvXpWV2fqJUhqcF5ZSYMS4JTLjteaAMARRSaeSh");
export const MAGIC_PROGRAM_ID = address("Magic11111111111111111111111111111111111111");
export const MAGIC_CONTEXT_ID = address("MagicContext1111111111111111111111111111111");
export const MAGIC_VAULT_ID = address("MagicVau1t999999999999999999999999999999999");
export const SYSTEM_PROGRAM_ID = address("11111111111111111111111111111111");
export const TOKEN_PROGRAM_ID = address("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
export const ATA_PROGRAM_ID = address("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
export const ZERO_ADDRESS: Address = SYSTEM_PROGRAM_ID;

export const SEEDS = {
  exchange: "exchange",
  vaultAuthority: "vault-authority",
  vault: "vault",
  receipt: "receipt",
  user: "user",
  ticket: "ticket",
  checkpoint: "checkpoint",
  priceBoard: "prices",
  market: "market",
  book: "book",
  ring: "fills",
  insurance: "insurance",
  lpVault: "lp-vault",
  lpConfig: "lp-config",
  session: "session",
} as const;

export const OPCODE = {
  initExchange: 0,
  setRoles: 1,
  setPause: 2,
  initSingletons: 3,
  openAccount: 4,
  deposit: 5,
  listMarket: 6,
  setMarket: 7,
  createBook: 8,
  reinitBook: 9,
  postPrice: 10,
  placeOrder: 11,
  cancelOrder: 12,
  consumeEvents: 13,
  beginCheckpoint: 14,
  checkpointUser: 15,
  finishCheckpoint: 16,
  requestWithdrawal: 17,
  payWithdrawal: 18,
  updateFunding: 19,
  openFund: 20,
  liquidate: 21,
  setLpConfig: 22,
  lpDeposit: 23,
  lpRequestRedeem: 24,
  lpRedeem: 25,
  openSession: 26,
  closeSession: 27,
  releaseAccount: 28,
  closeAccount: 29,
  closeBooks: 30,
  closeMarket: 31,
} as const;

export const MAX_MARKETS = 64;
export const MAX_POSITIONS = 8;
export const NO_MARKET = 0xffff;
export const BOOK_PAGES_PER_SIDE = 4;
export const BOOK_NODES_PER_PAGE = 115;
export const BOOK_PAGE_SIZE = 64 + 88 * BOOK_NODES_PER_PAGE;
export const RING_CAPACITY = 112;

export const BID = 0;
export const ASK = 1;
export const ORDER_LIMIT = 0;
export const ORDER_IOC = 1;
export const ORDER_POST_ONLY = 2;
export const STP_ABORT = 0;
export const STP_CANCEL_PROVIDE = 1;
export const STP_DECREMENT_TAKE = 2;

export const MODE_ACTIVE = 0;
export const MODE_REDUCE_ONLY = 1;
export const MODE_HALTED = 2;
export const MODE_CLOSING = 3;

export const PAUSE_DEPOSITS = 1;
export const PAUSE_TRADING = 2;
export const PAUSE_WITHDRAWALS = 4;

export const FUND_INSURANCE = 0;
export const FUND_LP_VAULT = 1;
export const SESSION_PLACE = 1;
export const SESSION_CANCEL = 2;
export const POSITION_DIRTY = 1;
export const USER_DIRTY = 1;

/** Risk constants the keeper mirrors (`risk.rs`, `funding.rs`). */
export const MAX_PRICE_AGE_SECONDS = 10;
export const FUNDING_SCALE = 1_000_000n;
export const BPS = 10_000n;

export const ERRORS: Record<number, string> = {
  0x7000: "InvalidInstruction",
  0x7001: "InvalidAccount",
  0x7002: "Unauthorized",
  0x7003: "Paused",
  0x7004: "ArithmeticOverflow",
  0x7005: "AlreadyInitialized",
  0x7006: "TooManyMarkets",
  0x7007: "TooManyPositions",
  0x7008: "MarketHalted",
  0x7009: "ReduceOnly",
  0x700a: "StalePrice",
  0x700b: "PriceMoveTooLarge",
  0x700c: "ConfidenceTooWide",
  0x700d: "InvalidPrice",
  0x700e: "BookNotReady",
  0x700f: "BookFull",
  0x7010: "BookCorrupt",
  0x7011: "RingFull",
  0x7012: "EventsPending",
  0x7013: "PostOnlyWouldCross",
  0x7014: "SelfTrade",
  0x7015: "OrderNotFound",
  0x7016: "InsufficientMargin",
  0x7017: "OpenInterestCap",
  0x7018: "CheckpointInProgress",
  0x7019: "CheckpointNotInProgress",
  0x701a: "CheckpointIncomplete",
  0x701b: "CheckpointAhead",
  0x701c: "NothingToCheckpoint",
  0x701d: "InsufficientCollateral",
  0x701e: "MagicBlockInvalidAccount",
  0x701f: "NotImplemented",
  0x7020: "RedeemLocked",
  0x7021: "LpLimit",
  0x7022: "NotLiquidatable",
  0x7023: "NoLiquidity",
  0x7024: "AccountNotEmpty",
  0x7025: "MarketNotClosable",
};
