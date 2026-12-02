// Winding down: market mode, books, market, and a trader's account.
//
//   node scripts/v2/close.mjs mode <index> <0 active|1 reduce-only|2 halted|3 closing> [--markets file]   rollup, admin
//   node scripts/v2/close.mjs books <index> --validator <identity>                                         rollup, admin
//   node scripts/v2/close.mjs market <index>                                                              L1, admin
//   node scripts/v2/close.mjs release [--validator <identity>]                                            rollup, the trader
//   node scripts/v2/close.mjs account --mint <mint>                                                       L1, the trader
//
// Add --send to sign and send; the key is --keypair.
import { address } from "@solana/kit";
import { banner, loadJson, loadSigner, options, rollupOf, rpcFor, send, v2 } from "./lib.mjs";

const o = options({ markets: "scripts/v2/markets.example.json" });
const [command, ...args] = process.argv.slice(2).filter((a, i, all) => !a.startsWith("--") && !(all[i - 1] ?? "").match(/^--(?!send)/));
banner(o, `equinox-v2 close: ${command}`);
const signer = await loadSigner(o.keypair);
const [l1, er] = [rpcFor(o.l1), rpcFor(o.er)];
const index = Number(args[0]);

if (command === "mode") {
  const m = loadJson(o.markets).find((x) => x.index === index);
  if (!m) throw new Error(`market ${index} is not in ${o.markets}: SetMarket rewrites its parameters too`);
  await send(o, er, `SetMarket ${index} mode ${args[1]}`, [await v2.ix.setMarket({ admin: signer.address, ...m, mode: Number(args[1]) })], signer);
} else if (command === "books") {
  await send(o, er, `CloseBooks ${index}`, [await v2.ix.closeBooks({ admin: signer.address, index, rollup: rollupOf(o) })], signer);
} else if (command === "market") {
  await send(o, l1, `CloseMarket ${index}`, [await v2.ix.closeMarket({ admin: signer.address, index })], signer);
} else if (command === "release") {
  await send(o, er, "ReleaseAccount", [await v2.ix.releaseAccount({ owner: signer.address, rollup: rollupOf(o) })], signer);
} else if (command === "account") {
  await send(o, l1, "CloseAccount", [await v2.ix.closeAccount({ owner: signer.address, mint: address(o.get("mint")) })], signer);
} else {
  throw new Error("usage: close.mjs mode|books|market|release|account (see the header)");
}
