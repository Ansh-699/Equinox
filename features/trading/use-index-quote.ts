"use client";

import { useEffect, useState } from "react";
import { INDEX_SERVICE_URL, type V3Market } from "@/lib/v3-markets";

/** What the market bar shows for an index-priced market. */
export interface IndexQuote { spreadPct: number | null; ageS: number | null; degraded: boolean }

/** The fields of `GET /v1/index/:symbol` the terminal uses; null when the body is not an index. */
export function parseIndexQuote(body: unknown): IndexQuote | null {
  if (!body || typeof body !== "object") return null;
  const b = body as Record<string, unknown>;
  if (typeof b.degraded !== "boolean") return null;
  const number = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : null);
  return { spreadPct: number(b.spreadPct), ageS: number(b.ageS), degraded: b.degraded };
}

/** Polls the index service every 30 s for an index-priced market. */
export function useIndexQuote(market: V3Market | undefined): IndexQuote | null {
  // Keyed by symbol, so switching markets never shows the previous market's quote.
  const [state, setState] = useState<{ symbol: string; quote: IndexQuote | null } | null>(null);
  const symbol = market?.oracle.kind === "index" ? market.oracle.symbol : undefined;
  useEffect(() => {
    if (!symbol || !INDEX_SERVICE_URL) return;
    let alive = true;
    const load = () => fetch(`${INDEX_SERVICE_URL}/v1/index/${encodeURIComponent(symbol)}`, { cache: "no-store" })
      .then((r) => (r.ok ? r.json() : null))
      .then((body) => { if (alive) setState({ symbol, quote: parseIndexQuote(body) }); })
      .catch(() => { if (alive) setState({ symbol, quote: null }); });
    void load();
    const timer = setInterval(load, 30_000);
    return () => { alive = false; clearInterval(timer); };
  }, [symbol]);
  return state && state.symbol === symbol ? state.quote : null;
}
