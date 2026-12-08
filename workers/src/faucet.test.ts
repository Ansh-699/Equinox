import { expect, test } from "vitest";
import { associatedTokenAddress, confirmFaucetTransfer, FAUCET_LAMPORTS, FAUCET_TOKENS, faucetInstructions } from "./faucet";
import { SolanaL1Transport } from "./chain-transports";

const keeper = "AmHAkHvKo8K7UFs9g7Vkk5ZZerA3K7qx5VMj8rG5ixm8";
const wallet = "8FfLriMAyH5MCxP9UmUJ5Qh5i8xiq97AHv1h3tzjmuCi";
const mint = "GLgZYwSXmDTktcX9Hpizak7AjPJjd5QdwrRDkYc5oRtC";

test("derives the canonical associated token account", async () => {
  // Pinned from @solana/spl-token getAssociatedTokenAddressSync(mint, wallet).
  expect(await associatedTokenAddress(wallet, mint)).toBe("4oSZ4o5joP2PRFGtAM1yyBCtaRkPh9GX8kC6hoUv4Ztr");
});

test("creates the token account idempotently, mints collateral and tops up SOL only when asked", async () => {
  const withSol = await faucetInstructions(keeper, wallet, mint, true);
  expect(withSol.map((ix) => ix.programAddress)).toEqual(["ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL", "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", "11111111111111111111111111111111"]);
  expect(withSol[0].data).toEqual(Uint8Array.of(1));
  expect(new DataView(withSol[1].data!.buffer).getBigUint64(1, true)).toBe(FAUCET_TOKENS);
  expect(new DataView(withSol[2].data!.buffer).getBigUint64(4, true)).toBe(FAUCET_LAMPORTS);
  expect(await faucetInstructions(keeper, wallet, mint, false)).toHaveLength(2);
});

test("wallet-signed faucet claims: accepts a fresh signature over the exact message and rejects tampering or staleness", async () => {
    const { faucetClaimMessage, verifyFaucetSignature } = await import("./faucet");
    const { getBase58Decoder } = await import("@solana/kit");
    const pair = await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"]) as CryptoKeyPair;
    const wallet = getBase58Decoder().decode(new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey) as ArrayBuffer));
    const message = faucetClaimMessage(wallet, 1_000);
    const signature = btoa(String.fromCharCode(...new Uint8Array(await crypto.subtle.sign("Ed25519", pair.privateKey, new TextEncoder().encode(message)))));
    expect(await verifyFaucetSignature(wallet, message, signature, 1_100)).toBe(true);
    expect(await verifyFaucetSignature(wallet, message, signature, 2_000)).toBe(false); // stale
    expect(await verifyFaucetSignature(wallet, message.replace("1000", "1001"), signature, 1_100)).toBe(false); // tampered
});

/** An RPC whose answers a test scripts, with a clock that only moves when the code sleeps. */
function fakeRpc(status: (sends: number) => unknown, blockHeight = 10) {
  const calls: string[] = [];
  let clock = 0;
  const rpc = new SolanaL1Transport("https://rpc.test", (async (_url: string, init: RequestInit) => {
    const { method } = JSON.parse(String(init.body)) as { method: string };
    calls.push(method);
    const sends = calls.filter((m) => m === "sendTransaction").length;
    const result = method === "getSignatureStatuses" ? { context: { slot: 1 }, value: [status(sends)] } : method === "getBlockHeight" ? blockHeight : "signature";
    return new Response(JSON.stringify({ jsonrpc: "2.0", id: 1, result }));
  }) as unknown as typeof fetch);
  const timing = { now: () => clock, sleep: async (ms: number) => { clock += ms; } };
  return { rpc, calls, timing, elapsed: () => clock };
}
const confirmed = { slot: 1, confirmations: 1, err: null, confirmationStatus: "confirmed" };
// The faucet makes 4 RPC calls before it starts waiting, and a Worker invocation may make 50.
const CALLS_LEFT_FOR_WAITING = 46;

test("a transfer that lands at once is confirmed with one call and no re-broadcast", async () => {
  const { rpc, calls, timing } = fakeRpc(() => confirmed);
  expect(await confirmFaucetTransfer(rpc, "tx", "sig", 100, timing)).toEqual({ status: "confirmed" });
  expect(calls).toEqual(["getSignatureStatuses"]);
});

test("a dropped transfer is sent again once and then confirmed", async () => {
  const { rpc, calls, timing } = fakeRpc((sends) => (sends > 0 ? confirmed : null));
  expect(await confirmFaucetTransfer(rpc, "tx", "sig", 100, timing)).toEqual({ status: "confirmed" });
  expect(calls.filter((m) => m === "sendTransaction")).toHaveLength(1);
  expect(calls.length).toBeLessThanOrEqual(CALLS_LEFT_FOR_WAITING);
});

test("a transfer that never lands times out inside the subrequest cap instead of throwing", async () => {
  const { rpc, calls, timing, elapsed } = fakeRpc(() => null);
  expect(await confirmFaucetTransfer(rpc, "tx", "sig", 100, timing)).toEqual({ status: "timeout" });
  expect(calls.filter((m) => m === "sendTransaction")).toHaveLength(1);
  expect(calls.length).toBe(33); // 8 polls of 2 calls, the re-broadcast, 8 more polls
  expect(calls.length).toBeLessThanOrEqual(CALLS_LEFT_FOR_WAITING);
  expect(elapsed()).toBe(20_000);
});

test("an expired blockhash ends the wait without a re-broadcast", async () => {
  const { rpc, calls, timing } = fakeRpc(() => null, 101);
  expect(await confirmFaucetTransfer(rpc, "tx", "sig", 100, timing)).toEqual({ status: "blockhash_expired" });
  expect(calls).not.toContain("sendTransaction");
});
