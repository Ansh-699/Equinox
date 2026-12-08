"use client";

/**
 * One-click trading: a session key the wallet authorises once (OpenSession on L1) to place and
 * cancel orders for the account, never to withdraw. The key is generated non-extractable and kept
 * in memory only, so a reload ends it; its address is remembered so the next session also closes
 * the orphaned one and returns its rent.
 */
import { useCallback, useState } from "react";
import { address, generateKeyPairSigner, getTransactionDecoder, getTransactionEncoder, signTransaction, type Address, type Instruction, type KeyPairSigner } from "@solana/kit";
import * as v2 from "@/clients/equinox-v2/src";
import { er, l1 } from "./chain";
import type { SigningWallet, useActions } from "./use-v2";

export const SESSION_SECONDS = 24 * 3600;
/** Stop using a session this long before it expires, so an order never lands just after. */
const MARGIN_SECONDS = 60;
const STORE = "eqv2:session:";

interface Session { owner: string; key: KeyPairSigner; pda: Address; expiresAt: number }
/** Who signs an order: the owner, or a session key acting for the owner. */
export interface Trader { signer: Address; owner: Address; authority?: Address }

const remembered = (owner: string): string | null => {
  try { return localStorage.getItem(STORE + owner); } catch { return null; }
};
const remember = (owner: string, key: string | null) => {
  try { if (key) localStorage.setItem(STORE + owner, key); else localStorage.removeItem(STORE + owner); } catch { /* best effort */ }
};

function signerWallet(key: KeyPairSigner): SigningWallet {
  return {
    address: key.address,
    signTransaction: async (bytes) => {
      const signed = await signTransaction([key.keyPair], getTransactionDecoder().decode(bytes));
      return new Uint8Array(getTransactionEncoder().encode(signed));
    },
  };
}

export function useSession(owner: string | null, now: number, actions: ReturnType<typeof useActions>) {
  const [session, setSession] = useState<Session | null>(null);
  const active = session && session.owner === owner && session.expiresAt - MARGIN_SECONDS > now ? session : null;

  const start = useCallback(async () => {
    if (!owner) return;
    const key = await generateKeyPairSigner();
    const expiresAt = Math.floor(Date.now() / 1000) + SESSION_SECONDS;
    const pda = await v2.sessionPda(address(owner), key.address);
    const ok = await actions.run("Enable one-click trading", "L1", async () => {
      const instructions: Instruction[] = [];
      const stale = remembered(owner);
      if (stale && (await l1.getAccountInfo(await v2.sessionPda(address(owner), address(stale)), { encoding: "base64" }).send()).value) {
        instructions.push(await v2.ix.closeSession({ owner: address(owner), key: address(stale) }));
      }
      instructions.push(await v2.ix.openSession({ owner: address(owner), key: key.address, expiresAt: BigInt(expiresAt), actions: v2.SESSION_PLACE | v2.SESSION_CANCEL }));
      return instructions;
    });
    if (!ok) return;
    remember(owner, key.address);
    // The rollup reads the session from L1; orders sent before it has a copy would be refused.
    for (let i = 0; i < 40; i++) {
      if ((await er.getAccountInfo(pda, { encoding: "base64" }).send()).value) break;
      await new Promise((r) => setTimeout(r, 250));
    }
    setSession({ owner, key, pda, expiresAt });
  }, [owner, actions]);

  const end = useCallback(async () => {
    if (!session) return;
    const ok = await actions.run("End one-click trading", "L1", async () => [await v2.ix.closeSession({ owner: address(session.owner), key: session.key.address })]);
    if (ok) { remember(session.owner, null); setSession(null); }
  }, [session, actions]);

  /** Run a rollup order action, signed by the session key when one is active, else by the wallet. */
  const trade = useCallback(
    (label: string, build: (who: Trader) => Promise<Instruction[]>) => {
      if (!owner) return Promise.resolve(false);
      if (!active) return actions.run(label, "Rollup", () => build({ signer: address(owner), owner: address(owner) }));
      return actions.run(label, "Rollup", () => build({ signer: active.key.address, owner: address(owner), authority: active.pda }), signerWallet(active.key));
    },
    [owner, active, actions],
  );

  return { active: active !== null, expiresAt: active?.expiresAt ?? null, start, end, trade };
}
