import deployment from "@/config/equinox-deployment.json";

/** A live V3 market (deployment manifest `markets`): TSLA-PERP priced by Pyth,
 * pre-IPO perps priced by the market-maker service's reporter from PreStocks or
 * from the Equinox Index (every issuer's token, `services/index`). */
export interface V3Market {
  symbol: string;
  name: string;
  kind: "equity" | "pre-ipo" | "launch";
  core: string;
  oracleSnapshot: string;
  lookupTable: string;
  /** Pyth; a PreStocks token; the Equinox Index for `symbol`; or a graduated Meteora launch priced from its DAMM v2 `pool` per `lot` tokens. */
  oracle: { kind: "pyth" | "prestocks" | "index" | "meteora"; symbol?: string; token?: string; mint?: string; pool?: string; lot?: number; feedId: number };
}

export const V3_MARKETS = (deployment as unknown as { markets: V3Market[] }).markets;
export const PRIMARY_MARKET = V3_MARKETS[0];
export const v3MarketFor = (symbol: string): V3Market => V3_MARKETS.find((market) => market.symbol === symbol) ?? PRIMARY_MARKET;
/** Priced by our reporter (PreStocks, or a Meteora pool): no Pyth feed exists for them. */
export const isReporterPriced = (market: V3Market) => market.oracle.kind !== "pyth";
/** Where the price comes from, as shown to traders. */
export const priceSourceLabel = (market: V3Market): string =>
  ({ pyth: "Pyth price", prestocks: "PreStocks price", index: "Equinox Index", meteora: "Meteora pool price" })[market.oracle.kind];
/** The Equinox Index service (`services/index`): per-issuer prices behind index-priced markets. */
export const INDEX_SERVICE_URL = (process.env.NEXT_PUBLIC_EQUINOX_INDEX_URL ?? "").replace(/\/+$/, "");
/** The index dashboard for an index-priced market, or null. */
export const indexDashboardUrl = (market: V3Market, base = INDEX_SERVICE_URL): string | null =>
  market.oracle.kind === "index" && market.oracle.symbol && base ? `${base}/index?symbol=${encodeURIComponent(market.oracle.symbol)}` : null;
/** The market-maker service: live transactions, and candles for reporter-priced markets. */
export const MM_SERVICE_URL = (process.env.NEXT_PUBLIC_MM_STATUS_URL ?? "").replace(/\/v1\/mm\/status$/, "");

/** Self-hosted logos (the issuers' own CDNs redirect and rate-limit). */
const LOGOS: Record<string, string> = {
  TSLA: "/logos/tesla.svg",
  OPENAI: "/logos/openai.png",
  SPACEX: "/logos/spacex.png",
  ANTHROPIC: "/logos/anthropic.png",
};
/** Base asset of a perp: "ANTHROPIC-PERP" → "ANTHROPIC". */
export const marketBase = (symbol: string) => symbol.replace(/-PERP$/, "");
/** Every perp settles in USDC: "ANTHROPIC-PERP" → "ANTHROPIC/USDC". */
export const marketPair = (symbol: string) => `${marketBase(symbol)}/USDC`;
export const marketLogo = (symbol: string): string | null => LOGOS[marketBase(symbol)] ?? null;
