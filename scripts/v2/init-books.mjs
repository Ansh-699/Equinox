// In the rollup: creates every market's 8 book pages and fill ring
// (ephemeral accounts sponsored by the market) and marks it active. Pages
// that already exist are skipped, so this also restores books a rollup
// reset dropped. --reinit first moves each market to a new book epoch
// (ReinitBook, keeper key), voiding orders a reset left behind.
//
//   node scripts/v2/init-books.mjs [--markets file] [--er ...] [--reinit] [--send]
import { accountBytes, banner, loadJson, loadSigner, options, rpcFor, send, v2 } from "./lib.mjs";

const o = options({ markets: "scripts/v2/markets.example.json" });
banner(o, "equinox-v2 init books (rollup)");
const admin = await loadSigner(o.keypair);
const er = rpcFor(o.er);
for (const m of loadJson(o.markets)) {
  if (o.has("reinit")) await send(o, er, `ReinitBook ${m.index}`, [await v2.ix.reinitBook({ keeper: admin.address, index: m.index })], admin);
  for (const side of [v2.BID, v2.ASK]) {
    for (let page = 0; page < v2.BOOK_PAGES_PER_SIDE; page++) {
      if (await accountBytes(er, await v2.bookPagePda(m.index, side, page))) continue;
      await send(o, er, `CreateBook ${m.index} side ${side} page ${page}`, [await v2.ix.createBook({ payer: admin.address, index: m.index, kind: 0, side, page })], admin);
    }
  }
  if (!(await accountBytes(er, await v2.ringPda(m.index))))
    await send(o, er, `CreateBook ${m.index} ring`, [await v2.ix.createBook({ payer: admin.address, index: m.index, kind: 1, side: 0, page: 0 })], admin);
  await send(o, er, `SetMarket ${m.index} active`, [await v2.ix.setMarket({ admin: admin.address, mode: v2.MODE_ACTIVE, ...m })], admin);
}
