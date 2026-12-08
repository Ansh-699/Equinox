import { describe, expect, it, vi } from "vitest";
import { v2Signer } from "./signer";

const W = "BVX6PY3KWr9W3tdfjFbagugwt5gpSZVTJeWK3zvLsWGg";

describe("v2 signer", () => {
  it("signs with the selected wallet once Privy has signed the user in, without the app session", async () => {
    const signWith = vi.fn(async () => Uint8Array.of(9));
    const signer = v2Signer(W, { directWallet: false, privyAuthenticated: true, signWith });
    expect(signer.address).toBe(W);
    expect(await signer.signTransaction(Uint8Array.of(1), "solana:devnet")).toEqual(Uint8Array.of(9));
    expect(signWith).toHaveBeenCalledWith(W, Uint8Array.of(1), "solana:devnet");
  });
  it("signs with a connected browser wallet", () => {
    expect(v2Signer(W, { directWallet: true, privyAuthenticated: false, signWith: vi.fn() }).address).toBe(W);
  });
  it("has no address before sign-in or without a selected wallet", async () => {
    const signWith = vi.fn();
    const out = v2Signer(W, { directWallet: false, privyAuthenticated: false, signWith });
    expect(out.address).toBeNull();
    await expect(out.signTransaction(Uint8Array.of(1), "solana:devnet")).rejects.toThrow("No wallet selected");
    expect(v2Signer(null, { directWallet: true, privyAuthenticated: true, signWith }).address).toBeNull();
    expect(signWith).not.toHaveBeenCalled();
  });
});
