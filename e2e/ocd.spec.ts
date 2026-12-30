import { expect, test, type Page } from "@playwright/test";

/**
 * 54.2 — the real terminal against a real `ocd`.
 *
 * The server runs with `OCD_FIXTURE_FEED=1` (fixed bars, a sawtooth tick and
 * two FX pairs), so nothing here touches a venue. Every case builds on the one
 * before; `playwright.ocd.config.ts` runs them in one worker, in order.
 */

const PASSWORD = "e2e-password";
// A retry is a new run against the same data directory: unique labels keep the
// rows from the failed attempt out of the selectors.
const RUN = Date.now().toString(36);
const SOURCE_LABEL = `E2E OANDA ${RUN}`;
const PAPER_LABEL = `E2E paper ${RUN}`;

async function login(page: Page): Promise<void> {
  await page.goto("/");
  const password = page.locator("#ocd-password");
  if (await password.count()) {
    await password.fill(PASSWORD);
    await page.getByRole("button", { name: "Log in" }).click();
  }
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
}

/** Non-transparent pixels across the chart's canvases; a blank chart is 0. */
async function paintedPixels(page: Page): Promise<number> {
  return page.evaluate(() => {
    let painted = 0;
    for (const canvas of document.querySelectorAll<HTMLCanvasElement>("[data-chart-surface] canvas")) {
      if (!canvas.width || !canvas.height) continue;
      const context = canvas.getContext("2d");
      if (!context) continue;
      const pixels = context.getImageData(0, 0, canvas.width, canvas.height).data;
      for (let i = 3; i < pixels.length; i += 4) if (pixels[i] !== 0) painted++;
    }
    return painted;
  });
}

async function openChartSettings(page: Page) {
  await page.locator("[data-chart-surface]").click({ button: "right", position: { x: 420, y: 260 } });
  await page.getByText("Chart Settings…").click();
  const dialog = page.getByRole("dialog", { name: "Settings" });
  await expect(dialog).toBeVisible();
  return dialog;
}

async function closeChartSettings(page: Page): Promise<void> {
  await page.getByRole("dialog", { name: "Settings" }).getByRole("button", { name: "Close" }).click();
}

test.describe.configure({ mode: "serial" });

test("logs in and draws candles from the fixture feed", async ({ page }) => {
  await login(page);
  // The bars are synthetic but real: wait until the chart has composited them.
  await expect.poll(() => paintedPixels(page), { timeout: 30_000 }).toBeGreaterThan(1_000);

  const settings = await openChartSettings(page);
  for (const tab of ["Data", "Sources", "Journal"]) {
    await expect(settings.getByRole("button", { name: tab, exact: true })).toBeVisible();
  }
});

test("adds a source and never shows its secret again", async ({ page }) => {
  await login(page);
  const settings = await openChartSettings(page);
  await settings.getByRole("button", { name: "Sources", exact: true }).click();
  await settings.getByRole("button", { name: "OANDA v20" }).click();

  await settings.getByLabel("Label").fill(SOURCE_LABEL);
  await settings.getByLabel("API token").fill("e2e-practice-token");
  await settings.getByLabel("Account id").fill("101-004-0000000-001");
  await settings.getByRole("button", { name: "Save", exact: true }).click();
  await expect(settings.getByText(SOURCE_LABEL)).toBeVisible();

  // The server never sends a stored secret back: the replace form starts empty.
  await settings.getByRole("button", { name: `Replace key for ${SOURCE_LABEL}` }).click();
  await expect(settings.getByLabel("API token")).toHaveValue("");
  await settings.getByRole("button", { name: "Cancel", exact: true }).click();
  await closeChartSettings(page);
});

test("adds an indicator and keeps it across a reload", async ({ page }) => {
  await login(page);
  const badge = page.locator('button[aria-label="Indicators"]').first();
  const count = async (): Promise<number> =>
    Number(((await badge.textContent()) ?? "").trim() || "0");
  const before = await count();

  await badge.click();
  await page.getByRole("button", { name: "Exponential Moving Average" }).click();
  await expect.poll(count).toBe(before + 1);

  await page.reload();
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
  await expect.poll(count).toBe(before + 1);
});

/** A state-changing fetch from the page: same origin, same session cookie. */
async function postJson(
  page: Page,
  path: string,
  body: unknown,
  headers: Record<string, string> = {},
): Promise<{ status: number; text: string }> {
  return page.evaluate(
    async ({ path, body, headers }) => {
      const response = await fetch(path, {
        method: "POST",
        headers: { "content-type": "application/json", ...headers },
        body: JSON.stringify(body),
        credentials: "same-origin",
      });
      return { status: response.status, text: await response.text() };
    },
    { path, body, headers },
  );
}

test("a paper order lands in the journal", async ({ page }) => {
  await login(page);

  // The hosted build's trading adapter is the bundled paper engine (39.x), so
  // the server-side account and order are driven through the same endpoints
  // the terminal's server panels read. Same origin, same session cookie.
  const created = await postJson(page, "/api/accounts", {
    label: PAPER_LABEL,
    platform: "paper",
    mode: "demo",
    startingBalance: 10_000,
  });
  expect(created.status, created.text).toBe(200);
  const account = JSON.parse(created.text) as { id: string };

  const placed = await postJson(
    page,
    "/api/trading/orders",
    {
      idempotencyKey: `e2e-${Date.now()}`,
      symbol: "EURUSD",
      side: "buy",
      kind: "market",
      lots: 0.1,
    },
    { "x-ocd-account": account.id },
  );
  expect(placed.status, placed.text).toBe(200);

  await page.reload();
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
  await page.getByRole("button", { name: /^Journal/ }).click();
  await expect(page.locator("table").getByText("EURUSD").first()).toBeVisible({ timeout: 30_000 });
});

test("a drawing alert fires and arrives on /ws", async ({ page }) => {
  await login(page);

  // Listen before arming: the engine can fire on the next tick.
  await page.evaluate(() => {
    const messages: unknown[] = [];
    (window as unknown as { __alerts: unknown[] }).__alerts = messages;
    const socket = new WebSocket(
      `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws`,
    );
    socket.onmessage = (event) => {
      const message = JSON.parse(String(event.data)) as { t?: string };
      if (message.t === "alert") messages.push(message);
    };
    (window as unknown as { __ws: WebSocket }).__ws = socket;
  });
  await expect
    .poll(() => page.evaluate(() => (window as unknown as { __ws: WebSocket }).__ws.readyState))
    .toBe(1);

  // The fixture's mid walks 1.0994..1.1006 every three seconds; a line at par
  // is crossed almost immediately.
  const drawings = JSON.stringify([
    { id: "e2e-alert", type: "horizontal", price: 1.1, alertEnabled: true },
  ]);
  const put = await page.evaluate(
    async (value) => {
      const response = await fetch("/api/kv/oc_drawings_EURUSD", {
        method: "PUT",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ value }),
        credentials: "same-origin",
      });
      return { status: response.status, text: await response.text() };
    },
    drawings,
  );
  expect(put.status, put.text).toBe(200);

  await expect
    .poll(() => page.evaluate(() => (window as unknown as { __alerts: unknown[] }).__alerts.length), {
      timeout: 30_000,
    })
    .toBeGreaterThan(0);
  const alert = await page.evaluate(
    () => (window as unknown as { __alerts: Array<{ symbol: string }> }).__alerts[0],
  );
  expect(alert?.symbol).toBe("EURUSD");
});

test("a wrong PIN stays on the chart and the right PIN unlocks trading", async ({ page }) => {
  await login(page);
  const state = await page.evaluate(async () => {
    const response = await fetch("/api/trading/state", { credentials: "same-origin" });
    return (await response.json()) as { pinSet: boolean };
  });
  if (!state.pinSet) {
    const set = await postJson(page, "/api/trading/pin", { pin: "123456" });
    expect(set.status, set.text).toBe(200);
  }

  const locked = page.getByRole("button", { name: "Trading locked" });
  await expect(locked).toBeVisible({ timeout: 30_000 });
  await locked.click();
  const dialog = page.getByRole("dialog").last();
  await expect(dialog).toBeVisible();
  await dialog.getByLabel("PIN").fill("000000");
  await dialog.getByRole("button", { name: "Unlock" }).click();
  await expect(dialog.getByText("wrong PIN")).toBeVisible();
  await expect(page.locator("[data-chart-surface]")).toBeVisible();
  await expect(page.locator("#ocd-password")).toHaveCount(0);
  await expect(dialog).toBeVisible();

  await dialog.getByLabel("PIN").fill("123456");
  await dialog.getByRole("button", { name: "Unlock" }).click();
  await expect(page.getByRole("button", { name: "Trading unlocked" })).toBeVisible();
});
