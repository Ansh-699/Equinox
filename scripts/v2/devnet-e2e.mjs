// End-to-end run against the live devnet exchange and the MagicBlock devnet
// rollup: two traders get test USDC, open delegated accounts, deposit, trade
// against each other, and one withdraws (checkpoint, commit, post-commit
// payout on L1). It needs keeper-v2 running (it posts prices, consumes fills
// and runs the checkpoint) and prints each step's latency and fee.
//
//   node scripts/v2/devnet-e2e.mjs --send [--market 1] [--out /tmp/equinox-v2-devnet-e2e.json]
//     [--l1 <url>] [--validator <rollup identity>]
//     [--admin <key>] [--mint-authority <key>] [--alice <key>] [--bob <key>]
//
// Keys default to ~/.config/solana/{id,eqv2-mint-authority,eqv2-alice,eqv2-bob}.json.
// Each run is repeatable: accounts that exist are reused, and the traders'
// USDC is topped up to 1,000 first.
import { writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { address } from "@solana/kit";
import { getTransferSolInstruction } from "@solana-program/system";
import { getCreateAssociatedTokenIdempotentInstruction, getMintToInstruction } from "@solana-program/token";
import { accountBytes, banner, loadSigner, options, rpcFor, send as sendTx, v2 } from "./lib.mjs";

const keys = `${homedir()}/.config/solana`;
const o = options({
  out: "/tmp/equinox-v2-devnet-e2e.json",
  market: "1",
  admin: `${keys}/id.json`,
  "mint-authority": `${keys}/eqv2-mint-authority.json`,
  alice: `${keys}/eqv2-alice.json`,
  bob: `${keys}/eqv2-bob.json`,
});
o.validator = o.validator ?? "MAS1Dt9qreoRMQ14YQuhg8UTZMMzDdKhmkZMECCzk57";
banner(o, "equinox-v2 devnet end-to-end");
if (!o.send) {
  console.log("needs --send: it spends devnet SOL and test USDC");
  process.exit(0);
}
const index = Number(o.market);
const [l1, er] = [rpcFor(o.l1), rpcFor(o.er)];
const rollup = { validator: address(o.validator) };
const [admin, minter, alice, bob] = await Promise.all([o.admin, o["mint-authority"], o.alice, o.bob].map(loadSigner));
const exchange = v2.decodeExchange((await accountBytes(l1, await v2.exchangePda())).data);
const mint = exchange.collateralMint;

const steps = [];
const save = () => writeFileSync(o.out, JSON.stringify({ l1: o.l1, er: o.er, market: index, steps }, (_, v) => (typeof v === "bigint" ? v.toString() : v), 2));
async function step(name, rpc, instructions, payer, extra) {
  const where = rpc === er ? "ER" : "L1";
  const r = await sendTx(o, rpc, `${where} ${name}`, instructions, payer, extra);
  steps.push({ step: name, where, ms: r.ms, fee: r.fee, signature: r.signature });
  save();
  return r;
}
const note = (name, where, ms, detail) => {
  steps.push({ step: name, where, ms, detail });
  console.log(`${where} ${name}: ${ms} ms${detail ? ` (${detail})` : ""}`);
  save();
};
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, check, timeoutMs = 60_000) {
  const started = Date.now();
  for (;;) {
    const value = await check();
    if (value) return { value, ms: Date.now() - started };
    if (Date.now() - started > timeoutMs) throw new Error(`timed out waiting for ${what}`);
    await wait(250);
  }
}
const tokenBalance = async (owner) => {
  try {
    const { value } = await l1.getTokenAccountBalance(await v2.ataPda(owner, mint)).send();
    return BigInt(value.amount);
  } catch {
    return 0n;
  }
};
const userOf = async (owner, rpc) => {
  const a = await accountBytes(rpc, await v2.userPda(owner));
  return a ? v2.decodeUserAccount(a.data) : null;
};

// 1. SOL for fees and rent, and 1,000 test USDC each.
for (const t of [alice, bob]) {
  const sol = (await l1.getBalance(t.address).send()).value;
  if (sol < 30_000_000n) await step(`fund ${t.address.slice(0, 4)} with 0.04 SOL`, l1, [getTransferSolInstruction({ source: admin, destination: t.address, amount: 40_000_000n })], admin);
  const have = await tokenBalance(t.address);
  const ata = await v2.ataPda(t.address, mint);
  await step(`${t.address.slice(0, 4)} ATA and test USDC`, l1, [
    getCreateAssociatedTokenIdempotentInstruction({ payer: t, ata, owner: t.address, mint }),
    ...(have < 1_000_000_000n ? [getMintToInstruction({ mint, token: ata, mintAuthority: minter, amount: 1_000_000_000n - have })] : []),
  ], t, [minter]);
}

// 2. Delegated accounts and a deposit.
for (const t of [alice, bob]) {
  if (!(await accountBytes(l1, await v2.userPda(t.address)))) {
    await step(`${t.address.slice(0, 4)} OpenAccount (delegates 2)`, l1, [await v2.ix.openAccount({ owner: t.address, rollup })], t);
  }
  const received = await until("the account in the rollup", async () => (await userOf(t.address, er)) !== null);
  note(`${t.address.slice(0, 4)} account visible in the rollup`, "ER", received.ms);
  await step(`${t.address.slice(0, 4)} Deposit 500 USDC`, l1, [await v2.ix.deposit({ owner: t.address, mint, amount: 500_000_000n })], t);
}

// 3. The price the keeper posted, as the limit price.
const board = v2.decodePriceBoard((await accountBytes(er, await v2.priceBoardPda())).data);
const slot = board.slots[index];
if (!slot.price) throw new Error(`no price posted for market ${index}: is keeper-v2 running?`);
const tick = 100n;
const price = (slot.price / tick) * tick;
const quantity = 100n; // 100 lots = 1 share at the devnet lot size
console.log(`market ${index}: price ${price} atoms per lot, sequence ${slot.sequence}`);

// 4. A trade: bob rests an ask, alice takes it.
const order = { index, stp: v2.STP_ABORT, price };
const clientId = BigInt(Date.now());
const sellerBefore = await userOf(bob.address, er);
await step("PlaceOrder bob ask rests", er, [await v2.ix.placeOrder({ signer: bob.address, side: v2.ASK, kind: v2.ORDER_LIMIT, quantity, clientOrderId: clientId, ...order })], bob);
await step("PlaceOrder alice IOC bid fills", er, [await v2.ix.placeOrder({ signer: alice.address, side: v2.BID, kind: v2.ORDER_IOC, quantity, clientOrderId: clientId + 1n, ...order })], alice);
const taker = await userOf(alice.address, er);
const takerPosition = taker.positions.find((p) => p.market === index);
if (!takerPosition || takerPosition.base !== quantity) throw new Error(`alice should be long ${quantity} lots, has ${takerPosition?.base}`);
note("alice long after the fill", "ER", 0, `base ${takerPosition.base}, collateral ${taker.collateral}`);
// The maker's side settles when ConsumeEvents applies the fill; keeper-v2 does that within a tick.
const maker = await until("bob's fill to be consumed", async () => {
  const u = await userOf(bob.address, er);
  const p = u.positions.find((x) => x.market === index);
  return p && p.base === -quantity ? u : null;
}, 30_000);
note("bob short after ConsumeEvents (keeper)", "ER", maker.ms, `collateral ${maker.value.collateral}, before ${sellerBefore?.collateral}`);

// 5. Close both positions at the same price, then withdraw.
await step("PlaceOrder alice ask rests (close)", er, [await v2.ix.placeOrder({ signer: alice.address, side: v2.ASK, kind: v2.ORDER_LIMIT, quantity, clientOrderId: clientId + 2n, ...order })], alice);
await step("PlaceOrder bob IOC bid fills (close)", er, [await v2.ix.placeOrder({ signer: bob.address, side: v2.BID, kind: v2.ORDER_IOC, quantity, clientOrderId: clientId + 3n, ...order })], bob);
await until("alice's close to be consumed", async () => {
  const u = await userOf(alice.address, er);
  return u.positions.every((p) => p.market === v2.NO_MARKET || p.base === 0n);
}, 30_000);

const before = await tokenBalance(alice.address);
await step("RequestWithdrawal alice 100 USDC (commit + action)", er, [await v2.ix.requestWithdrawal({ owner: alice.address, mint, amount: 100_000_000n, rollup })], alice);
const paid = await until("the payout on L1", async () => ((await tokenBalance(alice.address)) > before ? true : null), 240_000);
note("payout on L1 after the request", "L1", paid.ms, `ATA ${before} -> ${await tokenBalance(alice.address)}`);
console.log(`done: ${steps.length} steps written to ${o.out}`);
