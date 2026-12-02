// The Equinox Index: one price per company from every issuer's token.
// Pure functions over a CoinGecko /simple/price response; no I/O here.

import { blend, conversionWeight, type Schedule } from "./conversion.ts";

export type Quote = { usd?: number; usd_24h_vol?: number; last_updated_at?: number };
export type Quotes = Record<string, Quote>;
export type Issuer = { id: string; issuer: string; unit: number; unitUnverified?: string };
export type Basket = { label: string; weightCap: number; quorum: number; maxAgeS: number; issuers: Issuer[] };
export type Company = { symbol: string; name: string; index: string; baskets: Record<string, Basket>; conversion?: Schedule; notes?: string[] };

export type IssuerRow = {
  id: string; issuer: string;
  /** CoinGecko's USD price for the token, before the unit. */
  raw: number | null;
  /** Per share: raw x unit. */
  price: number | null;
  volume: number; ageS: number | null;
  /** Share of the weighted median, after the cap (0 when unused). */
  weight: number;
  used: boolean; reason?: string; flag?: string;
};
export type BasketIndex = {
  label: string; price: number | null;
  /** Dispersion: half the range of the issuers used. */
  spread: number;
  /** What can be posted on chain: the spread, clamped to 0.9% of the price (the program refuses above 1%). */
  confidence: number;
  /** The oldest last_updated_at among the issuers used. */
  asOf: number | null;
  degraded: boolean; reasons: string[]; issuers: IssuerRow[];
};

/** Above 1% the program refuses the price (programs/equinox/src/oracle_snapshot.rs). */
export const MAX_CONFIDENCE = 0.009;
/** Outliers: further from the median than OUTLIER_K robust deviations, and than OUTLIER_FLOOR of the price. */
const OUTLIER_K = 3;
const OUTLIER_FLOOR = 0.01;
/** Scales a median absolute deviation to a standard deviation for normal data. */
const MAD_SCALE = 1.4826;

const median = (values: number[]) => {
  const sorted = [...values].sort((a, b) => a - b);
  const mid = sorted.length >> 1;
  return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
};

/** Normalised weights with none above `cap`; the excess goes to the others pro rata (equal if the cap cannot hold). */
export function capWeights(raw: number[], cap: number): number[] {
  const n = raw.length;
  const total = raw.reduce((a, b) => a + b, 0);
  let w = total > 0 ? raw.map((x) => x / total) : raw.map(() => 1 / n);
  if (cap * n < 1) return raw.map(() => 1 / n);
  for (let round = 0; round < n; round++) {
    const excess = w.reduce((sum, x) => sum + Math.max(0, x - cap), 0);
    if (excess <= 1e-12) break;
    w = w.map((x) => Math.min(x, cap));
    const room = w.map((x) => (x < cap ? x : 0));
    const roomTotal = room.reduce((a, b) => a + b, 0);
    const open = room.filter((x, i) => w[i] < cap).length;
    w = w.map((x, i) => (x < cap ? x + excess * (roomTotal > 0 ? room[i] / roomTotal : 1 / open) : x));
  }
  return w;
}

/** The price at which the cumulative weight reaches one half (midpoint on an exact tie). */
export function weightedMedian(points: { price: number; weight: number }[]): number {
  const sorted = [...points].sort((a, b) => a.price - b.price);
  let cumulative = 0;
  for (let i = 0; i < sorted.length; i++) {
    cumulative += sorted[i].weight;
    if (Math.abs(cumulative - 0.5) < 1e-12 && i + 1 < sorted.length) return (sorted[i].price + sorted[i + 1].price) / 2;
    if (cumulative > 0.5) return sorted[i].price;
  }
  return sorted[sorted.length - 1].price;
}

export function computeBasket(basket: Basket, quotes: Quotes, nowS: number): BasketIndex {
  const rows: IssuerRow[] = basket.issuers.map(({ id, issuer, unit, unitUnverified }) => {
    const quote = quotes[id];
    const raw = typeof quote?.usd === "number" && Number.isFinite(quote.usd) && quote.usd > 0 ? quote.usd : null;
    const ageS = typeof quote?.last_updated_at === "number" ? nowS - quote.last_updated_at : null;
    const row: IssuerRow = { id, issuer, raw, price: raw == null ? null : raw * unit, volume: Math.max(0, quote?.usd_24h_vol ?? 0), ageS, weight: 0, used: false, flag: unitUnverified };
    if (!quote) row.reason = "missing";
    else if (raw == null) row.reason = "no price";
    else if (ageS == null || ageS > basket.maxAgeS) row.reason = `stale (${ageS ?? "?"}s > ${basket.maxAgeS}s)`;
    else row.used = true;
    return row;
  });

  let used = rows.filter((r) => r.used);
  if (used.length >= 3) {
    const m = median(used.map((r) => r.price!));
    const band = Math.max(OUTLIER_K * MAD_SCALE * median(used.map((r) => Math.abs(r.price! - m))), OUTLIER_FLOOR * m);
    for (const r of used) {
      if (Math.abs(r.price! - m) > band) {
        r.used = false;
        r.reason = `outlier (${(((r.price! / m) - 1) * 100).toFixed(1)}% from the median)`;
      }
    }
    used = used.filter((r) => r.used);
  }

  const reasons: string[] = [];
  if (used.length < basket.quorum) reasons.push(`quorum: ${used.length} of ${basket.quorum} issuers`);
  if (!used.length) return { label: basket.label, price: null, spread: 0, confidence: 0, asOf: null, degraded: true, reasons, issuers: rows };

  const weights = capWeights(used.map((r) => r.volume), basket.weightCap);
  used.forEach((r, i) => { r.weight = weights[i]; });
  const price = weightedMedian(used.map((r) => ({ price: r.price!, weight: r.weight })));
  const prices = used.map((r) => r.price!);
  const spread = (Math.max(...prices) - Math.min(...prices)) / 2;
  return {
    label: basket.label, price, spread, confidence: Math.min(spread, price * MAX_CONFIDENCE),
    asOf: Math.min(...used.map((r) => nowS - r.ageS!)),
    degraded: reasons.length > 0, reasons, issuers: rows,
  };
}

export type CompanyIndex = {
  symbol: string; name: string; source: string;
  price: number | null; spread: number; spreadPct: number | null; confidence: number;
  asOf: number | null; degraded: boolean; reasons: string[];
  baskets: Record<string, BasketIndex>;
  /** Weight of the `to` basket in a scheduled conversion. */
  conversion: { from: string; to: string; start: string; end: string; weight: number } | null;
  /** Locked basket over listed, percent (negative: the locked claim trades at a discount). */
  lockedDiscountPct: number | null;
  notes: string[];
};

export function computeCompany(company: Company, quotes: Quotes, nowS: number): CompanyIndex {
  const baskets = Object.fromEntries(Object.entries(company.baskets).map(([name, basket]) => [name, computeBasket(basket, quotes, nowS)]));
  let headline: Omit<BasketIndex, "label" | "issuers">;
  let conversion: CompanyIndex["conversion"] = null;
  if (company.index === "conversion") {
    if (!company.conversion) throw new Error(`${company.symbol}: index "conversion" needs a conversion schedule`);
    const weight = conversionWeight(company.conversion, nowS);
    conversion = { ...company.conversion, weight };
    headline = blend(baskets[company.conversion.from], baskets[company.conversion.to], weight);
  } else {
    headline = baskets[company.index];
    if (!headline) throw new Error(`${company.symbol}: no basket named ${company.index}`);
  }
  const { listed, locked } = baskets;
  return {
    symbol: company.symbol, name: company.name, source: company.index,
    price: headline.price, spread: headline.spread,
    spreadPct: headline.price ? (headline.spread / headline.price) * 100 : null,
    confidence: headline.confidence, asOf: headline.asOf, degraded: headline.degraded, reasons: headline.reasons,
    baskets, conversion,
    lockedDiscountPct: listed?.price && locked?.price ? (locked.price / listed.price - 1) * 100 : null,
    notes: company.notes ?? [],
  };
}
