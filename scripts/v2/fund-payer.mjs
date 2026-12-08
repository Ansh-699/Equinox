// Tops up the Checkpoint PDA, the exchange's delegated fee payer, with
// lamports in the rollup. MagicBlock sponsors a delegated account's first
// commits; after that every committed account is charged 1,000,000 lamports
// to the payer, and a payer holding only its rent-exempt minimum cannot
// pay (the rollup refuses with InsufficientFundsForRent). Run it before the
// first checkpoint or withdrawal and whenever `delegate.mjs` shows the
// payer's rollup balance close to its rent.
//
//   node scripts/v2/fund-payer.mjs [--sol 0.05] [--send]
//
// The lamports travel through the ephemeral SPL token program on L1 (a
// one-shot delegated lamports account the rollup merges into the payer), so
// the sender pays the amount plus the L1 fee and the rollup balance rises a
// moment later.
import { lamportsDelegatedTransferIx } from "@magicblock-labs/ephemeral-rollups-kit";
import { accountBytes, banner, loadSigner, options, rpcFor, send, v2 } from "./lib.mjs";

const o = options({ sol: "0.05" });
banner(o, "equinox-v2 fund the commit fee payer");
const admin = await loadSigner(o.keypair);
const [l1, er] = [rpcFor(o.l1), rpcFor(o.er)];
const payer = await v2.checkpointPda();
const amount = BigInt(Math.round(Number(o.sol) * 1e9));
const balance = async () => (await accountBytes(er, payer))?.lamports ?? 0n;

const before = await balance();
console.log(`checkpoint ${payer}: ${before} lamports in the rollup, topping up ${amount}`);
const salt = crypto.getRandomValues(new Uint8Array(32));
await send(o, l1, "TopUp checkpoint (L1)", [await lamportsDelegatedTransferIx(admin.address, payer, amount, salt)], admin);
if (o.send) {
  const started = Date.now();
  while ((await balance()) < before + amount) {
    if (Date.now() - started > 60_000) throw new Error(`the rollup balance did not rise by ${amount} within 60 s`);
    await new Promise((r) => setTimeout(r, 500));
  }
  console.log(`rollup balance ${before} -> ${await balance()} after ${Date.now() - started} ms`);
}
