// Equinox Index service: polls CoinGecko, serves the index per company, its
// history and a dashboard. Zero runtime dependencies (Node 24, type stripping).
//
//   GET /v1/index                     every company, summary
//   GET /v1/index/:symbol             one company (SPACEX or SPACEX-PERP); ?inject=<coingecko-id>:<factor> replays a bad print
//   GET /v1/index/:symbol/history     ring buffer of past values
//   GET /healthz                      200 while CoinGecko answers, else 503
//   GET / or /index                   dashboard (public/index.html); /index lets it share a host behind a path proxy

import { readFileSync } from "node:fs";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { DEFAULT_POLL_S, fetchPrices, planFromEnv } from "./coingecko.ts";
import { computeCompany, type Company, type Quotes } from "./index.ts";
import { readSnapshot, type Snapshot } from "./onchain.ts";

export const ATTRIBUTION = { text: "Data by CoinGecko API", url: "https://www.coingecko.com/en/api" };

export type State = {
  companies: Record<string, Company>;
  /** Symbol (e.g. SPACEX-PERP) to its oracle snapshot address. */
  snapshots: Record<string, string>;
  quotes: Quotes;
  fetchedAt: number | null;
  lastError: string | null;
  onchain: Record<string, Snapshot | null>;
  history: Record<string, HistoryPoint[]>;
  historySize: number;
  pollS: number;
};
export type HistoryPoint = { t: number; price: number | null; spread: number; asOf: number | null; degraded: boolean; onchain: number | null };

const nowS = () => Math.floor(Date.now() / 1000);

export function findCompany(state: State, symbol: string): [string, Company] | undefined {
  const wanted = symbol.toUpperCase();
  return Object.entries(state.companies).find(([key, company]) => key === wanted || company.symbol === wanted);
}

/** The index as of `now`, with the chain's price beside it. `inject` multiplies one token's price (replay only). */
export function view(state: State, key: string, now: number, inject?: { id: string; factor: number }) {
  const company = state.companies[key];
  let quotes = state.quotes;
  if (inject && quotes[inject.id]?.usd != null) quotes = { ...quotes, [inject.id]: { ...quotes[inject.id], usd: quotes[inject.id].usd! * inject.factor } };
  const index = computeCompany(company, quotes, now);
  const snap = state.onchain[company.symbol];
  return {
    ...index,
    key,
    ageS: index.asOf == null ? null : now - index.asOf,
    onchain: snap ? { price: snap.price, confidence: snap.confidence, publishedAt: snap.publishedAt, ageS: now - snap.publishedAt, diffPct: index.price ? (snap.price / index.price - 1) * 100 : null } : null,
    injected: inject ?? null,
    fetchedAt: state.fetchedAt,
    lastError: state.lastError,
    attribution: ATTRIBUTION,
  };
}

function corsOrigin(origin: string | undefined, allowed: string[]): string | null {
  return origin && allowed.includes(origin) ? origin : null;
}

export function handler(state: State, options: { corsOrigins: string[]; dashboard: string }) {
  return (request: IncomingMessage, response: ServerResponse) => {
    const url = new URL(request.url ?? "/", "http://localhost");
    const origin = corsOrigin(request.headers.origin, options.corsOrigins);
    const send = (status: number, body: unknown, type = "application/json") => {
      const headers: Record<string, string> = { "content-type": type, "cache-control": "no-store", vary: "Origin" };
      if (origin) headers["access-control-allow-origin"] = origin;
      response.writeHead(status, headers);
      response.end(type === "application/json" ? JSON.stringify(body) : String(body));
    };
    if (request.method === "OPTIONS") {
      response.writeHead(204, { ...(origin ? { "access-control-allow-origin": origin, "access-control-allow-methods": "GET", "access-control-max-age": "86400" } : {}), vary: "Origin" });
      return response.end();
    }
    if (request.method !== "GET") return send(405, { error: "GET only" });
    const now = nowS();
    if (url.pathname === "/" || url.pathname === "/index" || url.pathname === "/index.html") return send(200, options.dashboard, "text/html; charset=utf-8");
    if (url.pathname === "/healthz") {
      const fresh = state.fetchedAt != null && now - state.fetchedAt <= state.pollS * 3 + 30;
      return send(fresh ? 200 : 503, { ok: fresh, fetchedAt: state.fetchedAt, lastError: state.lastError });
    }
    if (url.pathname === "/v1/index") {
      return send(200, {
        companies: Object.keys(state.companies).map((key) => {
          const { symbol, name, price, spread, spreadPct, confidence, asOf, ageS, degraded, reasons, onchain, lockedDiscountPct } = view(state, key, now);
          return { key, symbol, name, price, spread, spreadPct, confidence, asOf, ageS, degraded, reasons, onchain, lockedDiscountPct };
        }),
        fetchedAt: state.fetchedAt, lastError: state.lastError, attribution: ATTRIBUTION,
      });
    }
    const match = url.pathname.match(/^\/v1\/index\/([A-Za-z0-9-]+)(\/history)?$/);
    const found = match && findCompany(state, match[1]);
    if (!found) return send(404, { error: "unknown symbol", symbols: Object.values(state.companies).map((c) => c.symbol) });
    if (match[2]) return send(200, { symbol: found[1].symbol, points: state.history[found[0]] ?? [], attribution: ATTRIBUTION });
    const injectParam = url.searchParams.get("inject");
    let inject: { id: string; factor: number } | undefined;
    if (injectParam) {
      const [id, factor] = injectParam.split(":");
      if (!id || !(Number(factor) > 0)) return send(400, { error: "inject must be <coingecko-id>:<factor>, e.g. spacex-xstocks:1.45" });
      inject = { id, factor: Number(factor) };
    }
    return send(200, view(state, found[0], now, inject));
  };
}

/** One poll: prices for every issuer in one call, then the snapshots; history gets one point per company. */
export async function poll(state: State, fetchQuotes: (ids: string[]) => Promise<Quotes>, rpcUrl: string) {
  const ids = [...new Set(Object.values(state.companies).flatMap((c) => Object.values(c.baskets).flatMap((b) => b.issuers.map((i) => i.id))))];
  try {
    state.quotes = await fetchQuotes(ids);
    state.fetchedAt = nowS();
    state.lastError = null;
  } catch (error) {
    state.lastError = error instanceof Error ? error.message : String(error);
  }
  await Promise.all(Object.entries(state.snapshots).map(async ([symbol, address]) => {
    state.onchain[symbol] = await readSnapshot(rpcUrl, address).catch(() => state.onchain[symbol] ?? null);
  }));
  const now = nowS();
  for (const key of Object.keys(state.companies)) {
    const v = view(state, key, now);
    const points = (state.history[key] ??= []);
    points.push({ t: now, price: v.price, spread: v.spread, asOf: v.asOf, degraded: v.degraded, onchain: v.onchain?.price ?? null });
    if (points.length > state.historySize) points.splice(0, points.length - state.historySize);
  }
}

async function main() {
  const env = process.env;
  const plan = planFromEnv(env);
  const pollS = Number(env.INDEX_POLL_S) || DEFAULT_POLL_S[plan.plan];
  const companies = JSON.parse(readFileSync(new URL("../baskets.json", import.meta.url), "utf8")) as Record<string, Company>;
  const deployment = JSON.parse(readFileSync(env.EQUINOX_DEPLOYMENT ?? new URL("../../../config/equinox-deployment.json", import.meta.url), "utf8"));
  const snapshots = Object.fromEntries((deployment.markets ?? []).map((m: { symbol: string; oracleSnapshot: string }) => [m.symbol, m.oracleSnapshot]));
  const state: State = { companies, snapshots, quotes: {}, fetchedAt: null, lastError: null, onchain: {}, history: {}, historySize: Number(env.INDEX_HISTORY) || 2_880, pollS };
  const rpcUrl = env.SOLANA_RPC_URL ?? "https://api.devnet.solana.com";
  const corsOrigins = (env.INDEX_CORS_ORIGINS ?? "https://equinox.ansht.workers.dev,http://localhost:3000,http://127.0.0.1:3000").split(",").map((o) => o.trim()).filter(Boolean);
  const dashboard = readFileSync(new URL("../public/index.html", import.meta.url), "utf8");
  const fetchQuotes = (ids: string[]) => fetchPrices(ids, plan);
  const host = env.HOST ?? "127.0.0.1";
  const port = Number(env.PORT ?? 8787);
  createServer(handler(state, { corsOrigins, dashboard })).listen(port, host, () => console.log(`equinox-index on http://${host}:${port} (CoinGecko ${plan.plan} plan, every ${pollS}s)`));
  for (;;) {
    await poll(state, fetchQuotes, rpcUrl);
    if (state.lastError) console.error(`poll: ${state.lastError}`);
    await new Promise((r) => setTimeout(r, pollS * 1000));
  }
}

if (import.meta.main) await main();
