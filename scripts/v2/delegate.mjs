// The program delegates its accounts when it creates them (InitSingletons,
// OpenAccount, OpenFund, ListMarket carry delegation tails in rollup mode),
// so there is no separate delegate step. This checks, read-only, that each
// shared account is delegated on L1 and present in the rollup.
//
//   node scripts/v2/delegate.mjs [--markets file] [--l1 ...] [--er ...]
import { accountBytes, banner, loadJson, options, rpcFor, v2 } from "./lib.mjs";

const o = options({ markets: "scripts/v2/markets.example.json" });
banner(o, "equinox-v2 delegation status");
const [l1, er] = [rpcFor(o.l1), rpcFor(o.er)];
const accounts = [
  ["checkpoint", await v2.checkpointPda()],
  ["price board", await v2.priceBoardPda()],
  ["insurance", await v2.userPda(await v2.fundOwner(0))],
  ["lp vault", await v2.userPda(await v2.fundOwner(1))],
  ...(await Promise.all(loadJson(o.markets).map(async (m) => [`market ${m.index}`, await v2.marketPda(m.index)]))),
];
let ok = true;
for (const [name, account] of accounts) {
  const [base, rollup] = [await accountBytes(l1, account), await accountBytes(er, account)];
  const delegated = base?.owner === v2.DELEGATION_PROGRAM_ID;
  const live = rollup?.owner === v2.PROGRAM_ID;
  ok &&= delegated && live;
  console.log(`  ${name.padEnd(12)} ${account}  L1 ${base ? (delegated ? "delegated" : `owner ${base.owner}`) : "missing"}, ER ${live ? "present" : rollup ? `owner ${rollup.owner}` : "missing"}`);
}
process.exit(ok ? 0 : 1);
