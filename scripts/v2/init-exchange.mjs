// InitExchange, InitSingletons, SetRoles and both funds, from the admin key.
// InitExchange is first-come: run this right after the deploy.
//
//   node scripts/v2/init-exchange.mjs --mint <USDC mint> [--validator <ER identity>]
//     [--keeper <key>] [--reporter <key>] [--taker-fee 10] [--maker-fee 5] [--send]
import { address } from "@solana/kit";
import { accountBytes, banner, loadSigner, options, rollupOf, rpcFor, send, v2 } from "./lib.mjs";

const o = options({ "taker-fee": "10", "maker-fee": "5" });
banner(o, "equinox-v2 init exchange");
const mint = o.get("mint");
if (!mint) throw new Error("--mint is required");
const admin = await loadSigner(o.keypair);
const keeper = address(o.get("keeper") ?? admin.address);
const reporter = address(o.get("reporter") ?? keeper);
const rollup = rollupOf(o);
const rpc = rpcFor(o.l1);
const fees = { takerFeeBps: Number(o["taker-fee"]), makerFeeBps: Number(o["maker-fee"]) };

// Safe to rerun after a partial failure: a step whose account already exists is skipped.
const exists = async (account) => (await accountBytes(rpc, account)) !== null;
if (await exists(await v2.exchangePda())) console.log("InitExchange: exchange exists, skipped");
else {
  await send(o, rpc, "InitExchange", [
    await v2.ix.initExchange({ admin: admin.address, mint: address(mint), ...fees, validator: rollup?.validator ?? v2.ZERO_ADDRESS }),
  ], admin);
}
if (await exists(await v2.checkpointPda())) console.log("InitSingletons: checkpoint exists, skipped");
else await send(o, rpc, "InitSingletons", [await v2.ix.initSingletons({ admin: admin.address, rollup })], admin);
await send(o, rpc, "SetRoles", [
  await v2.ix.setRoles({ admin: admin.address, newAdmin: v2.ZERO_ADDRESS, guardian: v2.ZERO_ADDRESS, reporters: [reporter, v2.ZERO_ADDRESS], keeper, ...fees }),
], admin);
for (const kind of [v2.FUND_INSURANCE, v2.FUND_LP_VAULT]) {
  if (await exists(await v2.userPda(await v2.fundOwner(kind)))) {
    console.log(`OpenFund ${kind ? "lp vault" : "insurance"}: exists, skipped`);
    continue;
  }
  await send(o, rpc, `OpenFund ${kind ? "lp vault" : "insurance"}`, [await v2.ix.openFund({ admin: admin.address, kind, rollup })], admin);
}
