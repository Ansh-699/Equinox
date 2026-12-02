#!/usr/bin/env node
/**
 * Read-only production health check: exits 1 and prints one line per problem.
 * Run it from cron / an uptime monitor every minute. Covers the outage modes
 * seen on devnet: signer wallets out of SOL, stale oracle snapshots, a stalled
 * market maker, and keeper commits that stopped landing.
 *
 *   MM_STATUS_URL      market-maker status (default https://api.ansht.in/v1/mm/status)
 *   SOLANA_RPC_URL     read RPC (default devnet)
 *   ALERT_WEBHOOK      optional; failures are POSTed as plain text (an ntfy topic URL works as is)
 *   ALERT_WEBHOOK_URL  optional; failures are POSTed as {"content": "..."} (Slack/Discord style)
 *   SKIP_MARKETS       comma-separated symbols to ignore (a market known to be unpriced)
 *   MIN_SOL_KEEPER / MIN_SOL_BOT / MAX_ORACLE_AGE_S (reporter markets, post every ~4 s) / MAX_PYTH_AGE_S (Pyth markets refresh every ~30 s, and on demand before orders) / MAX_TICK_AGE_S / MAX_COMMIT_AGE_S (keeper cycle every 6 h)
 *   MAX_SOURCE_AGE_S (index markets: the index's own asOf) / MAX_LANDED_AGE_S (last price post seen on chain)
 */
import fs from "node:fs";

const OFFSET_PUBLISH_TIMESTAMP = 69; // oracle snapshot layout (programs/equinox/src/oracle_snapshot.rs)

/** Pure: every failed check, as readable strings. `snapshots` maps symbol -> publish time (s) or null. */
export function evaluate({ nowMs, status, balances, snapshots }, limits) {
  const problems = [];
  if (!status?.running) return ["market maker status unreachable or not running"];
  const tickAge = (nowMs - status.lastTickAt) / 1000;
  if (!(tickAge <= limits.maxTickAgeS)) problems.push(`market maker last tick ${Math.round(tickAge)}s ago`);
  // The service's own view of what stopped landing (older builds have no `healthy`).
  if (status.healthy === false) for (const reason of status.healthReasons ?? []) problems.push(`market maker: ${reason}`);

  for (const [role, { address, sol }] of Object.entries(balances)) {
    const min = role === "keeper" ? limits.minSolKeeper : limits.minSolBot;
    if (!(sol >= min)) problems.push(`${role} wallet ${address} holds ${sol} SOL (min ${min})`);
  }

  for (const [symbol, market] of Object.entries(status.markets ?? {})) {
    if (limits.skip?.includes(symbol)) continue;
    // A Pyth market can legitimately be quiet while its session is closed; reporter markets never are.
    if (market.reporter || status.marketOpen) {
      const published = snapshots[symbol];
      const age = published == null ? Infinity : nowMs / 1000 - published;
      const max = market.reporter ? limits.maxOracleAgeS : limits.maxPythAgeS;
      if (!(age <= max)) problems.push(`${symbol} oracle snapshot ${Number.isFinite(age) ? `${Math.round(age)}s old` : "unreadable"}`);
    }
    const reporter = market.reporter;
    if (reporter?.source?.startsWith("Equinox Index")) {
      const sourceAge = reporter.sourceAsOf == null ? Infinity : nowMs / 1000 - reporter.sourceAsOf;
      if (!(sourceAge <= limits.maxSourceAgeS)) problems.push(`${symbol} price source ${Number.isFinite(sourceAge) ? `${Math.round(sourceAge)}s old` : "unreadable"}${reporter.stopped ? ` (${reporter.stopped})` : ""}`);
    }
    // Landed, not attempted: the snapshot on chain carried the post. Null right after a restart: unknown.
    if (reporter?.lastLandedAt != null && (nowMs - reporter.lastLandedAt) / 1000 > limits.maxLandedAgeS) problems.push(`${symbol} last landed price post ${Math.round((nowMs - reporter.lastLandedAt) / 1000)}s ago`);
    const lastCommit = market.keeper?.lastCommitLandedAt ?? market.keeper?.lastCommitAt; // null right after a fresh start: unknown, not failed
    if (lastCommit != null && (nowMs - lastCommit) / 1000 > limits.maxCommitAgeS) problems.push(`${symbol} last rollup commit ${Math.round((nowMs - lastCommit) / 60000)} min ago`);
  }
  return problems;
}

/** Plain text to ALERT_WEBHOOK (ntfy and similar), {"content"} JSON to ALERT_WEBHOOK_URL; a failed alert is logged, not thrown. */
export async function sendAlerts(message, env, post = fetch) {
  const sends = [];
  if (env.ALERT_WEBHOOK) sends.push(post(env.ALERT_WEBHOOK, { method: "POST", headers: { "content-type": "text/plain; charset=utf-8", title: "Equinox health check" }, body: message, signal: AbortSignal.timeout(10_000) }));
  if (env.ALERT_WEBHOOK_URL) sends.push(post(env.ALERT_WEBHOOK_URL, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ content: message }), signal: AbortSignal.timeout(10_000) }));
  for (const result of await Promise.allSettled(sends)) if (result.status === "rejected") console.error(`alert not sent: ${result.reason?.message ?? result.reason}`);
}

async function rpc(url, method, params) {
  const response = await fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }), signal: AbortSignal.timeout(15_000) });
  const body = await response.json();
  if (body.error) throw new Error(`${method}: ${body.error.message}`);
  return body.result;
}

async function main() {
  const env = process.env;
  const limits = {
    minSolKeeper: Number(env.MIN_SOL_KEEPER ?? 1), minSolBot: Number(env.MIN_SOL_BOT ?? 0.1),
    skip: (env.SKIP_MARKETS ?? "").split(",").map((x) => x.trim()).filter(Boolean),
    maxOracleAgeS: Number(env.MAX_ORACLE_AGE_S ?? 30), maxPythAgeS: Number(env.MAX_PYTH_AGE_S ?? 120), maxTickAgeS: Number(env.MAX_TICK_AGE_S ?? 30), maxCommitAgeS: Number(env.MAX_COMMIT_AGE_S ?? 25200),
    maxSourceAgeS: Number(env.MAX_SOURCE_AGE_S ?? 900), maxLandedAgeS: Number(env.MAX_LANDED_AGE_S ?? 120),
  };
  const rpcUrl = env.SOLANA_RPC_URL ?? "https://api.devnet.solana.com";
  const deployment = JSON.parse(fs.readFileSync(new URL("../config/equinox-deployment.json", import.meta.url), "utf8"));
  let status = null;
  try { status = await (await fetch(env.MM_STATUS_URL ?? "https://api.ansht.in/v1/mm/status", { signal: AbortSignal.timeout(10_000) })).json(); } catch { /* reported by evaluate */ }

  const balances = {}, snapshots = {};
  if (status?.running) {
    const keeper = Object.values(status.markets ?? {}).find((m) => m.keeper?.key)?.keeper.key;
    for (const [role, address] of Object.entries({ keeper, maker: status.maker, taker: status.taker })) {
      if (address) balances[role] = { address, sol: (await rpc(rpcUrl, "getBalance", [address, { commitment: "confirmed" }])).value / 1e9 };
    }
    for (const { symbol, oracleSnapshot } of deployment.markets ?? []) {
      const info = await rpc(rpcUrl, "getAccountInfo", [oracleSnapshot, { encoding: "base64", commitment: "confirmed" }]).catch(() => null);
      const data = info?.value && Buffer.from(info.value.data[0], "base64");
      snapshots[symbol] = data && data.length >= OFFSET_PUBLISH_TIMESTAMP + 8 ? Number(data.readBigUInt64LE(OFFSET_PUBLISH_TIMESTAMP)) : null;
    }
  }

  const problems = evaluate({ nowMs: Date.now(), status, balances, snapshots }, limits);
  if (!problems.length) return console.log("ok");
  const message = `Equinox health check failed:\n${problems.map((p) => `- ${p}`).join("\n")}`;
  console.error(message);
  await sendAlerts(message, env);
  process.exitCode = 1;
}

if (import.meta.url === `file://${process.argv[1]}`) await main();
