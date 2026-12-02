import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { computeBasket, computeCompany, type Quotes } from "../src/index.ts";

const baskets = JSON.parse(readFileSync(new URL("../baskets.json", import.meta.url), "utf8"));
// CoinGecko /simple/price as returned on 2 Dec 2026 at about 19:31 UTC.
const dec2: Quotes = JSON.parse(readFileSync(new URL("./fixtures/simple-price-2026-12-02.json", import.meta.url), "utf8"));
const asOf = dec2["spacex-xstocks"].last_updated_at!;
const now = asOf + 30;
const copy = (): Quotes => structuredClone(dec2);

test("the Dec 2 SpaceX basket: six issuers, one price inside their range", () => {
  const index = computeBasket(baskets.SPACEX.baskets.listed, dec2, now);
  assert.equal(index.degraded, false);
  assert.equal(index.issuers.filter((i) => i.used).length, 6);
  assert.ok(index.price! >= 139.47 && index.price! <= 139.73, `${index.price}`);
  // Half the range of the used issuers: (139.73 - 139.47) / 2.
  assert.ok(Math.abs(index.spread - 0.13) < 1e-9, `${index.spread}`);
  assert.equal(index.asOf, asOf);
});

test("a 45% bad print from one issuer leaves the index unmoved", () => {
  const clean = computeBasket(baskets.SPACEX.baskets.listed, dec2, now);
  const bad = copy();
  bad["spacex-bstocks-tokenized-stock"].usd! *= 1.45; // the largest volume in the basket
  const index = computeBasket(baskets.SPACEX.baskets.listed, bad, now);
  // Dropping the issuer shifts the median among the other five by cents, not by 45%.
  assert.ok(Math.abs(index.price! / clean.price! - 1) < 0.0005, `${clean.price} -> ${index.price}`);
  const row = index.issuers.find((i) => i.id === "spacex-bstocks-tokenized-stock")!;
  assert.equal(row.used, false);
  assert.match(row.reason!, /outlier/);
  assert.equal(index.degraded, false); // five of six still make the quorum of four
});

test("a bad print on the low side is rejected too", () => {
  const bad = copy();
  bad["spacex-robinhood-tokenized-stock"].usd! *= 0.55;
  const index = computeBasket(baskets.SPACEX.baskets.listed, bad, now);
  assert.equal(index.issuers.find((i) => i.id === "spacex-robinhood-tokenized-stock")!.used, false);
  assert.ok(index.price! > 139);
});

test("losing the quorum reports degraded", () => {
  const thin = copy();
  for (const id of ["spacex-xstocks", "spacex-bstocks-tokenized-stock", "spacex-ondo-tokenized-stock"]) delete thin[id];
  const index = computeBasket(baskets.SPACEX.baskets.listed, thin, now);
  assert.equal(index.degraded, true);
  assert.ok(index.reasons.some((r) => r.includes("quorum")), index.reasons.join());
  assert.equal(index.issuers.find((i) => i.id === "spacex-xstocks")!.reason, "missing");
  // Nothing at all: no price, still degraded.
  const none = computeBasket(baskets.SPACEX.baskets.listed, {}, now);
  assert.equal(none.price, null);
  assert.equal(none.degraded, true);
});

test("a stale issuer is dropped and asOf is the oldest issuer used", () => {
  const stale = copy();
  stale["spacex-ondo-tokenized-stock"].last_updated_at = now - 901; // maxAgeS is 900
  stale["spacex-xstocks"].last_updated_at = now - 600;
  const index = computeBasket(baskets.SPACEX.baskets.listed, stale, now);
  const ondo = index.issuers.find((i) => i.id === "spacex-ondo-tokenized-stock")!;
  assert.equal(ondo.used, false);
  assert.match(ondo.reason!, /stale/);
  assert.equal(index.asOf, now - 600);
});

test("units scale an issuer's token to one share", () => {
  const basket = { label: "t", weightCap: 1, quorum: 1, maxAgeS: 60, issuers: [{ id: "a", issuer: "A", unit: 0.25 }] };
  const index = computeBasket(basket, { a: { usd: 400, usd_24h_vol: 1, last_updated_at: now } }, now);
  assert.equal(index.price, 100);
});

test("one issuer cannot carry the index past its weight cap", () => {
  // 99% of the volume sits on the high print; capped at 30% it is not the median.
  const basket = { label: "t", weightCap: 0.3, quorum: 1, maxAgeS: 60, issuers: ["a", "b", "c", "d"].map((id) => ({ id, issuer: id, unit: 1 })) };
  const quote = (usd: number, vol: number) => ({ usd, usd_24h_vol: vol, last_updated_at: now });
  const index = computeBasket(basket, { a: quote(100, 1), b: quote(100.2, 1), c: quote(100.4, 1), d: quote(100.8, 9_900) }, now);
  assert.ok(index.price! < 100.8, `${index.price}`);
  assert.ok(Math.abs(index.issuers.find((i) => i.id === "d")!.weight - 0.3) < 1e-9);
  const uncapped = computeBasket({ ...basket, weightCap: 1 }, { a: quote(100, 1), b: quote(100.2, 1), c: quote(100.4, 1), d: quote(100.8, 9_900) }, now);
  assert.equal(uncapped.price, 100.8);
});

test("chain confidence is the spread, clamped to 0.9% of the price", () => {
  // OpenAI's wrappers span $743 to $1,031: the true spread is far above the program's 1% limit.
  const openai = computeBasket(baskets.OPENAI.baskets.locked, dec2, now);
  assert.equal(openai.degraded, false);
  assert.ok(openai.spread > openai.price! * 0.1);
  assert.ok(Math.abs(openai.confidence - openai.price! * 0.009) < 1e-9);
  assert.ok(openai.confidence < openai.price! / 100);
  // A tight basket posts its own spread.
  const spacex = computeBasket(baskets.SPACEX.baskets.listed, dec2, now);
  assert.equal(spacex.confidence, spacex.spread);
});

test("a company reports the listed against locked discount", () => {
  const anthropic = computeCompany(baskets.ANTHROPIC, dec2, now);
  assert.equal(anthropic.degraded, false);
  assert.ok(Math.abs(anthropic.price! - 77.52) < 1e-9, `${anthropic.price}`); // Dec 2: still all locked
  assert.ok(anthropic.lockedDiscountPct! < -25 && anthropic.lockedDiscountPct! > -35, `${anthropic.lockedDiscountPct}`);
  const spacex = computeCompany(baskets.SPACEX, dec2, now);
  assert.equal(spacex.price, spacex.baskets.listed.price);
});
