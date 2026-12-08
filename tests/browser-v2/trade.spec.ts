import { execFileSync } from "node:child_process";
import { homedir } from "node:os";
import { expect, test, type Page } from "@playwright/test";

/**
 * The whole v2 journey in a browser, on devnet: sign in with the test wallet, open an account,
 * deposit, trade against the quote bot, rest and cancel an order, close, and withdraw.
 * Needs keeper-v2 and scripts/v2/quote-bot.mjs running, and the operator keys that
 * scripts/v2/fund-wallet.mjs uses.
 */
// Wallet 3 of components/test-auth-provider.tsx (seed [4, 0, 0, ...]). Wallets 0 to 2 are used by the
// v1 trading specs, which turn them into durable-nonce accounts; a nonce account cannot pay the
// System transfer that opens a v2 account, so this one stays clean.
const WALLET = "BVX6PY3KWr9W3tdfjFbagugwt5gpSZVTJeWK3zvLsWGg";
const WALLETS = 4;
const L1 = process.env.EQV2_L1_RPC ?? "https://rpc.magicblock.app/devnet";

test.describe.configure({ mode: "serial" });

test.beforeAll(async () => {
  const balance = await fetch(L1, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "getBalance", params: [WALLET] }) })
    .then((r) => r.json()).then((j: { result: { value: number } }) => j.result.value);
  execFileSync("node", ["scripts/v2/fund-wallet.mjs", "--to", WALLET, "--sol", balance < 40_000_000 ? "0.05" : "0", "--usdc", "1000", "--l1", L1, "--send"], { stdio: "inherit", env: { ...process.env, HOME: homedir() } });
});

const stat = (page: Page, label: string) => page.locator(`[data-stat="${label}"] span`).nth(1);
const dollars = async (page: Page, label: string) => Number((await stat(page, label).innerText()).replace(/[$,]/g, ""));

async function openTab(page: Page, name: string) {
  await page.getByRole("tab", { name: new RegExp(`^${name}`) }).click();
}

async function expectLatestTransaction(page: Page, label: RegExp, status: "ok" | "failed" = "ok") {
  await openTab(page, "Activity");
  const row = page.getByTestId("activity-row").filter({ hasText: label }).first();
  await expect(row).toHaveAttribute("data-status", status, { timeout: 60_000 });
}

test.beforeEach(async ({ page }) => {
  await page.goto(`/v2?e2eWallets=${WALLETS}`);
  await expect(page.getByText("Index price", { exact: false }).first()).toBeVisible();
  // The book is read in the browser, so once it shows the page has hydrated and clicks are handled.
  await expect(page.getByTestId("book-ask").first()).toBeVisible({ timeout: 30_000 });
});

test("shows the live market and its book without a wallet", async ({ page }) => {
  await page.getByRole("tab", { name: "Anthropic" }).click();
  await expect(page.getByText(/^\$\d+\.\d\d$/).first()).toBeVisible({ timeout: 20_000 });
  await expect(page.getByTestId("book-ask").first()).toBeVisible({ timeout: 20_000 });
  await expect(page.getByTestId("book-bid").first()).toBeVisible();
  await expect(page.getByRole("button", { name: "Sign in to trade" })).toBeVisible();
});

async function signIn(page: Page) {
  await page.getByRole("button", { name: "Connect wallet" }).click();
  await page.getByRole("button", { name: "Test Wallet" }).click();
  await page.getByRole("button", { name: new RegExp(`Choose wallet \\(${WALLETS}\\)`) }).click();
  await page.getByRole("radio").nth(WALLETS - 1).click();
  await page.keyboard.press("Escape");
  await expect(page.getByText("Wallet SOL")).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText(/Finishing sign-in/)).toHaveCount(0, { timeout: 30_000 });
}

test("opens a trading account and deposits", async ({ page }) => {
  await signIn(page);
  const open = page.getByRole("button", { name: "Open trading account" });
  if (await open.isVisible({ timeout: 8_000 }).catch(() => false)) {
    await open.click();
    await expectLatestTransaction(page, /Open trading account/);
  }
  await expect(stat(page, "Collateral")).toBeVisible({ timeout: 30_000 });
  await page.getByLabel("Deposit (L1)").fill("200");
  await page.getByRole("button", { name: "Deposit", exact: true }).click();
  await expectLatestTransaction(page, /Deposit 200 USDC/);
  await expect(page.locator('[data-stat="Deposited, not credited yet"], [data-stat="Free to trade or withdraw"]').first()).toBeVisible({ timeout: 30_000 });
});

test("buys against the book, then closes the position", async ({ page }) => {
  await signIn(page);
  await page.getByRole("tab", { name: "Anthropic" }).click();
  await page.getByRole("tab", { name: "Market" }).click();
  await page.getByLabel("Size").fill("0.1");
  await page.getByRole("button", { name: /^Buy Anthropic/ }).click();
  await expectLatestTransaction(page, /Buy 0.1 Anthropic/);
  await openTab(page, "Positions");
  const row = page.getByTestId("position-row");
  await expect(row).toContainText("Long 0.10", { timeout: 30_000 });
  await row.getByRole("button", { name: "Close" }).click();
  await expectLatestTransaction(page, /Close Anthropic/);
  await openTab(page, "Positions");
  await expect(page.getByTestId("position-row")).toHaveCount(0, { timeout: 30_000 });
});

test("rests a post-only bid and cancels it", async ({ page }) => {
  await signIn(page);
  await page.getByRole("tab", { name: "Anthropic" }).click();
  await page.getByRole("tab", { name: "Post-only" }).click();
  const price = Number((await page.getByLabel("Limit price").getAttribute("placeholder")) ?? "0");
  await page.getByLabel("Limit price").fill((price * 0.9).toFixed(2));
  await page.getByLabel("Size").fill("0.1");
  await page.getByRole("button", { name: /^Buy Anthropic/ }).click();
  await expectLatestTransaction(page, /Buy 0.1 Anthropic/);
  await openTab(page, "Open orders");
  await expect(page.getByTestId("open-order-row")).toHaveCount(1, { timeout: 30_000 });
  await page.getByTestId("open-order-row").getByRole("button", { name: "Cancel" }).click();
  await expectLatestTransaction(page, /Cancel order/);
  await openTab(page, "Open orders");
  await expect(page.getByTestId("open-order-row")).toHaveCount(0, { timeout: 30_000 });
});

test("one-click trading places and cancels without asking the wallet", async ({ page }) => {
  await signIn(page);
  const prompts = () => page.evaluate((w) => window.__equinoxE2E?.promptsByAddress[w] ?? 0, WALLET);
  await page.getByTestId("session-control").getByRole("button", { name: "Enable" }).click();
  await expectLatestTransaction(page, /Enable one-click trading/);
  await expect(page.getByTestId("session-control")).toContainText("One-click trading on until", { timeout: 30_000 });
  const before = await prompts();

  await page.getByRole("tab", { name: "Anthropic" }).click();
  await page.getByRole("tab", { name: "Post-only" }).click();
  const price = Number((await page.getByLabel("Limit price").getAttribute("placeholder")) ?? "0");
  await page.getByLabel("Limit price").fill((price * 0.9).toFixed(2));
  await page.getByLabel("Size").fill("0.1");
  await page.getByRole("button", { name: /^Buy Anthropic/ }).click();
  await expectLatestTransaction(page, /Buy 0.1 Anthropic/);
  await openTab(page, "Open orders");
  await expect(page.getByTestId("open-order-row")).toHaveCount(1, { timeout: 30_000 });
  await page.getByTestId("open-order-row").getByRole("button", { name: "Cancel" }).click();
  await expectLatestTransaction(page, /Cancel order/);
  await openTab(page, "Open orders");
  await expect(page.getByTestId("open-order-row")).toHaveCount(0, { timeout: 30_000 });
  expect(await prompts()).toBe(before);

  await page.getByTestId("session-control").getByRole("button", { name: "End" }).click();
  await expectLatestTransaction(page, /End one-click trading/);
  expect(await prompts()).toBe(before + 1);
});

test("withdraws and is paid on L1", async ({ page }) => {
  await signIn(page);
  const before = await dollars(page, "Withdrawn so far");
  await page.getByLabel(/^Withdraw/).fill("25");
  await page.getByRole("button", { name: "Withdraw", exact: true }).click();
  await expectLatestTransaction(page, /Withdraw 25 USDC/);
  await expect.poll(() => dollars(page, "Withdrawn so far"), { timeout: 120_000, intervals: [2_000] }).toBeGreaterThanOrEqual(before + 25);
});
