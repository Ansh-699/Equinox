// ListMarket on L1 for each entry of a markets file, in index order; in
// rollup mode each market is delegated as it is created.
//
//   node scripts/v2/list-markets.mjs --markets scripts/v2/markets.example.json [--validator ...] [--send]
import { banner, loadJson, loadSigner, options, rollupOf, rpcFor, send, v2 } from "./lib.mjs";

const o = options({ markets: "scripts/v2/markets.example.json" });
banner(o, "equinox-v2 list markets");
const admin = await loadSigner(o.keypair);
const rpc = rpcFor(o.l1);
for (const m of loadJson(o.markets)) {
  await send(o, rpc, `ListMarket ${m.index} ${m.symbol}`, [await v2.ix.listMarket({ admin: admin.address, rollup: rollupOf(o), ...m })], admin);
}
