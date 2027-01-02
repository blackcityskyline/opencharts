import { randomBytes } from "node:crypto";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { defineConfig, devices } from "@playwright/test";

/**
 * 54.2 / 74.6 — the real terminal against a real `ocd`.
 *
 * Separate from `playwright.config.ts` because that one runs the Hyperliquid
 * build against a fake exchange. Here the Vite dev server runs the OCD build
 * (`VITE_OCD=1`, `VITE_ADAPTER=oanda`) and proxies `/api` and `/ws` to an
 * `ocd` process started with `OCD_FIXTURE_FEED=1`: fixed bars, a sawtooth
 * tick and FX/crypto symbols, no network.
 *
 * `npm run e2e:ocd` builds the binary first. Every run gets a fresh temporary
 * database, key and random password; the password reaches the test through
 * the environment only, never through the repository.
 */

const APP = 5198;
const OCD = 8787;
const DATA = mkdtempSync(join(tmpdir(), "ocd-e2e-"));
const PASSWORD = process.env.OCD_E2E_PASSWORD?.trim() || randomBytes(24).toString("base64url");
process.env.OCD_E2E_PASSWORD = PASSWORD;

export default defineConfig({
  testDir: "./e2e",
  testMatch: /ocd\.spec\.ts/,
  timeout: 600_000,
  expect: { timeout: 15_000 },
  // The cases build on each other: one worker, in order.
  fullyParallel: false,
  workers: 1,
  // A failed or flaky run is a finding; never paper over it with a retry.
  retries: 0,
  reporter: process.env.CI ? [["list"], ["html", { open: "never" }]] : [["list"]],
  use: {
    baseURL: `http://127.0.0.1:${APP}`,
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  projects: [{ name: "chromium", use: { ...devices["Desktop Chrome"], viewport: { width: 1440, height: 900 } } }],
  webServer: [
    {
      command: `head -c 32 /dev/urandom > "${DATA}/master.key" && exec server/target/debug/ocd`,
      url: `http://127.0.0.1:${OCD}/api/health`,
      reuseExistingServer: false,
      timeout: 60_000,
      env: {
        OCD_BIND: `127.0.0.1:${OCD}`,
        OCD_DB: join(DATA, "ocd.sqlite"),
        OCD_PASSWORD: PASSWORD,
        OCD_MASTER_KEY_FILE: join(DATA, "master.key"),
        OCD_FIXTURE_FEED: "1",
        OCD_FIXTURE_BROKER: "1",
        OCD_SYMBOLS: "EUR_USD,GBP_USD,BTC_USD",
        RUST_LOG: "warn",
      },
    },
    {
      command: `node scripts/build-sandbox-worker.mjs && npx vite --host 127.0.0.1 --port ${APP} --strictPort`,
      url: `http://127.0.0.1:${APP}`,
      reuseExistingServer: false,
      timeout: 120_000,
      env: {
        VITE_ADAPTER: "oanda",
        VITE_OCD: "1",
        VITE_OCD_PROXY: `http://127.0.0.1:${OCD}`,
      },
    },
  ],
});
