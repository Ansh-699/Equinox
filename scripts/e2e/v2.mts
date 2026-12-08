// Live check of /v2 with a brand-new wallet: test funds from the faucet, open an account,
// deposit, buy and close, rest and cancel an order with one-click trading, withdraw.
//   SITE=https://equinox.ansht.workers.dev/v2 node scripts/e2e/v2.mts
// FUND=script funds the wallet with scripts/v2/fund-wallet.mjs (operator keys) instead of
// the faucet button, for a build whose market API has no v2 faucet yet.
import { execFileSync } from "node:child_process";
import { Connection, Keypair } from "@solana/web3.js";
import { launch } from "./harness.mts";

const L1 = new Connection("https://rpc.magicblock.app/devnet", "confirmed");
const wallet = Keypair.generate();
const { page, prompts, step, connect, close } = await launch(wallet);
const stat = (label: string) => page.locator(`[data-stat="${label}"] span`).nth(1);
const dollars = async (label: string) => Number((await stat(label).innerText()).replace(/[$,]/g, ""));

/** Waits for the newest activity row with `label` to settle; throws with its error if it failed. */
async function landed(label: RegExp) {
  await page.getByRole("tab", { name: /^Activity/ }).click();
  const row = page.getByTestId("activity-row").filter({ hasText: label }).first();
  for (const deadline = Date.now() + 90_000; Date.now() < deadline; await page.waitForTimeout(250)) {
    const status = await row.getAttribute("data-status").catch(() => null);
    if (status === "ok") return step(`  ok: ${(await row.innerText()).replace(/\s+/g, " ").slice(0, 110)}`);
    if (status === "failed") throw new Error(`failed: ${(await row.innerText()).replace(/\s+/g, " ")}`);
  }
  throw new Error(`timed out waiting for ${label}`);
}

let exitCode = 0;
try {
  if (process.env.FUND === "script") {
    execFileSync("node", ["scripts/v2/fund-wallet.mjs", "--to", wallet.publicKey.toBase58(), "--sol", "0.02", "--usdc", "1000", "--l1", "https://rpc.magicblock.app/devnet", "--send"], { stdio: "ignore" });
    step("funded by script");
  }
  await connect();
  await page.getByText("Wallet SOL").waitFor({ timeout: 60_000 });

  if (process.env.FUND !== "script") {
    await page.getByRole("button", { name: "Get test funds" }).click();
    const status = page.getByRole("status").filter({ hasText: /Sent|No test funds|already claimed|rate limited/ }).first();
    await status.waitFor({ timeout: 60_000 });
    const message = await status.innerText();
    step(`faucet: ${message}`);
    if (!message.startsWith("Sent")) throw new Error(message);
  }
  for (const deadline = Date.now() + 60_000; (await dollars("Wallet test USDC").catch(() => 0)) < 1000; await page.waitForTimeout(500)) {
    if (Date.now() > deadline) throw new Error("test USDC never showed up in the wallet");
  }
  step(`wallet: ${await stat("Wallet SOL").innerText()}, ${await stat("Wallet test USDC").innerText()} (prompts so far: ${prompts.length})`);

  await page.getByRole("button", { name: "Open trading account" }).click();
  await landed(/Open trading account/);
  await page.getByLabel("Deposit (L1)").fill("200");
  await page.getByRole("button", { name: "Deposit", exact: true }).click();
  await landed(/Deposit 200 USDC/);

  await page.getByRole("tab", { name: "Anthropic" }).click();
  await page.getByRole("tab", { name: "Market" }).click();
  await page.getByLabel("Size").fill("0.1");
  await page.getByRole("button", { name: /^Buy Anthropic/ }).click();
  await landed(/Buy 0.1 Anthropic/);
  await page.getByRole("tab", { name: /^Positions/ }).click();
  await page.getByTestId("position-row").filter({ hasText: "Long 0.10" }).waitFor({ timeout: 30_000 });
  await page.getByTestId("position-row").getByRole("button", { name: "Close" }).click();
  await landed(/Close Anthropic/);

  const beforeSession = prompts.length;
  await page.getByTestId("session-control").getByRole("button", { name: "Enable" }).click();
  await landed(/Enable one-click trading/);
  await page.getByTestId("session-control").filter({ hasText: "One-click trading on until" }).waitFor({ timeout: 30_000 });
  const withSession = prompts.length;
  await page.getByRole("tab", { name: "Post-only" }).click();
  const index = Number((await page.getByLabel("Limit price").getAttribute("placeholder")) ?? "0");
  await page.getByLabel("Limit price").fill((index * 0.9).toFixed(2));
  await page.getByLabel("Size").fill("0.1");
  await page.getByRole("button", { name: /^Buy Anthropic/ }).click();
  await landed(/Buy 0.1 Anthropic/);
  await page.getByRole("tab", { name: /^Open orders/ }).click();
  await page.getByTestId("open-order-row").first().waitFor({ timeout: 30_000 });
  await page.getByTestId("open-order-row").first().getByRole("button", { name: "Cancel" }).click();
  await landed(/Cancel order/);
  step(`one-click: enabling took ${withSession - beforeSession} prompt(s), the order and cancel took ${prompts.length - withSession}`);
  if (prompts.length !== withSession) throw new Error("one-click trading still asked the wallet");
  await page.getByTestId("session-control").getByRole("button", { name: "End" }).click();
  await landed(/End one-click trading/);

  const paidBefore = await dollars("Withdrawn so far");
  await page.getByLabel(/^Withdraw/).fill("25");
  await page.getByRole("button", { name: "Withdraw", exact: true }).click();
  await landed(/Withdraw 25 USDC/);
  for (const deadline = Date.now() + 120_000; (await dollars("Withdrawn so far")) < paidBefore + 25; await page.waitForTimeout(1_000)) {
    if (Date.now() > deadline) throw new Error("the withdrawal was not paid on L1 within 2 minutes");
  }
  step(`withdrawal paid on L1; wallet now ${await stat("Wallet test USDC").innerText()}, ${(await L1.getBalance(wallet.publicKey)) / 1e9} SOL`);
  step(`PASS: ${prompts.length} wallet prompts in all (${prompts.join(", ")})`);
} catch (error) {
  exitCode = 1;
  step(`FAIL: ${error instanceof Error ? error.message : String(error)}`);
  await page.screenshot({ path: "/tmp/equinox-v2-e2e-failure.png" }).catch(() => undefined);
} finally {
  await close();
}
process.exit(exitCode);
