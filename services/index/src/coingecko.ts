// CoinGecko /simple/price client: one batched call for every issuer token.
// Plans (docs.coingecko.com, Dec 2026):
//   public  https://api.coingecko.com/api/v3/      no key, ~5 calls/min per IP
//   demo    https://api.coingecko.com/api/v3/      header x-cg-demo-api-key, 10k calls/month
//   pro     https://pro-api.coingecko.com/api/v3/  header x-cg-pro-api-key
// The key only ever travels in its header; it is never logged or put in a URL.

import type { Quotes } from "./index.ts";

export type Plan = { plan: "public" | "demo" | "pro"; base: string; headers: Record<string, string> };
export type FetchOptions = Plan & { fetch?: typeof globalThis.fetch; sleep?: (ms: number) => Promise<void>; retries?: number };

const PUBLIC_BASE = "https://api.coingecko.com/api/v3/";
const PRO_BASE = "https://pro-api.coingecko.com/api/v3/";

/** COINGECKO_API_KEY alone means a demo key; COINGECKO_PLAN=pro switches to the paid API. */
export function planFromEnv(env: Record<string, string | undefined>): Plan {
  const key = env.COINGECKO_API_KEY?.trim();
  const plan = env.COINGECKO_PLAN?.trim() || (key ? "demo" : "public");
  if (plan === "public") return { plan, base: PUBLIC_BASE, headers: {} };
  if (plan !== "demo" && plan !== "pro") throw new Error(`COINGECKO_PLAN must be public, demo or pro, not ${plan}`);
  if (!key) throw new Error(`COINGECKO_PLAN=${plan} needs COINGECKO_API_KEY`);
  return plan === "demo"
    ? { plan, base: PUBLIC_BASE, headers: { "x-cg-demo-api-key": key } }
    : { plan, base: PRO_BASE, headers: { "x-cg-pro-api-key": key } };
}

/** Seconds between polls that keep each plan inside its quota (demo: 8,640 calls in 30 days). */
export const DEFAULT_POLL_S = { public: 60, demo: 300, pro: 30 } as const;

/** USD price, 24 h volume and last-updated time for `ids`, retrying 429, 5xx and network errors. */
export async function fetchPrices(ids: string[], options: FetchOptions): Promise<Quotes> {
  const { fetch = globalThis.fetch, sleep = (ms) => new Promise((r) => setTimeout(r, ms)), retries = 3 } = options;
  const url = new URL("simple/price", options.base);
  url.search = new URLSearchParams({ ids: ids.join(","), vs_currencies: "usd", include_24hr_vol: "true", include_last_updated_at: "true" }).toString();
  for (let attempt = 0; ; attempt++) {
    let failure: string;
    let wait = 1_000 * 2 ** attempt;
    try {
      const response = await fetch(url, { headers: { accept: "application/json", ...options.headers }, signal: AbortSignal.timeout(15_000) });
      if (response.ok) return (await response.json()) as Quotes;
      failure = `HTTP ${response.status}`;
      if (response.status !== 429 && response.status < 500) throw new Error(`CoinGecko simple/price: ${failure}`);
      const after = Number(response.headers.get("retry-after"));
      if (after > 0) wait = after * 1_000;
    } catch (error) {
      if (error instanceof Error && error.message.startsWith("CoinGecko")) throw error;
      failure = error instanceof Error ? error.name : "network error";
    }
    if (attempt >= retries) throw new Error(`CoinGecko simple/price: ${failure} after ${attempt + 1} attempts`);
    await sleep(wait);
  }
}
