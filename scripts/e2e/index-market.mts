// Live check: the Equinox Index against the prices Equinox trades on.
// Reads every company from the index service and every market's oracle
// snapshot straight from Solana, then checks index-priced markets (SPACEX-PERP)
// sit within MAX_DIFF_PCT of their index with a fresh on-chain price. Other
// markets are reported beside their index (their own source prices them).
//   node scripts/e2e/index-market.mts
//   INDEX_URL=http://127.0.0.1:8787 node scripts/e2e/index-market.mts
//   TRADE=1 node scripts/e2e/index-market.mts    # then a SPACEX-PERP market order on the live site (fresh wallet, devnet)
import fs from "node:fs";
import { readSnapshot } from "../../services/index/src/onchain.ts";

const INDEX_URL = (process.env.INDEX_URL ?? "https://api.ansht.in").replace(/\/+$/, "");
const RPC = process.env.SOLANA_RPC_URL ?? "https://api.devnet.solana.com";
const MAX_DIFF_PCT = Number(process.env.MAX_DIFF_PCT ?? 1);
const MAX_ONCHAIN_AGE_S = Number(process.env.MAX_ONCHAIN_AGE_S ?? 30);
const SYMBOL = process.env.SYMBOL ?? "SPACEX-PERP";

type Market = { symbol: string; oracleSnapshot: string; oracle: { kind: string; symbol?: string } };
const markets: Market[] = JSON.parse(fs.readFileSync(new URL("../../config/equinox-deployment.json", import.meta.url), "utf8")).markets;
const index = await (await fetch(`${INDEX_URL}/v1/index`, { signal: AbortSignal.timeout(15_000) })).json() as { companies: { symbol: string; price: number | null; spreadPct: number | null; ageS: number | null; degraded: boolean; reasons: string[] }[]; attribution: { text: string } };

const failures: string[] = [];
const now = Date.now() / 1000;
for (const market of markets) {
  const company = index.companies.find((c) => c.symbol === market.symbol);
  if (!company) { console.log(`${market.symbol}: no index basket`); continue; }
  const snap = await readSnapshot(RPC, market.oracleSnapshot);
  const diff = snap && company.price ? (snap.price / company.price - 1) * 100 : null;
  const age = snap ? Math.round(now - snap.publishedAt) : null;
  const priced = market.oracle.kind === "index";
  console.log(`${market.symbol.padEnd(15)} index ${company.price?.toFixed(2) ?? "-"} ±${company.spreadPct?.toFixed(2) ?? "-"}% (${company.ageS ?? "-"} s old${company.degraded ? `, DEGRADED: ${company.reasons.join("; ")}` : ""}) | on chain ${snap?.price.toFixed(2) ?? "-"} (${age ?? "-"} s old) | diff ${diff?.toFixed(2) ?? "-"}%${priced ? " | priced by the index" : ""}`);
  if (!priced) continue;
  if (company.degraded) failures.push(`${market.symbol}: index degraded`);
  if (diff == null || Math.abs(diff) > MAX_DIFF_PCT) failures.push(`${market.symbol}: on-chain price ${diff?.toFixed(2) ?? "missing"}% from the index (max ${MAX_DIFF_PCT}%)`);
  if (age == null || age > MAX_ONCHAIN_AGE_S) failures.push(`${market.symbol}: on-chain price ${age ?? "?"} s old (max ${MAX_ONCHAIN_AGE_S} s)`);
}
console.log(index.attribution.text);
if (failures.length) {
  console.error(`FAIL index-market\n${failures.map((f) => `- ${f}`).join("\n")}`);
  process.exit(1);
}
console.log("PASS index-market prices");

if (process.env.TRADE === "1") {
  const { launch } = await import("./harness.mts");
  const { page, prompts, step, waitNotice, connect, close } = await launch();
  try {
    await connect();
    await page.getByRole("button", { name: /Change market/ }).click();
    await page.getByRole("option").filter({ hasText: SYMBOL.replace("-PERP", "/USDC") }).getByRole("button").click();
    await page.getByText(/Rollup session: live on MagicBlock/).waitFor({ timeout: 30_000 });
    await page.getByText("Equinox Index").first().waitFor({ timeout: 10_000 });
    step(`market: ${await page.getByRole("button", { name: /Change market/ }).innerText()}`);
    await page.getByRole("button", { name: "Start trading", exact: true }).click();
    await waitNotice(/Deposited \d+ USDC/);
    await page.waitForFunction(() => /Available\s*\$[1-9]/.test(document.querySelector("section.lifecycle-panel")?.textContent ?? ""), null, { timeout: 30_000 });
    await page.getByRole("button", { name: "Market", exact: true }).click();
    await page.locator("#order-amount").fill("300");
    await page.locator("#order-lev").fill("5");
    await page.locator('section[aria-label="Place order"] button.w-full').last().click();
    await waitNotice(/Order accepted by the MagicBlock rollup/, 30_000);
    await page.getByRole("tab", { name: "Positions" }).click().catch(() => undefined);
    const position = page.locator("#activity-panel article").filter({ hasText: /Long|Short/ }).first();
    await position.waitFor({ timeout: 20_000 });
    step(`position card: ${(await position.innerText()).replace(/\s+/g, " ")}`);
    step(`wallet prompts: ${prompts.join(", ")}`);
    console.log(`PASS index-market trade ${SYMBOL}`);
  } finally {
    await page.screenshot({ path: "test-results/e2e-index-market.png" }).catch(() => undefined);
    await close();
  }
}
