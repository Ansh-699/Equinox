import assert from "node:assert/strict";
import test from "node:test";
import { fetchPrices, planFromEnv } from "../src/coingecko.ts";

const ok = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
const recorder = (responses: (() => Response)[]) => {
  const calls: { url: string; headers: Record<string, string> }[] = [];
  const fetch = async (url: string | URL | Request, init?: RequestInit) => {
    calls.push({ url: String(url), headers: { ...(init?.headers as Record<string, string>) } });
    const next = responses.shift();
    if (!next) throw new Error("no more responses");
    return next();
  };
  return { calls, fetch: fetch as typeof globalThis.fetch };
};
const noSleep = async () => {};

test("each plan uses its own base URL and key header, in one batched call", async () => {
  const cases = [
    { env: {}, base: "https://api.coingecko.com/api/v3/", header: undefined },
    { env: { COINGECKO_API_KEY: "CG-demo" }, base: "https://api.coingecko.com/api/v3/", header: "x-cg-demo-api-key" },
    { env: { COINGECKO_API_KEY: "CG-pro", COINGECKO_PLAN: "pro" }, base: "https://pro-api.coingecko.com/api/v3/", header: "x-cg-pro-api-key" },
  ];
  for (const { env, base, header } of cases) {
    const { calls, fetch } = recorder([() => ok({ a: { usd: 1 } })]);
    const quotes = await fetchPrices(["a", "b"], { ...planFromEnv(env), fetch, sleep: noSleep });
    assert.deepEqual(quotes, { a: { usd: 1 } });
    assert.equal(calls.length, 1);
    assert.ok(calls[0].url.startsWith(`${base}simple/price?`), calls[0].url);
    const url = new URL(calls[0].url);
    assert.equal(url.searchParams.get("ids"), "a,b");
    assert.equal(url.searchParams.get("vs_currencies"), "usd");
    assert.equal(url.searchParams.get("include_24hr_vol"), "true");
    assert.equal(url.searchParams.get("include_last_updated_at"), "true");
    const keyHeaders = Object.keys(calls[0].headers).filter((h) => h.startsWith("x-cg-"));
    assert.deepEqual(keyHeaders, header ? [header] : []);
    if (header) assert.equal(calls[0].headers[header], (env as Record<string, string>).COINGECKO_API_KEY);
    assert.ok(!calls[0].url.includes("CG-"), "the key never goes in the URL");
  }
});

test("a pro plan without a key is a configuration error", () => {
  assert.throws(() => planFromEnv({ COINGECKO_PLAN: "pro" }), /COINGECKO_API_KEY/);
  assert.throws(() => planFromEnv({ COINGECKO_PLAN: "gold", COINGECKO_API_KEY: "x" }), /COINGECKO_PLAN/);
});

test("429 and 5xx are retried with backoff, honouring Retry-After", async () => {
  const waits: number[] = [];
  const { calls, fetch } = recorder([
    () => new Response("slow down", { status: 429, headers: { "retry-after": "7" } }),
    () => new Response("oops", { status: 503 }),
    () => ok({ a: { usd: 2 } }),
  ]);
  const quotes = await fetchPrices(["a"], { ...planFromEnv({}), fetch, sleep: async (ms: number) => { waits.push(ms); } });
  assert.deepEqual(quotes, { a: { usd: 2 } });
  assert.equal(calls.length, 3);
  assert.deepEqual(waits, [7_000, 2_000]);
});

test("errors never carry the key, and a refused key is not retried", async () => {
  const { calls, fetch } = recorder([1, 2, 3, 4].map(() => () => new Response("bad key CG-secret", { status: 401 })));
  await assert.rejects(fetchPrices(["a"], { ...planFromEnv({ COINGECKO_API_KEY: "CG-secret" }), fetch, sleep: noSleep }), (error: Error) => {
    assert.match(error.message, /401/);
    assert.ok(!error.message.includes("CG-secret"), error.message);
    return true;
  });
  assert.equal(calls.length, 1);
});
