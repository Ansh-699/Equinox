import type { Metadata } from "next";
import { V2Terminal } from "@/features/v2/v2-terminal";

export const metadata: Metadata = { title: "Trade v2 · Equinox", description: "The Equinox v2 exchange on devnet: one vault, cross-margin accounts, and an order book matched in a MagicBlock rollup." };

export default function V2Page() {
  return <V2Terminal />;
}

// No request-time data: the page reads the chain from the browser.
export const dynamic = "force-static";
