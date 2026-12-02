import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import test from "node:test";
import { handler, poll, type State } from "../src/server.ts";

const companies = JSON.parse(readFileSync(new URL("../baskets.json", import.meta.url), "utf8"));
const dec2 = JSON.parse(readFileSync(new URL("./fixtures/simple-price-2026-12-02.json", import.meta.url), "utf8"));
const now = Math.floor(Date.now() / 1000);
// The fixture, re-stamped as fresh.
const fresh = Object.fromEntries(Object.entries(dec2).map(([id, q]) => [id, { ...(q as object), last_updated_at: now - 20 }]));

async function serve(state: State) {
  const server = createServer(handler(state, { corsOrigins: ["https://equinox.ansht.workers.dev"], dashboard: "<html>dash</html>" }));
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  return { base, close: () => new Promise((r) => server.close(r)) };
}
const state = (): State => ({ companies, snapshots: {}, quotes: fresh, fetchedAt: now, lastError: null, onchain: { "SPACEX-PERP": { price: 139.5, confidence: 0.1, publishedAt: now - 3, sequence: 1, open: true, authenticated: true } }, history: {}, historySize: 3, pollS: 60 });

test("GET /v1/index/:symbol returns the index, its spread, age and issuers, with attribution", async () => {
  const { base, close } = await serve(state());
  try {
    for (const symbol of ["SPACEX", "spacex-perp"]) {
      const body = await (await fetch(`${base}/v1/index/${symbol}`)).json();
      assert.equal(body.symbol, "SPACEX-PERP");
      assert.ok(body.price > 139 && body.price < 140);
      for (const field of ["confidence", "spread", "asOf", "ageS"]) assert.equal(typeof body[field], "number", field);
      assert.equal(body.degraded, false);
      assert.equal(body.baskets.listed.issuers.length, 6);
      assert.ok(Math.abs(body.onchain.diffPct) < 1);
      assert.equal(body.attribution.text, "Data by CoinGecko API");
    }
    assert.equal((await fetch(`${base}/v1/index/NOPE`)).status, 404);
  } finally { await close(); }
});

test("a replayed bad print is rejected and does not touch the live state", async () => {
  const s = state();
  const { base, close } = await serve(s);
  try {
    const clean = await (await fetch(`${base}/v1/index/SPACEX`)).json();
    const replay = await (await fetch(`${base}/v1/index/SPACEX?inject=spacex-bstocks-tokenized-stock:1.45`)).json();
    assert.ok(Math.abs(replay.price / clean.price - 1) < 0.0005);
    assert.equal(replay.baskets.listed.issuers.find((i: { id: string }) => i.id === "spacex-bstocks-tokenized-stock").used, false);
    assert.equal(s.quotes["spacex-bstocks-tokenized-stock"].usd, dec2["spacex-bstocks-tokenized-stock"].usd);
    assert.equal((await fetch(`${base}/v1/index/SPACEX?inject=x`)).status, 400);
  } finally { await close(); }
});

test("CORS only for the Equinox origins; healthz follows the last fetch", async () => {
  const s = state();
  const { base, close } = await serve(s);
  try {
    const allowed = await fetch(`${base}/v1/index`, { headers: { origin: "https://equinox.ansht.workers.dev" } });
    assert.equal(allowed.headers.get("access-control-allow-origin"), "https://equinox.ansht.workers.dev");
    assert.equal((await allowed.json()).companies.length, Object.keys(companies).length);
    const other = await fetch(`${base}/v1/index`, { headers: { origin: "https://evil.example" } });
    assert.equal(other.headers.get("access-control-allow-origin"), null);
    assert.equal((await fetch(`${base}/healthz`)).status, 200);
    s.fetchedAt = now - 3_600;
    assert.equal((await fetch(`${base}/healthz`)).status, 503);
    assert.match(await (await fetch(`${base}/`)).text(), /dash/);
    assert.match(await (await fetch(`${base}/index`)).text(), /dash/);
  } finally { await close(); }
});

test("poll keeps the last prices on a failed fetch and caps the history", async () => {
  const s = { ...state(), quotes: {}, fetchedAt: null };
  await poll(s, async () => fresh, "http://127.0.0.1:9");
  assert.equal(s.lastError, null);
  for (let i = 0; i < 4; i++) await poll(s, async () => { throw new Error("HTTP 429"); }, "http://127.0.0.1:9");
  assert.equal(s.lastError, "HTTP 429");
  assert.equal(s.quotes, fresh);
  assert.equal(s.history.SPACEX.length, 3);
  assert.ok(s.history.SPACEX.every((p) => p.price! > 139));
});
