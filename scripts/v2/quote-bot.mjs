// A devnet quote bot: keeps one post-only bid and one post-only ask around
// the index price of every market, so the book has someone to trade with.
// It is a test fixture, not a market maker: fixed size, fixed spread, no
// inventory management, and it re-quotes only when the index has moved.
//
//   node scripts/v2/quote-bot.mjs --keypair ~/.config/solana/eqv2-alice.json [--markets file]
//     [--spread-bps 40] [--notional 150] [--interval 5] [--send]
//
// Each order is about --notional dollars at the index (the program asks for
// more margin the wider the index price's confidence, up to 100% at 1%).
// The keypair needs an open, funded account. Orders stand in the rollup and
// cost nothing; an order refused during a checkpoint is simply retried on
// the next round.
import { accountBytes, banner, loadJson, loadSigner, options, rpcFor, send, v2 } from "./lib.mjs";

const o = options({ markets: "scripts/v2/markets.devnet.json", "spread-bps": "40", notional: "150", interval: "5" });
banner(o, "equinox-v2 quote bot");
const maker = await loadSigner(o.keypair);
const er = rpcFor(o.er);
const markets = loadJson(o.markets);
const spread = BigInt(o["spread-bps"]);
const notionalAtoms = BigInt(Math.round(Number(o.notional) * 1e6));
const BPS = 10_000n;
// Re-quote once the index is this far (bps) from the price the order was placed at.
const TOLERANCE_BPS = spread / 4n;

async function round() {
  const board = v2.decodePriceBoard((await accountBytes(er, await v2.priceBoardPda())).data);
  for (const m of markets) {
    const { price: index } = board.slots[m.index];
    if (index <= 0n) continue;
    const tick = BigInt(m.tick);
    const lots = notionalAtoms / index > 0n ? notionalAtoms / index : 1n;
    const want = { [v2.BID]: ((index * (BPS - spread)) / BPS / tick) * tick, [v2.ASK]: (((index * (BPS + spread)) / BPS + tick - 1n) / tick) * tick };
    const market = v2.decodeMarket((await accountBytes(er, await v2.marketPda(m.index))).data);
    const pages = [];
    for (const side of [v2.BID, v2.ASK]) for (let p = 0; p < v2.BOOK_PAGES_PER_SIDE; p++) {
      const account = await accountBytes(er, await v2.bookPagePda(m.index, side, p));
      if (account) pages.push(v2.decodeBookPage(account.data));
    }
    const mine = pages.filter((p) => p.epoch === market.bookEpoch).flatMap((p) => p.orders.filter((x) => x.owner === maker.address).map((x) => ({ ...x, side: p.side })));
    for (const side of [v2.BID, v2.ASK]) {
      const resting = mine.filter((x) => x.side === side);
      const fresh = resting.length === 1 && (resting[0].quantity > lots ? resting[0].quantity - lots : lots - resting[0].quantity) * 4n <= lots
        && ((resting[0].price > want[side] ? resting[0].price - want[side] : want[side] - resting[0].price) * BPS) / want[side] <= TOLERANCE_BPS;
      if (fresh) continue;
      const instructions = [];
      for (const x of resting) instructions.push(await v2.ix.cancelOrder({ signer: maker.address, index: m.index, side, sequence: x.sequence, price: x.price }));
      instructions.push(await v2.ix.placeOrder({ signer: maker.address, index: m.index, side, kind: v2.ORDER_POST_ONLY, stp: v2.STP_ABORT, price: want[side], quantity: lots, clientOrderId: BigInt(Date.now()) }));
      try {
        await send(o, er, `${m.symbol} ${side === v2.BID ? "bid" : "ask"} ${want[side]} x ${lots}`, instructions, maker);
      } catch (e) {
        console.log(`${m.symbol}: ${String(e.message).split("\n")[0]}`);
      }
    }
  }
}

do {
  await round();
  if (o.send) await new Promise((r) => setTimeout(r, Number(o.interval) * 1000));
} while (o.send);
