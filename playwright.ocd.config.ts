import { defineConfig, devices } from "@playwright/test";

/**
 * 54.2 — the real terminal against a real `ocd`.
 *
 * Separate from `playwright.config.ts` because that one runs the Hyperliquid
 * build against a fake exchange. Here the Vite dev server runs the OCD build
 * (`VITE_OCD=1`, `VITE_ADAPTER=oanda`) and proxies `/api` and `/ws` to an
 * `ocd` process started with `OCD_FIXTURE_FEED=1`: fixed bars, a sawtooth
 * tick and two symbols, no network.
 *
 * CI builds the server first (`cargo build -p ocd`); the command below only
 * clears the previous run and generates the 32-byte master key.
 */

const APP = 5198;
const OCD = 8787;
// A fresh data directory per run keeps the paper account and the ledger honest.
const DATA = "/tmp/ocd-e2e";

export default defineConfig({
  testDir: "./e2e",
  testMatch: /ocd\.spec\.ts/,
  timeout: 120_000,
  expect: { timeout: 15_000 },
  // The cases build on each other: one worker, in order.
  fullyParallel: false,
  workers: 1,
  retries: process.env.CI ? 1 : 0,
  reporter: process.env.CI ? [["list"], ["html", { open: "never" }]] : [["list"]],
  use: {
    baseURL: `http://127.0.0.1:${APP}`,
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  projects: [{ name: "chromium", use: { ...devices["Desktop Chrome"], viewport: { width: 1440, height: 900 } } }],
  webServer: [
    {
      command: `rm -rf ${DATA} && mkdir -p ${DATA} && head -c 32 /dev/urandom > ${DATA}/master.key && exec server/target/debug/ocd`,
      url: `http://127.0.0.1:${OCD}/api/health`,
      reuseExistingServer: false,
      timeout: 60_000,
      env: {
        OCD_BIND: `127.0.0.1:${OCD}`,
        OCD_DB: `${DATA}/ocd.sqlite`,
        OCD_PASSWORD: "e2e-password",
        OCD_MASTER_KEY_FILE: `${DATA}/master.key`,
        OCD_FIXTURE_FEED: "1",
        OCD_SYMBOLS: "EUR_USD,GBP_USD",
        RUST_LOG: "warn",
      },
    },
    {
      command: `node scripts/build-sandbox-worker.mjs && npx vite --host 127.0.0.1 --port ${APP} --strictPort`,
      url: `http://127.0.0.1:${APP}`,
      reuseExistingServer: !process.env.CI,
      timeout: 120_000,
      env: {
        VITE_ADAPTER: "oanda",
        VITE_OCD: "1",
        VITE_OCD_PROXY: `http://127.0.0.1:${OCD}`,
      },
    },
  ],
});
