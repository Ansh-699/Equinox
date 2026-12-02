/**
 * Instruction builders for every opcode of `programs/equinox-v2`. Account
 * order and data match the README's opcode table; `fixtures/v2.json`
 * holds one of each, recorded from a LiteSVM run where all of them landed.
 *
 * `rollup` adds the accounts the program needs in rollup mode: delegation
 * tails for accounts it creates and delegates, or the commit tail
 * `[magic_context, fee_vault, magic_program]` where it commits.
 */
import { AccountRole, getAddressEncoder, type AccountMeta, type Address, type Instruction } from "@solana/kit";
import {
  BOOK_PAGES_PER_SIDE,
  DELEGATION_PROGRAM_ID,
  MAGIC_CONTEXT_ID,
  MAGIC_PROGRAM_ID,
  MAGIC_VAULT_ID,
  OPCODE,
  PROGRAM_ID,
  SYSTEM_PROGRAM_ID,
  TOKEN_PROGRAM_ID,
} from "./constants.ts";
import * as pda from "./pda.ts";

export type Rollup = { validator: Address };
type Int = bigint | number | string;

const r = (address: Address): AccountMeta => ({ address, role: AccountRole.READONLY });
const w = (address: Address): AccountMeta => ({ address, role: AccountRole.WRITABLE });
const rs = (address: Address): AccountMeta => ({ address, role: AccountRole.READONLY_SIGNER });
const ws = (address: Address): AccountMeta => ({ address, role: AccountRole.WRITABLE_SIGNER });

/** Little-endian instruction data writer. */
class Data {
  private bytes: number[] = [];
  constructor(opcode: number) {
    this.bytes.push(opcode);
  }
  u8(n: number) {
    this.bytes.push(n & 0xff);
    return this;
  }
  u16(n: number) {
    return this.u8(n).u8(n >> 8);
  }
  int(n: Int, signed = false) {
    let v = BigInt(n);
    if (signed && v < 0n) v += 1n << 64n;
    if (v < 0n || v >= 1n << 64n) throw new RangeError(`out of 64-bit range: ${n}`);
    for (let i = 0; i < 8; i++, v >>= 8n) this.bytes.push(Number(v & 0xffn));
    return this;
  }
  i64 = (n: Int) => this.int(n, true);
  u64 = (n: Int) => this.int(n);
  key(a: Address) {
    this.bytes.push(...getAddressEncoder().encode(a));
    return this;
  }
  done = () => new Uint8Array(this.bytes);
}

const ix = (data: Data, accounts: AccountMeta[]): Instruction => ({ programAddress: PROGRAM_ID, accounts, data: data.done() });

async function delegationTail(account: Address): Promise<AccountMeta[]> {
  const { buffer, record, metadata } = await pda.delegationPdas(account);
  return [w(buffer), w(record), w(metadata), r(DELEGATION_PROGRAM_ID), r(PROGRAM_ID)];
}

async function commitTail(rollup?: Rollup): Promise<AccountMeta[]> {
  if (!rollup) return [];
  return [w(MAGIC_CONTEXT_ID), w(await pda.feeVaultPda(rollup.validator)), r(MAGIC_PROGRAM_ID)];
}

async function tails(rollup: Rollup | undefined, accounts: Address[]): Promise<AccountMeta[]> {
  if (!rollup) return [];
  return (await Promise.all(accounts.map(delegationTail))).flat();
}

async function pages(index: number, sides: number[] = [0, 1]): Promise<AccountMeta[]> {
  const out: AccountMeta[] = [];
  for (const side of sides) for (let p = 0; p < BOOK_PAGES_PER_SIDE; p++) out.push(w(await pda.bookPagePda(index, side, p)));
  return out;
}

async function userTriple(owner: Address, writableUser = true, writableTicket = false) {
  const [user, receipt, ticket] = await Promise.all([pda.userPda(owner), pda.receiptPda(owner), pda.ticketPda(owner)]);
  return [writableUser ? w(user) : r(user), r(receipt), writableTicket ? w(ticket) : r(ticket)];
}

export async function initExchange(a: { admin: Address; mint: Address; takerFeeBps: number; makerFeeBps: number; validator: Address }) {
  const data = new Data(OPCODE.initExchange).u16(a.takerFeeBps).u16(a.makerFeeBps).key(a.validator);
  return ix(data, [
    ws(a.admin), w(await pda.exchangePda()), r(await pda.vaultAuthorityPda()), w(await pda.vaultPda()),
    r(a.mint), r(TOKEN_PROGRAM_ID), r(SYSTEM_PROGRAM_ID),
  ]);
}

export async function setRoles(a: {
  admin: Address; newAdmin: Address; guardian: Address; reporters: [Address, Address]; keeper: Address; takerFeeBps: number; makerFeeBps: number;
}) {
  const data = new Data(OPCODE.setRoles).key(a.newAdmin).key(a.guardian).key(a.reporters[0]).key(a.reporters[1]).key(a.keeper);
  return ix(data.u16(a.takerFeeBps).u16(a.makerFeeBps), [rs(a.admin), w(await pda.exchangePda())]);
}

export async function setPause(a: { signer: Address; flags: number }) {
  return ix(new Data(OPCODE.setPause).u8(a.flags), [rs(a.signer), w(await pda.exchangePda())]);
}

export async function initSingletons(a: { admin: Address; rollup?: Rollup }) {
  const [checkpoint, board] = [await pda.checkpointPda(), await pda.priceBoardPda()];
  return ix(new Data(OPCODE.initSingletons), [
    ws(a.admin), r(await pda.exchangePda()), w(checkpoint), w(board), r(SYSTEM_PROGRAM_ID),
    ...(await tails(a.rollup, [checkpoint, board])),
  ]);
}

export async function openAccount(a: { owner: Address; rollup?: Rollup }) {
  const [user, ticket] = [await pda.userPda(a.owner), await pda.ticketPda(a.owner)];
  return ix(new Data(OPCODE.openAccount), [
    ws(a.owner), r(await pda.exchangePda()), w(await pda.receiptPda(a.owner)), w(user), w(ticket), r(SYSTEM_PROGRAM_ID),
    ...(await tails(a.rollup, [user, ticket])),
  ]);
}

export async function deposit(a: { owner: Address; mint: Address; amount: Int }) {
  return ix(new Data(OPCODE.deposit).u64(a.amount), [
    rs(a.owner), r(await pda.exchangePda()), w(await pda.receiptPda(a.owner)), w(await pda.ataPda(a.owner, a.mint)),
    w(await pda.vaultPda()), r(TOKEN_PROGRAM_ID),
  ]);
}

type MarketParams = { imrBps: number; mmrBps: number; maxLeverage: number; maxOpenInterest: Int };

export async function listMarket(a: { admin: Address; index: number; tick: Int; lot: Int; rollup?: Rollup } & MarketParams) {
  const market = await pda.marketPda(a.index);
  const data = new Data(OPCODE.listMarket).u64(a.tick).u64(a.lot).u16(a.imrBps).u16(a.mmrBps).u16(a.maxLeverage).u64(a.maxOpenInterest);
  return ix(data, [ws(a.admin), w(await pda.exchangePda()), w(market), r(SYSTEM_PROGRAM_ID), ...(await tails(a.rollup, [market]))]);
}

export async function setMarket(a: { admin: Address; index: number; mode: number } & MarketParams) {
  const data = new Data(OPCODE.setMarket).u8(a.mode).u16(a.imrBps).u16(a.mmrBps).u16(a.maxLeverage).u64(a.maxOpenInterest);
  return ix(data, [rs(a.admin), r(await pda.exchangePda()), w(await pda.marketPda(a.index)), w(await pda.priceBoardPda())]);
}

/** kind 0: book page `side`/`page`; kind 1: the fill ring. */
export async function createBook(a: { payer: Address; index: number; kind: number; side: number; page: number }) {
  const target = a.kind === 1 ? await pda.ringPda(a.index) : await pda.bookPagePda(a.index, a.side, a.page);
  return ix(new Data(OPCODE.createBook).u8(a.kind).u8(a.side).u8(a.page), [
    ws(a.payer), r(await pda.exchangePda()), w(await pda.marketPda(a.index)), w(target), r(SYSTEM_PROGRAM_ID),
    w(MAGIC_VAULT_ID), r(MAGIC_PROGRAM_ID),
  ]);
}

export async function reinitBook(a: { keeper: Address; index: number }) {
  return ix(new Data(OPCODE.reinitBook), [
    rs(a.keeper), r(await pda.exchangePda()), w(await pda.marketPda(a.index)), w(await pda.priceBoardPda()),
  ]);
}

export async function postPrice(a: { reporter: Address; index: number; price: Int; confidence: Int; publishTime: Int }) {
  return ix(new Data(OPCODE.postPrice).i64(a.price).u64(a.confidence).i64(a.publishTime), [
    rs(a.reporter), r(await pda.exchangePda()), w(await pda.priceBoardPda()), r(await pda.marketPda(a.index)),
  ]);
}

/**
 * `owner` defaults to `signer`. A session key or the LP strategy signs for
 * another account and passes its `TradingSession` or the `LpConfig` as
 * `authority`.
 */
export async function placeOrder(a: {
  signer: Address; owner?: Address; authority?: Address; index: number; side: number; kind: number; stp: number;
  price: Int; quantity: Int; clientOrderId: Int;
}) {
  const owner = a.owner ?? a.signer;
  const data = new Data(OPCODE.placeOrder).u8(a.side).u8(a.kind).u8(a.stp).i64(a.price).u64(a.quantity).u64(a.clientOrderId);
  return ix(data, [
    rs(a.signer), r(await pda.exchangePda()), ...(await userTriple(owner)), w(await pda.marketPda(a.index)),
    r(await pda.priceBoardPda()), w(await pda.ringPda(a.index)), ...(await pages(a.index)),
    ...(a.authority ? [r(a.authority)] : []),
  ]);
}

export async function cancelOrder(a: {
  signer: Address; owner?: Address; authority?: Address; index: number; side: number; sequence: Int; price: Int;
}) {
  const owner = a.owner ?? a.signer;
  return ix(new Data(OPCODE.cancelOrder).u8(a.side).u64(a.sequence).i64(a.price), [
    rs(a.signer), r(await pda.exchangePda()), ...(await userTriple(owner)), w(await pda.marketPda(a.index)),
    ...(await pages(a.index, [a.side])), ...(a.authority ? [r(a.authority)] : []),
  ]);
}

/** `makers`: owners whose user accounts the events may touch. */
export async function consumeEvents(a: { index: number; max: number; makers: Address[] }) {
  const users = await Promise.all(a.makers.map(pda.userPda));
  return ix(new Data(OPCODE.consumeEvents).u8(a.max), [
    r(await pda.exchangePda()), w(await pda.marketPda(a.index)), w(await pda.ringPda(a.index)), ...users.map(w),
  ]);
}

/** `indexes`: every open (not closed) market, ascending. */
export async function beginCheckpoint(a: { keeper: Address; indexes: number[] }) {
  return ix(new Data(OPCODE.beginCheckpoint), [
    rs(a.keeper), r(await pda.exchangePda()), w(await pda.checkpointPda()),
    ...(await Promise.all(a.indexes.map(pda.marketPda))).map(w),
  ]);
}

/** `positionMarkets`: the user's occupied slots in slot order, closed markets left out. */
export async function checkpointUser(a: { owner: Address; positionMarkets: number[]; rollup?: Rollup }) {
  return ix(new Data(OPCODE.checkpointUser), [
    w(await pda.checkpointPda()), r(await pda.exchangePda()), r(await pda.priceBoardPda()), ...(await userTriple(a.owner)),
    ...(await Promise.all(a.positionMarkets.map(pda.marketPda))).map(w), ...(await commitTail(a.rollup)),
  ]);
}

export async function finishCheckpoint(a: { keeper: Address; indexes: number[]; rollup?: Rollup }) {
  return ix(new Data(OPCODE.finishCheckpoint), [
    rs(a.keeper), r(await pda.exchangePda()), w(await pda.checkpointPda()), w(await pda.priceBoardPda()),
    ...(await Promise.all(a.indexes.map(pda.marketPda))).map(w), ...(await commitTail(a.rollup)),
  ]);
}

export async function requestWithdrawal(a: { owner: Address; mint: Address; amount: Int; rollup?: Rollup }) {
  return ix(new Data(OPCODE.requestWithdrawal).u64(a.amount), [
    rs(a.owner), r(await pda.exchangePda()), ...(await userTriple(a.owner, true, true)), r(await pda.priceBoardPda()),
    w(await pda.checkpointPda()), r(await pda.ataPda(a.owner, a.mint)), ...(await commitTail(a.rollup)),
  ]);
}

export async function payWithdrawal(a: { owner: Address; mint: Address }) {
  return ix(new Data(OPCODE.payWithdrawal), [
    r(await pda.exchangePda()), w(await pda.receiptPda(a.owner)), r(await pda.userPda(a.owner)), r(await pda.ticketPda(a.owner)),
    r(await pda.checkpointPda()), w(await pda.vaultPda()), r(await pda.vaultAuthorityPda()), w(await pda.ataPda(a.owner, a.mint)),
    r(TOKEN_PROGRAM_ID),
  ]);
}

/** Send after `consumeEvents` in the same transaction: it refuses while fills wait. */
export async function updateFunding(a: { index: number }) {
  return ix(new Data(OPCODE.updateFunding), [
    r(await pda.exchangePda()), w(await pda.marketPda(a.index)), w(await pda.priceBoardPda()), ...(await pages(a.index)),
  ]);
}

export async function openFund(a: { admin: Address; kind: number; rollup?: Rollup }) {
  const owner = await pda.fundOwner(a.kind);
  const [user, ticket] = [await pda.userPda(owner), await pda.ticketPda(owner)];
  return ix(new Data(OPCODE.openFund).u8(a.kind), [
    ws(a.admin), r(await pda.exchangePda()), w(await pda.receiptPda(owner)), w(user), w(ticket), r(SYSTEM_PROGRAM_ID),
    ...(await tails(a.rollup, [user, ticket])),
  ]);
}

export async function liquidate(a: { liquidator: Address; target: Address; index: number; withLp: boolean }) {
  const insurance = await pda.fundOwner(0);
  const lp = await pda.fundOwner(1);
  return ix(new Data(OPCODE.liquidate), [
    rs(a.liquidator), r(await pda.exchangePda()), w(await pda.checkpointPda()), r(await pda.priceBoardPda()),
    w(await pda.marketPda(a.index)), w(await pda.ringPda(a.index)), ...(await userTriple(a.target)),
    w(await pda.userPda(a.liquidator)), w(await pda.userPda(insurance)), ...(await pages(a.index)),
    ...(a.withLp ? [w(await pda.userPda(lp))] : []),
  ]);
}

/** `market` 0xffff leaves every position cap unchanged. */
export async function setLpConfig(a: { admin: Address; strategy: Address; bandBps: number; redeemDelay: Int; market: number; maxPosition: Int }) {
  const data = new Data(OPCODE.setLpConfig).key(a.strategy).u16(a.bandBps).i64(a.redeemDelay).u16(a.market).u64(a.maxPosition);
  return ix(data, [ws(a.admin), r(await pda.exchangePda()), w(await pda.lpConfigPda()), r(SYSTEM_PROGRAM_ID)]);
}

export async function lpDeposit(a: { owner: Address; amount: Int }) {
  return ix(new Data(OPCODE.lpDeposit).u64(a.amount), [
    rs(a.owner), r(await pda.exchangePda()), ...(await userTriple(a.owner)), w(await pda.userPda(await pda.fundOwner(1))),
    r(await pda.priceBoardPda()), w(await pda.checkpointPda()),
  ]);
}

export async function lpRequestRedeem(a: { owner: Address; shares: Int }) {
  return ix(new Data(OPCODE.lpRequestRedeem).u64(a.shares), [rs(a.owner), r(await pda.exchangePda()), ...(await userTriple(a.owner))]);
}

export async function lpRedeem(a: { owner: Address }) {
  return ix(new Data(OPCODE.lpRedeem), [
    rs(a.owner), r(await pda.exchangePda()), r(await pda.lpConfigPda()), ...(await userTriple(a.owner)),
    w(await pda.userPda(await pda.fundOwner(1))), r(await pda.priceBoardPda()), w(await pda.checkpointPda()),
  ]);
}

export async function openSession(a: { owner: Address; key: Address; expiresAt: Int; actions: number }) {
  return ix(new Data(OPCODE.openSession).key(a.key).i64(a.expiresAt).u8(a.actions), [
    ws(a.owner), w(await pda.sessionPda(a.owner, a.key)), r(SYSTEM_PROGRAM_ID),
  ]);
}

export async function closeSession(a: { owner: Address; key: Address }) {
  return ix(new Data(OPCODE.closeSession), [ws(a.owner), w(await pda.sessionPda(a.owner, a.key))]);
}

export async function releaseAccount(a: { owner: Address; rollup?: Rollup }) {
  return ix(new Data(OPCODE.releaseAccount), [
    rs(a.owner), r(await pda.exchangePda()), ...(await userTriple(a.owner, true, true)), w(await pda.checkpointPda()),
    ...(await commitTail(a.rollup)),
  ]);
}

export async function closeAccount(a: { owner: Address; mint: Address }) {
  return ix(new Data(OPCODE.closeAccount), [
    ws(a.owner), r(await pda.exchangePda()), w(await pda.receiptPda(a.owner)), w(await pda.userPda(a.owner)),
    w(await pda.ticketPda(a.owner)), w(await pda.vaultPda()), r(await pda.vaultAuthorityPda()),
    w(await pda.ataPda(a.owner, a.mint)), r(TOKEN_PROGRAM_ID),
  ]);
}

export async function closeBooks(a: { admin: Address; index: number; rollup?: Rollup }) {
  return ix(new Data(OPCODE.closeBooks), [
    ws(a.admin), r(await pda.exchangePda()), w(await pda.marketPda(a.index)), w(await pda.priceBoardPda()),
    w(await pda.checkpointPda()), w(MAGIC_VAULT_ID), ...(await pages(a.index)), w(await pda.ringPda(a.index)),
    ...(await commitTail(a.rollup)),
  ]);
}

export async function closeMarket(a: { admin: Address; index: number }) {
  return ix(new Data(OPCODE.closeMarket), [ws(a.admin), w(await pda.exchangePda()), w(await pda.marketPda(a.index))]);
}
