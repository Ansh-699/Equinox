import assert from "node:assert/strict";
import test from "node:test";
import { blend, conversionWeight } from "../src/conversion.ts";

const schedule = { from: "locked", to: "listed", start: "2027-04-27T00:00:00Z", end: "2027-05-27T00:00:00Z" };
const at = (iso: string) => Date.parse(iso) / 1000;

test("the ramp is all locked before it starts and all listed from the lockup end", () => {
  assert.equal(conversionWeight(schedule, at("2026-12-02T00:00:00Z")), 0);
  assert.equal(conversionWeight(schedule, at("2027-04-27T00:00:00Z")), 0);
  assert.equal(conversionWeight(schedule, at("2027-05-12T00:00:00Z")), 0.5);
  assert.equal(conversionWeight(schedule, at("2027-05-27T00:00:00Z")), 1);
  assert.equal(conversionWeight(schedule, at("2028-01-01T00:00:00Z")), 1);
});

test("a blend at the endpoints is exactly one basket, and a degraded unused basket does not count", () => {
  const locked = { price: 76, spread: 0, confidence: 0, asOf: 100, degraded: false, reasons: [] };
  const listed = { price: 110, spread: 0.2, confidence: 0.2, asOf: 90, degraded: true, reasons: ["quorum: 2 of 3 issuers"] };
  const start = blend(locked, listed, 0);
  assert.equal(start.price, 76);
  assert.equal(start.degraded, false);
  assert.equal(start.asOf, 100);
  const end = blend(locked, { ...listed, degraded: false }, 1);
  assert.equal(end.price, 110);
  assert.equal(end.asOf, 90);
  const mid = blend(locked, listed, 0.5);
  assert.equal(mid.price, 93);
  assert.equal(mid.degraded, true);
  assert.equal(mid.asOf, 90);
});
