import { defineConfig, devices } from "@playwright/test";

/**
 * The v2 terminal against the live devnet exchange (not mocks), so it is not part of
 * `npm run test:browser`. Serve a build made with
 * `NEXT_PUBLIC_E2E_TEST_MODE=1 NEXT_PUBLIC_EQV2_WRITES=true` and run keeper-v2 and
 * `scripts/v2/quote-bot.mjs`; see docs/v2/runbook.md ("Browser test").
 *
 *   EQV2_APP_URL=http://127.0.0.1:3002 npx playwright test -c playwright.v2.config.ts
 */
export default defineConfig({
  testDir: "./tests/browser-v2",
  timeout: 240_000,
  fullyParallel: false,
  workers: 1,
  retries: 0,
  reporter: [["list"]],
  use: { baseURL: process.env.EQV2_APP_URL ?? "http://127.0.0.1:3002", trace: "retain-on-failure", screenshot: "only-on-failure" },
  projects: [{ name: "chromium", use: { ...devices["Desktop Chrome"], channel: "chrome" } }],
});
