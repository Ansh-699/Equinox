#!/usr/bin/env node
/**
 * V3 market teardown and SOL ledger. The market is V3_LIFECYCLE_STATE_PATH's
 * core; the authority is ~/.config/solana/id.json; the program is
 * EQUINOX_PROGRAM_ID or config/equinox-deployment.json. Solana is
 * SOLANA_RPC_URL; the rollup (for `mode --rollup`) is MAGICBLOCK_RPC_URL.
 *
 *   ledger                       lamports held by the market, its vault, snapshot,
 *                                lookup table, the program and the authority
 *   mode <0|1|2> [--rollup]      admin mode: open, close-only, halted (opcode 68)
 *   settle                       settle every flat seat's realized PnL, losers first (73),
 *                                wherever the market lives; needs close-only or halted
 *   fees|insurance <amount|all>  withdraw to the authority's token account (69, 70)
 *   close-market                 close the empty, undelegated market (71); the vault's
 *                                leftover (fees, insurance, dust) goes to the authority
 *   close-receipts <keypair>     a trader reclaims its deposit/payout receipts (72)
 *   close-lookup                 deactivate the lookup table, or close it once cooled down
 *
 * Bundle: npx esbuild scripts/v3-teardown.ts --bundle --platform=node --format=esm \
 *   --packages=external --outfile=<out>.mjs
 */
import fs from "node:fs";
import {
  AddressLookupTableProgram, Connection, Keypair, PublicKey, TransactionInstruction,
  TransactionMessage, VersionedTransaction, type AddressLookupTableAccount,
} from "@solana/web3.js";
import { getOrCreateAssociatedTokenAccount, TOKEN_PROGRAM_ID } from "@solana/spl-token";
import deployment from "../config/equinox-deployment.json";

const L1 = new Connection(process.env.SOLANA_RPC_URL ?? "https://api.devnet.solana.com", "confirmed");
const ROLLUP = new Connection(process.env.MAGICBLOCK_RPC_URL ?? deployment.magicBlock.rpc, "confirmed");
const PROGRAM = new PublicKey(process.env.EQUINOX_PROGRAM_ID ?? deployment.programId);
const LOADER = new PublicKey("BPFLoaderUpgradeab1e11111111111111111111111");
const state = JSON.parse(fs.readFileSync(process.env.V3_LIFECYCLE_STATE_PATH!, "utf8"));
const authority = Keypair.fromSecretKey(new Uint8Array(JSON.parse(fs.readFileSync(`${process.env.HOME}/.config/solana/id.json`, "utf8"))));
const key = (value: string) => new PublicKey(value);
const core = key(state.core);
const bundle = [core, ...state.v3Accounts.bookPages, ...state.v3Accounts.seatShards, ...state.v3Accounts.eventShards].map((a) => new PublicKey(a));
const vault = key(state.vault);
const mint = key(state.mint);
const snapshot = key(state.oracleSnapshot);
const vaultAuthority = PublicKey.findProgramAddressSync([Buffer.from("vault-authority"), core.toBuffer()], PROGRAM)[0];
const programData = PublicKey.findProgramAddressSync([PROGRAM.toBuffer()], LOADER)[0];

const w = (pubkey: PublicKey, isSigner = false) => ({ pubkey, isSigner, isWritable: true });
const r = (pubkey: PublicKey) => ({ pubkey, isSigner: false, isWritable: false });
const ix = (data: number[] | Buffer, keys: ReturnType<typeof w>[]) =>
  new TransactionInstruction({ programId: PROGRAM, keys, data: Buffer.from(data) });
const u64 = (value: bigint) => { const b = Buffer.alloc(8); b.writeBigUInt64LE(value); return b; };
const seatShards = state.v3Accounts.seatShards.map((a: string) => new PublicKey(a));

/** Occupied seats, read where the market lives. Offsets: `TraderSeat` in state.rs. */
async function seats(connection: Connection) {
  const shards = await connection.getMultipleAccountsInfo(seatShards);
  return shards.flatMap((info, shard) => Array.from({ length: 32 }, (_, slot) => {
    const at = 44 + slot * 256, d = info!.data;
    const i128 = (offset: number) => d.readBigInt64LE(at + offset + 8) * (1n << 64n) + d.readBigUInt64LE(at + offset);
    return { index: shard * 32 + slot, shard, occupied: d[at] !== 0, trader: new PublicKey(d.subarray(at + 1, at + 33)),
      available: i128(40), position: i128(72), realized: i128(104), orders: d.readUInt32LE(at + 168), requested: d.readBigUInt64LE(at + 192) };
  })).filter((seat) => seat.occupied);
}

async function send(connection: Connection, instructions: TransactionInstruction[], label: string) {
  const tables: AddressLookupTableAccount[] = [];
  if (state.lookupTable && connection === L1) {
    const table = (await L1.getAddressLookupTable(key(state.lookupTable))).value;
    if (table) tables.push(table);
  }
  const { blockhash } = await connection.getLatestBlockhash();
  const message = new TransactionMessage({ payerKey: authority.publicKey, recentBlockhash: blockhash, instructions }).compileToV0Message(tables);
  const tx = new VersionedTransaction(message);
  tx.sign([authority]);
  const signature = await connection.sendRawTransaction(tx.serialize(), { skipPreflight: false });
  await connection.confirmTransaction(signature, "confirmed");
  console.log(`${label}: ${signature}`);
}

async function ledger() {
  const named: [string, PublicKey][] = [
    ["core", core], ...bundle.slice(1).map((a, i) => [i < 18 ? `book page ${i}` : i < 22 ? `seat shard ${i - 18}` : `event shard ${i - 22}`, a] as [string, PublicKey]),
    ["vault", vault], ["oracle snapshot", snapshot], ["program data", programData], ["program", PROGRAM],
  ];
  if (state.lookupTable) named.push(["lookup table", key(state.lookupTable)]);
  const infos = await L1.getMultipleAccountsInfo(named.map(([, a]) => a));
  let market = 0;
  named.forEach(([name, address], i) => {
    const lamports = infos[i]?.lamports ?? 0;
    if (!["program data", "program", "lookup table"].includes(name)) market += lamports;
    if (!name.startsWith("book page") && !name.startsWith("seat shard") && !name.startsWith("event shard"))
      console.log(`${name.padEnd(16)} ${String(lamports).padStart(14)}  ${address.toBase58()}`);
  });
  console.log(`${"27 bundle + vault + snapshot".padEnd(16)} ${String(market).padStart(14)}`);
  console.log(`${"authority".padEnd(16)} ${String(await L1.getBalance(authority.publicKey)).padStart(14)}  ${authority.publicKey.toBase58()}`);
}

const [command, arg, flag] = process.argv.slice(2);
if (command === "ledger") {
  await ledger();
} else if (command === "mode") {
  const mode = Number(arg);
  if (![0, 1, 2].includes(mode)) throw new Error("mode is 0 (open), 1 (close-only) or 2 (halted)");
  await send(flag === "--rollup" ? ROLLUP : L1, [ix([68, mode], [w(core), { pubkey: authority.publicKey, isSigner: true, isWritable: false }])], `admin mode ${mode}`);
} else if (command === "settle") {
  const connection = (await L1.getAccountInfo(core))?.owner.equals(PROGRAM) ? L1 : ROLLUP;
  // Losers first: a winner is paid only from losses already collected.
  const open = (await seats(connection)).filter((seat) => seat.realized !== 0n).sort((a, b) => (a.realized < b.realized ? -1 : 1));
  for (const seat of open) {
    if (seat.position !== 0n || seat.orders !== 0) { console.log(`seat ${seat.index}: not flat, skipped`); continue; }
    const data = Buffer.from([73, seat.index & 0xff, seat.index >> 8]);
    await send(connection, [ix(data, [w(core), w(seatShards[seat.shard])])], `settle seat ${seat.index} (realized ${seat.realized})`);
  }
  if (!open.length) console.log("no seat has realized PnL to settle");
} else if (command === "fees" || command === "insurance") {
  const data = (await L1.getAccountInfo(core))!.data;
  const balance = data.readBigInt64LE(command === "fees" ? 306 : 322); // low 64 bits of the i128 ledger
  const amount = arg === "all" ? balance : BigInt(arg);
  if (amount <= 0n) { console.log(`${command}: nothing to withdraw`); process.exit(0); }
  const destination = await getOrCreateAssociatedTokenAccount(L1, authority, mint, authority.publicKey);
  await send(L1, [ix(Buffer.concat([Buffer.from([command === "fees" ? 69 : 70]), u64(amount)]), [
    ...bundle.map((a) => w(a)), { pubkey: authority.publicKey, isSigner: true, isWritable: false },
    w(destination.address), r(mint), w(vault), r(vaultAuthority), r(TOKEN_PROGRAM_ID),
  ])], `${command} ${amount}`);
} else if (command === "close-market") {
  // The program sweeps the vault once no seat holds anything, and cannot tell a
  // rollup withdrawal still to be claimed from fees: refuse while one is pending.
  for (const seat of await seats(L1)) {
    const receipt = PublicKey.findProgramAddressSync([Buffer.from("withdraw-receipt-v3"), core.toBuffer(), seat.trader.toBuffer()], PROGRAM)[0];
    const paid = (await L1.getAccountInfo(receipt))?.data.readBigUInt64LE(76) ?? 0n;
    if (seat.requested > paid) throw new Error(`seat ${seat.index} (${seat.trader.toBase58()}) has ${seat.requested - paid} of rollup withdrawals to claim first`);
    if (seat.available !== 0n || seat.position !== 0n || seat.orders !== 0 || seat.realized > 0n) {
      throw new Error(`seat ${seat.index} is not empty: available ${seat.available}, position ${seat.position}, orders ${seat.orders}, realized ${seat.realized}`);
    }
  }
  const destination = await getOrCreateAssociatedTokenAccount(L1, authority, mint, authority.publicKey);
  await send(L1, [ix([71], [
    ...bundle.map((a) => w(a)), w(authority.publicKey, true), w(vault), r(vaultAuthority), r(TOKEN_PROGRAM_ID), w(destination.address), w(snapshot),
  ])], "close market");
} else if (command === "close-receipts") {
  const trader = Keypair.fromSecretKey(new Uint8Array(JSON.parse(fs.readFileSync(arg, "utf8"))));
  for (const seed of ["deposit-receipt-v3", "withdraw-receipt-v3"]) {
    const receipt = PublicKey.findProgramAddressSync([Buffer.from(seed), core.toBuffer(), trader.publicKey.toBuffer()], PROGRAM)[0];
    if (!(await L1.getAccountInfo(receipt))) continue;
    const { blockhash } = await L1.getLatestBlockhash();
    const message = new TransactionMessage({ payerKey: trader.publicKey, recentBlockhash: blockhash, instructions: [
      ix([72], [w(receipt), w(trader.publicKey, true), r(core)]),
    ] }).compileToV0Message();
    const tx = new VersionedTransaction(message);
    tx.sign([trader]);
    const signature = await L1.sendRawTransaction(tx.serialize());
    await L1.confirmTransaction(signature, "confirmed");
    console.log(`close ${seed}: ${signature}`);
  }
} else if (command === "close-lookup") {
  const table = (await L1.getAddressLookupTable(key(state.lookupTable))).value;
  if (!table) { console.log("lookup table already closed"); process.exit(0); }
  const lookupTable = table.key;
  if (table.state.deactivationSlot === BigInt("18446744073709551615")) {
    await send(L1, [AddressLookupTableProgram.deactivateLookupTable({ lookupTable, authority: authority.publicKey })], "deactivate lookup table (close it after ~513 slots)");
  } else {
    await send(L1, [AddressLookupTableProgram.closeLookupTable({ lookupTable, authority: authority.publicKey, recipient: authority.publicKey })], "close lookup table");
  }
} else {
  throw new Error("usage: ledger | mode <0|1|2> [--rollup] | settle | fees|insurance <amount|all> | close-market | close-receipts <keypair> | close-lookup");
}
process.exit(0); // an open RPC websocket would keep node alive
