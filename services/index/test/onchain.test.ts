import assert from "node:assert/strict";
import test from "node:test";
import { decodeSnapshot } from "../src/onchain.ts";

test("decodes the program's 128-byte oracle snapshot", () => {
  // OPENAI-PERP's snapshot as read from devnet on 2 Dec 2026, rebuilt field by field.
  const bytes = new Uint8Array(128);
  const view = new DataView(bytes.buffer);
  bytes.set(new TextEncoder().encode("STKORS03"));
  view.setInt32(49, -5, true);
  view.setBigInt64(53, 86_176_746n, true);
  view.setBigUint64(61, 430_883n, true);
  view.setBigUint64(69, 1_796_239_900n, true);
  view.setBigUint64(77, 595_225n, true);
  bytes[86] = 0;
  bytes[87] = 1;
  assert.deepEqual(decodeSnapshot(bytes), { price: 861.76746, confidence: 4.30883, publishedAt: 1_796_239_900, sequence: 595_225, open: true, authenticated: true });
  bytes[86] = 3;
  assert.equal(decodeSnapshot(bytes)!.open, false);
  assert.equal(decodeSnapshot(bytes.subarray(0, 100)), null);
  bytes[0] = 0;
  assert.equal(decodeSnapshot(bytes), null);
});
