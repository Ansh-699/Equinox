// Spike (a): what happens to the books, which are MagicBlock ephemeral
// accounts (they live only in the rollup, rent (len + 60) * 32 lamports from
// the market's balance).
//
//   --record              snapshot every page and ring of each market (read-only)
//   --check               compare with the snapshot: run after 24 h, and again
//                         after the rollup restarts (the slot going backwards
//                         or the version changing shows a restart)
//   --refund --index N    CloseBooks on a market in mode Closing and report the
//                         market's lamports before and after (needs --send)
//
// The size ceiling comes from the validator source, not from a probe: the
// magic program refuses data_len > 10 MiB (MAX_MAGIC_ACCOUNT_DATA_LEN,
// programs/magic-program/src/magic_accounts/mod.rs) and only a program can
// create one (validate_common needs an effective caller), so a client
// cannot probe it without a test program.
//
//   node scripts/v2/spike-ephemeral.mjs --record [--markets file] [--state /tmp/equinox-v2-books.json]
import { createHash } from "node:crypto";
import { existsSync, writeFileSync } from "node:fs";
import { accountBytes, banner, loadJson, loadSigner, options, rollupOf, rpcFor, send, v2 } from "./lib.mjs";

const o = options({ markets: "scripts/v2/markets.example.json", state: "/tmp/equinox-v2-books.json" });
banner(o, "spike: ephemeral book accounts");
const er = rpcFor(o.er);
const rent = (len) => (len + 60) * 32;

async function books(index) {
  const out = [];
  for (const side of [v2.BID, v2.ASK]) {
    for (let page = 0; page < v2.BOOK_PAGES_PER_SIDE; page++) out.push([`${index}/${side}/${page}`, await v2.bookPagePda(index, side, page)]);
  }
  out.push([`${index}/ring`, await v2.ringPda(index)]);
  return out;
}

async function look() {
  const { slot, version } = { slot: await er.getSlot().send(), version: (await er.getVersion().send())["solana-core"] };
  const accounts = [];
  for (const m of loadJson(o.markets)) {
    for (const [name, address] of await books(m.index)) {
      const a = await accountBytes(er, address);
      accounts.push(a
        ? { name, address, size: a.data.length, lamports: Number(a.lamports), expectedRent: rent(a.data.length), sha256: createHash("sha256").update(a.data).digest("hex") }
        : { name, address, missing: true });
    }
  }
  return { asOf: new Date().toISOString(), slot: Number(slot), version, accounts };
}

if (o.has("refund")) {
  const index = Number(o.get("index"));
  const admin = await loadSigner(o.keypair);
  const market = await v2.marketPda(index);
  const before = await accountBytes(er, market);
  const sizes = await Promise.all((await books(index)).map(async ([, a]) => (await accountBytes(er, a))?.data.length ?? 0));
  const expected = sizes.reduce((sum, len) => sum + (len ? rent(len) : 0), 0);
  await send(o, er, `CloseBooks ${index}`, [await v2.ix.closeBooks({ admin: admin.address, index, rollup: rollupOf(o) })], admin);
  if (o.send) {
    const after = await accountBytes(er, market);
    console.log(`market lamports ${before.lamports} -> ${after.lamports} (delta ${Number(after.lamports) - Number(before.lamports)}, expected refund ${expected})`);
  }
} else if (o.has("check")) {
  if (!existsSync(o.state)) throw new Error(`no snapshot at ${o.state}: run --record first`);
  const was = loadJson(o.state);
  const now = await look();
  const hours = ((Date.parse(now.asOf) - Date.parse(was.asOf)) / 3.6e6).toFixed(1);
  console.log(`snapshot ${hours} h old; slot ${was.slot} -> ${now.slot}${now.slot < was.slot ? " (went BACK: the rollup restarted)" : ""}; version ${was.version} -> ${now.version}`);
  for (const [i, a] of was.accounts.entries()) {
    const b = now.accounts[i];
    const verdict = a.missing ? "was missing" : b.missing ? "GONE" : b.sha256 === a.sha256 ? "unchanged" : "changed (orders moved)";
    console.log(`  ${a.name.padEnd(8)} ${verdict}`);
  }
} else {
  const snap = await look();
  writeFileSync(o.state, JSON.stringify(snap, null, 2));
  for (const a of snap.accounts) console.log(`  ${a.name.padEnd(8)} ${a.missing ? "missing" : `${a.size} B, ${a.lamports} lamports (rent formula ${a.expectedRent})`}`);
  console.log(`snapshot at slot ${snap.slot} written to ${o.state}`);
}
