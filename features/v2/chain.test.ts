import { afterEach, describe, expect, it, vi } from "vitest";
import { execute } from "./chain";

afterEach(() => vi.useRealTimers());

describe("execute", () => {
  it("sends the same signed transaction again while the cluster has not seen it", async () => {
    vi.useFakeTimers();
    const sent: string[] = [];
    let polls = 0;
    const rpc = {
      getLatestBlockhash: () => ({ send: async () => ({ value: { blockhash: "11111111111111111111111111111111", lastValidBlockHeight: 1n } }) }),
      sendTransaction: (wire: string) => ({ send: async () => { sent.push(wire); return "signature"; } }),
      // Unseen for the first 30 polls (3 s), then confirmed.
      getSignatureStatuses: () => ({ send: async () => ({ value: [(polls += 1) > 30 ? { err: null, confirmationStatus: "confirmed" } : null] }) }),
    };
    const wallet = { address: "BVX6PY3KWr9W3tdfjFbagugwt5gpSZVTJeWK3zvLsWGg", signTransaction: async (bytes: Uint8Array) => bytes };
    const done = execute(rpc as never, wallet, []);
    await vi.advanceTimersByTimeAsync(4_000);
    await expect(done).resolves.toMatchObject({ signature: "signature" });
    expect(sent).toHaveLength(2);
    expect(sent[1]).toBe(sent[0]);
  });
});
