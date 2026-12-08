import type { PrivyIdentity } from "@/components/privy-identity-context";
import type { SigningWallet } from "./use-v2";

/**
 * The wallet that signs v2 transactions: the selected wallet, as soon as Privy has signed the
 * user in or a browser wallet is connected. v2 sends every transaction itself and trusts no
 * server, so it does not wait for the app's server session (that session only gates the v1
 * relayer, and production has no D1 binding to store it).
 */
export function v2Signer(owner: string | null, identity: Pick<PrivyIdentity, "directWallet" | "privyAuthenticated" | "signWith">): SigningWallet {
  if (!owner || !(identity.directWallet || identity.privyAuthenticated)) {
    return { address: null, signTransaction: async () => { throw new Error("No wallet selected"); } };
  }
  return { address: owner, signTransaction: (bytes, chain) => identity.signWith(owner, bytes, chain) };
}
