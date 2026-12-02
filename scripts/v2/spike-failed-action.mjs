// Spike (b): does a commit revert when its post-commit action fails?
//
// RequestWithdrawal commits the user's account and schedules PayWithdrawal on
// L1 as the post-commit action. This makes that transfer fail on purpose:
// the trader empties and closes their USDC token account on L1 first, so the
// action's token transfer has no destination. Then it watches L1:
//   * user account on L1 carries the new withdrawal ticket -> the commit
//     landed although the action failed (no revert)
//   * user account unchanged                               -> the commit was
//     reverted with the action (or never landed)
// Afterwards the trader recreates the token account and anyone can send
// PayWithdrawal again (it is idempotent per ticket).
//
// Needs a trader with an open, delegated account and free collateral, and
// SPENDS devnet SOL: dry run without --send.
//
//   node scripts/v2/spike-failed-action.mjs --mint <mint> --amount 1000000 [--keypair trader.json] [--validator ...] [--send]
import { getCloseAccountInstruction, getTransferInstruction } from "@solana-program/token";
import { address } from "@solana/kit";
import { accountBytes, banner, loadSigner, options, rollupOf, rpcFor, send, v2 } from "./lib.mjs";

const o = options({ amount: "1000000" });
banner(o, "spike: failing post-commit action");
const mint = address(o.get("mint") ?? (() => { throw new Error("--mint is required"); })());
const rollup = rollupOf(o);
if (!rollup) throw new Error("--validator is required: the spike is about rollup commits");
const trader = await loadSigner(o.keypair);
const [l1, er] = [rpcFor(o.l1), rpcFor(o.er)];
const ata = await v2.ataPda(trader.address, mint);
const user = await v2.userPda(trader.address);
const ticket = await v2.ticketPda(trader.address);

// A token account with a balance cannot be closed: the trader must hold 0
// on L1 already, or name another token account of theirs with --sink.
const { value: balance } = await l1.getTokenAccountBalance(ata).send().catch(() => ({ value: { amount: "0" } }));
const sink = o.get("sink");
const steps = [];
if (BigInt(balance.amount) > 0n) {
  if (!sink) throw new Error(`the trader holds ${balance.amount} on L1: pass --sink <a token account of theirs> to park it`);
  steps.push(getTransferInstruction({ source: ata, destination: address(sink), authority: trader, amount: BigInt(balance.amount) }));
}
steps.push(getCloseAccountInstruction({ account: ata, destination: trader.address, owner: trader }));
await send(o, l1, "L1: empty and close the trader's token account", steps, trader);

const userBefore = await accountBytes(l1, user);
const ticketBefore = await accountBytes(l1, ticket);
await send(o, er, "ER: RequestWithdrawal (commit + PayWithdrawal action)", [
  await v2.ix.requestWithdrawal({ owner: trader.address, mint, amount: BigInt(o.amount), rollup }),
], trader);
if (!o.send) process.exit(0);

const started = Date.now();
let verdict = "nothing changed on L1 within 120 s: the commit did not land, or was reverted with the action";
while (Date.now() - started < 120_000) {
  const [u, t] = [await accountBytes(l1, user), await accountBytes(l1, ticket)];
  const changed = (a, b) => a && b && Buffer.compare(Buffer.from(a.data), Buffer.from(b.data)) !== 0;
  if (changed(userBefore, u) || changed(ticketBefore, t)) {
    verdict = `the commit LANDED after ${Date.now() - started} ms although the action could not pay: commits do not revert with their action`;
    break;
  }
  await new Promise((r) => setTimeout(r, 1_000));
}
console.log(verdict);
console.log("Inspect the action's transaction in the rollup logs (the ER transaction above) for the failure reason.");
console.log(`Recover: recreate the ATA, then: node scripts/v2/pay-withdrawal.mjs --owner ${trader.address} --mint ${mint} --send`);
