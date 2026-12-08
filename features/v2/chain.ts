/** Reads and writes against the v2 exchange: L1 for custody, the rollup for trading. */
import {
  address, appendTransactionMessageInstructions, compileTransaction, createSolanaRpc, createTransactionMessage, getTransactionEncoder, pipe,
  setTransactionMessageFeePayer, setTransactionMessageLifetimeUsingBlockhash, type Instruction,
} from "@solana/kit";
import * as v2 from "@/clients/equinox-v2/src";
import type { WalletBoundary } from "@/lib/execution-boundary";
import { V2_CONFIG } from "./config";

export const l1 = createSolanaRpc(V2_CONFIG.l1Rpc);
export const er = createSolanaRpc(V2_CONFIG.erRpc);
export type Rpc = typeof l1;

export const rollup: v2.Rollup = { validator: address(V2_CONFIG.validator) };

type RawAccount = { data: readonly [string, "base64"]; lamports: bigint } | null;

function bytesOf(account: RawAccount): Uint8Array | null {
  if (!account) return null;
  const text = atob(account.data[0]);
  const out = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) out[i] = text.charCodeAt(i);
  return out;
}

function tryDecode<T>(account: RawAccount, decode: (bytes: Uint8Array) => T): T | null {
  const bytes = bytesOf(account);
  if (!bytes) return null;
  try {
    return decode(bytes);
  } catch {
    return null;
  }
}

async function accounts(rpc: Rpc, keys: readonly string[]): Promise<RawAccount[]> {
  const { value } = await rpc.getMultipleAccounts(keys.map(address), { encoding: "base64" }).send();
  return value as RawAccount[];
}

export interface Base {
  mint: string;
  /** L1 SOL in lamports. */
  sol: bigint;
  /** Test collateral in the wallet, in atoms. */
  usdc: bigint;
  receipt: v2.Receipt | null;
  /** The trading account exists (it lives in the rollup once delegated). */
  hasAccount: boolean;
}

let mintCache: string | null = null;
async function collateralMint(): Promise<string> {
  if (mintCache) return mintCache;
  const [exchange] = await accounts(l1, [await v2.exchangePda()]);
  const decoded = tryDecode(exchange, v2.decodeExchange);
  if (!decoded) throw new Error("The v2 exchange is not initialised on this cluster.");
  mintCache = decoded.collateralMint;
  return mintCache;
}

export async function fetchBase(owner: string): Promise<Base> {
  const mint = await collateralMint();
  const [receipt, user, ata] = await accounts(l1, [await v2.receiptPda(address(owner)), await v2.userPda(address(owner)), await v2.ataPda(address(owner), address(mint))]);
  const sol = (await l1.getBalance(address(owner)).send()).value;
  const token = bytesOf(ata);
  return {
    mint,
    sol,
    usdc: token && token.length >= 72 ? new DataView(token.buffer, token.byteOffset).getBigUint64(64, true) : 0n,
    receipt: tryDecode(receipt, v2.decodeReceipt),
    hasAccount: user !== null,
  };
}

export interface Rollup {
  slots: Map<number, v2.PriceSlot>;
  market: v2.Market | null;
  pages: v2.BookPage[];
  user: v2.UserAccount | null;
  ticket: v2.WithdrawTicket | null;
  /** The latest fills of this market, newest first (the ring keeps consumed events until it wraps). */
  fills: Fill[];
  fetchedAt: number;
}
/** `index` is the fill's own position in the ring's count; `sequence` belongs to the maker's order and repeats across partial fills. */
export type Fill = ReturnType<typeof v2.decodeFillEvent> & { index: bigint };

function recentFills(ring: Uint8Array): Fill[] {
  const { tail } = v2.decodeFillRing(ring);
  const fills: Fill[] = [];
  for (let sequence = tail - 1n; sequence >= 0n && fills.length < 40; sequence -= 1n) fills.push({ ...v2.decodeFillEvent(ring, Number(sequence % BigInt(v2.RING_CAPACITY))), index: sequence });
  return fills;
}

/** One request for everything the terminal draws: prices, the market, its book and the viewer's account. */
export async function fetchRollup(index: number, owner: string | null): Promise<Rollup> {
  const pageKeys: string[] = [];
  for (const side of [v2.BID, v2.ASK]) for (let p = 0; p < v2.BOOK_PAGES_PER_SIDE; p++) pageKeys.push(await v2.bookPagePda(index, side, p));
  const personal = owner ? [await v2.userPda(address(owner)), await v2.ticketPda(address(owner))] : [];
  const [board, market, ring, ...rest] = await accounts(er, [await v2.priceBoardPda(), await v2.marketPda(index), await v2.ringPda(index), ...pageKeys, ...personal]);
  const decodedBoard = tryDecode(board, v2.decodePriceBoard);
  const slots = new Map<number, v2.PriceSlot>();
  for (const m of V2_CONFIG.markets) if (decodedBoard) slots.set(m.index, decodedBoard.slots[m.index]);
  const pages = rest.slice(0, pageKeys.length).map((a) => tryDecode(a, v2.decodeBookPage)).filter((p): p is v2.BookPage => p !== null);
  const [user, ticket] = rest.slice(pageKeys.length);
  return {
    slots,
    market: tryDecode(market, v2.decodeMarket),
    pages,
    user: owner ? tryDecode(user, v2.decodeUserAccount) : null,
    ticket: owner ? tryDecode(ticket, v2.decodeWithdrawTicket) : null,
    fills: tryDecode(ring, recentFills) ?? [],
    fetchedAt: Date.now(),
  };
}

export class TxFailure extends Error {
  readonly signature?: string;
  constructor(message: string, signature?: string) {
    super(message);
    this.signature = signature;
  }
}

export interface Executed {
  signature: string;
  ms: number;
}

const toBase64 = (bytes: Uint8Array) => btoa(Array.from(bytes, (b) => String.fromCharCode(b)).join(""));

/** The unsigned wire transaction the wallet is asked to sign. */
export async function buildTransaction(rpc: Rpc, feePayer: string, instructions: readonly Instruction[]): Promise<Uint8Array> {
  const { value: blockhash } = await rpc.getLatestBlockhash().send();
  const message = pipe(
    createTransactionMessage({ version: 0 }),
    (m) => setTransactionMessageFeePayer(address(feePayer), m),
    (m) => setTransactionMessageLifetimeUsingBlockhash(blockhash, m),
    (m) => appendTransactionMessageInstructions(instructions, m),
  );
  return new Uint8Array(getTransactionEncoder().encode(compileTransaction(message)));
}

async function failureOf(rpc: Rpc, signature: string, err: unknown): Promise<string> {
  const fromErr = v2.programError(err);
  if (fromErr) return fromErr.message;
  try {
    const tx = await rpc.getTransaction(signature as never, { encoding: "json", maxSupportedTransactionVersion: 0, commitment: "confirmed" }).send();
    const fromLogs = v2.programError((tx?.meta?.logMessages ?? []).join("\n"));
    if (fromLogs) return fromLogs.message;
  } catch {
    // The transaction failed either way; fall through to the raw error.
  }
  return `The transaction failed: ${JSON.stringify(err, (_, v) => (typeof v === "bigint" ? v.toString() : v))}`;
}

/** Build, have the wallet sign, send, and wait until the cluster confirms. */
export async function execute(rpc: Rpc, wallet: WalletBoundary & { address: string }, instructions: readonly Instruction[]): Promise<Executed> {
  const unsigned = await buildTransaction(rpc, wallet.address, instructions);
  const signed = await wallet.signTransaction(unsigned, "solana:devnet");
  const started = performance.now();
  const wire = toBase64(signed) as never;
  const signature = await rpc.sendTransaction(wire, { encoding: "base64", skipPreflight: true }).send();
  for (let i = 0; i < 300; i++) {
    // Devnet RPCs sometimes accept a transaction and never forward it; the same bytes are safe to send again.
    if (i % 20 === 19) void rpc.sendTransaction(wire, { encoding: "base64", skipPreflight: true }).send().catch(() => undefined);
    const { value } = await rpc.getSignatureStatuses([signature]).send();
    const status = value[0];
    if (status?.err) throw new TxFailure(await failureOf(rpc, signature, status.err), signature);
    if (status?.confirmationStatus === "confirmed" || status?.confirmationStatus === "finalized") {
      return { signature, ms: Math.round(performance.now() - started) };
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new TxFailure("The transaction was not confirmed within 30 seconds.", signature);
}
