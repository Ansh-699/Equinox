import { generateKeyPairSigner, getBase64Encoder, getTransactionDecoder, type Instruction } from "@solana/kit";
import { describe, expect, it } from "vitest";

import * as v2 from "../../../clients/equinox-v2/src/index.ts";
import { configFromEnv, Keeper } from "./keeper.ts";
import { Status } from "./status.ts";

describe("status", () => {
  it("reports landed ages and is healthy only while required jobs are fresh", () => {
    const s = new Status(1_000);
    s.landed("postPrice", "sig1", 1_010);
    s.failed("liquidate", "NotLiquidatable");
    const report = s.report(1_030, 30, ["postPrice"]);
    expect(report.jobs.postPrice).toMatchObject({ ageSeconds: 20, landed: 1, lastSignature: "sig1" });
    expect(report.jobs.liquidate).toMatchObject({ ageSeconds: null, failed: 1, lastError: "NotLiquidatable" });
    expect(report.healthy).toBe(true);
    expect(s.report(1_041, 30, ["postPrice"]).healthy).toBe(false);
    expect(s.report(1_030, 30, ["postPrice", "finishCheckpoint"]).healthy).toBe(false);
  });
});

/** An RPC that answers like a validator and keeps what it was sent. */
function fakeRpc(statusErr: unknown = null) {
  const sent: string[] = [];
  const call = <T>(value: T) => ({ send: async () => value });
  const rpc = {
    getLatestBlockhash: () => call({ value: { blockhash: "11111111111111111111111111111111", lastValidBlockHeight: 10n } }),
    sendTransaction: (wire: string) => (sent.push(wire), call("sig")),
    getSignatureStatuses: () => call({ value: [{ err: statusErr, confirmationStatus: "confirmed" }] }),
  };
  return { rpc, sent };
}

describe("submit", () => {
  const config = configFromEnv({}, ["node", "keeper.ts"]);

  it("only logs in dry-run mode", async () => {
    const signer = await generateKeyPairSigner();
    const { rpc, sent } = fakeRpc();
    const keeper = new Keeper(config, rpc as never, signer, async () => { throw new Error("unused"); });
    expect(await keeper.submit("consumeEvents", [])).toBe(false);
    expect(sent).toEqual([]);
  });

  it("signs with the keeper key as fee payer and records the landing", async () => {
    const signer = await generateKeyPairSigner();
    const { rpc, sent } = fakeRpc();
    const keeper = new Keeper({ ...config, send: true }, rpc as never, signer, async () => { throw new Error("unused"); });
    const instruction: Instruction = await v2.ix.beginCheckpoint({ keeper: signer.address, indexes: [0] });
    expect(await keeper.submit("beginCheckpoint", [instruction])).toBe(true);
    const tx = getTransactionDecoder().decode(getBase64Encoder().encode(sent[0]));
    expect(Object.keys(tx.signatures)).toEqual([signer.address]);
    expect(Object.values(tx.signatures)[0]).not.toBeNull();
    expect(keeper.status.report(Math.floor(Date.now() / 1000), 30, ["beginCheckpoint"]).healthy).toBe(true);
  });

  it("records a transaction the program refused as failed", async () => {
    const signer = await generateKeyPairSigner();
    const { rpc } = fakeRpc({ InstructionError: [0, { Custom: 0x7022 }] });
    const keeper = new Keeper({ ...config, send: true }, rpc as never, signer, async () => { throw new Error("unused"); });
    const instruction = await v2.ix.updateFunding({ index: 0 });
    const quiet = console.error;
    console.error = () => {};
    expect(await keeper.submit("updateFunding", [instruction])).toBe(false);
    console.error = quiet;
    expect(keeper.status.report(0, 30, []).jobs.updateFunding).toMatchObject({ failed: 1 });
    expect(keeper.status.report(0, 30, []).jobs.updateFunding.lastError).toContain("28706");
  });
});
