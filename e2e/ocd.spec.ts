import { expect, test, type Page } from "@playwright/test";

/**
 * 54.2 / 74.6 — the real terminal against a real `ocd`.
 *
 * The server runs with `OCD_FIXTURE_FEED=1` (fixed bars, a sawtooth tick and
 * FX/crypto pairs), so nothing here touches a venue. Every case builds on the
 * one before; `playwright.ocd.config.ts` runs them in one worker, in order.
 * `npm run e2e:ocd` builds the binary and supplies a fresh temporary database
 * plus a random password through `OCD_E2E_PASSWORD`.
 */

const PASSWORD = process.env.OCD_E2E_PASSWORD;
if (!PASSWORD) throw new Error("OCD_E2E_PASSWORD is not set; run npm run e2e:ocd");
// Unique labels keep rows from earlier runs out of the selectors.
const RUN = Date.now().toString(36);
const SOURCE_LABEL = `E2E OANDA ${RUN}`;

/**
 * Any JavaScript `console.error` on the page fails the test. Network 4xx logs
 * Chrome emits itself are not `console.error` calls; wrapping the function
 * keeps the signal on application errors only.
 */
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    const key = "ocd_e2e_console_errors";
    const store = window as unknown as { __consoleErrors?: string[] };
    let previous: unknown = [];
    try {
      previous = JSON.parse(sessionStorage.getItem(key) ?? "[]");
    } catch {
      previous = [];
    }
    store.__consoleErrors = Array.isArray(previous) ? (previous as string[]) : [];
    const original = console.error.bind(console);
    console.error = (...args: unknown[]) => {
      store.__consoleErrors!.push(
        args
          .map((arg) => {
            if (typeof arg === "string") return arg;
            if (arg instanceof Error) return arg.message;
            try {
              return JSON.stringify(arg);
            } catch {
              return String(arg);
            }
          })
          .join(" "),
      );
      try {
        sessionStorage.setItem(key, JSON.stringify(store.__consoleErrors));
      } catch {
        /* storage unavailable; this document's list still holds the error */
      }
      original(...args);
    };
  });
});

test.afterEach(async ({ page }) => {
  const errors = await page.evaluate(
    () => (window as unknown as { __consoleErrors?: string[] }).__consoleErrors ?? [],
  );
  expect(errors, "console.error on the page").toEqual([]);
});

async function login(page: Page): Promise<void> {
  await page.goto("/#trading");
  await page.waitForFunction(
    () => Boolean(document.querySelector("#ocd-password") || document.querySelector("[data-chart-surface]")),
    undefined,
    { timeout: 60_000 },
  );
  const password = page.locator("#ocd-password");
  if (await password.isVisible().catch(() => false)) {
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

async function switchMode(page: Page, label: "Trading" | "Lab" | "Journal"): Promise<void> {
  const toolbar = page.getByTestId("terminal-toolbar");
  await toolbar.getByRole("button", { name: /^Mode: / }).click();
  await page
    .getByRole("menu", { name: "Mode" })
    .getByRole("menuitem", { name: label, exact: true })
    .click();
}

async function labTab(page: Page, name: string): Promise<void> {
  await page.getByTestId("lab-bottom-panel").getByRole("tab", { name, exact: true }).click();
}

async function selectInstrument(page: Page, symbol: string): Promise<void> {
  await page
    .getByTestId("topbar-row-2")
    .getByRole("button", { name: /^(EURUSD|GBPUSD|BTCUSD)$/ })
    .first()
    .click();
  const picker = page.getByRole("dialog", { name: "Search launcher" });
  await expect(picker).toBeVisible();
  await picker.getByLabel("Search markets").fill(symbol);
  await picker.getByRole("option", { name: symbol, exact: true }).click();
  await picker.getByLabel("Search markets").press("Enter");
  await expect(picker).toHaveCount(0);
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

test("manual password login and autofill both sign in", async ({ page }) => {
  await page.goto("/");
  const password = page.locator("#ocd-password");
  await expect(password).toBeVisible({ timeout: 60_000 });
  await password.fill(PASSWORD);
  await page.getByRole("button", { name: "Log in" }).click();
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });

  // Sign out and simulate a password manager filling the DOM value without a
  // React input event: the submit path must read the form, not stale state.
  await page.evaluate(() =>
    fetch("/api/logout", { method: "POST", credentials: "same-origin" }),
  );
  await page.reload();
  const autofilled = page.locator("#ocd-password");
  await expect(autofilled).toBeVisible({ timeout: 60_000 });
  await autofilled.evaluate((element, value) => {
    (element as HTMLInputElement).value = value;
  }, PASSWORD);
  await page.getByRole("button", { name: "Log in" }).click();
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
});

test("top-bar settings and chart right-click open the same window", async ({ page }) => {
  await login(page);
  await page.getByRole("button", { name: "Account menu" }).click();
  await page
    .getByRole("menu", { name: "Account" })
    .getByRole("menuitem", { name: "Account settings", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Settings" });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByText("Access", { exact: true })).toBeVisible();
  await dialog.getByRole("button", { name: "Trading accounts" }).click();
  await expect(dialog.getByRole("heading", { name: "Trading accounts" })).toBeVisible();
  await closeChartSettings(page);
  await expect(dialog).toHaveCount(0);

  const chartSettings = await openChartSettings(page);
  await expect(chartSettings.getByRole("heading", { name: "Appearance" })).toBeVisible();
  await expect(page.getByRole("dialog", { name: "Settings" })).toHaveCount(1);
  await closeChartSettings(page);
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
  const group = page.getByTestId("topbar-row-2").getByRole("button", { name: "Indicators" });
  const count = async (): Promise<number> =>
    Number((await group.getAttribute("data-indicator-count")) ?? "0");
  const before = await count();

  await group.click();
  await page.getByRole("menuitem", { name: "Exponential Moving Average" }).click();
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

async function clearAccounts(page: Page): Promise<void> {
  const rows = await page.evaluate(async () => {
    const response = await fetch("/api/accounts", { credentials: "same-origin" });
    return (await response.json()) as Array<{ id: string }>;
  });
  for (const row of rows) {
    const status = await page.evaluate(async (id) => {
      const response = await fetch(`/api/accounts/${id}`, {
        method: "DELETE",
        credentials: "same-origin",
      });
      return response.status;
    }, row.id);
    expect(status, `deleting account ${row.id}`).toBe(200);
  }
}


async function createPaperAccount(page: Page, label: string): Promise<string> {
  const created = await postJson(page, "/api/accounts", {
    label,
    platform: "paper",
    mode: "demo",
    startingBalance: 10_000,
    currency: "USD",
    accounting: "netting",
  });
  expect(created.status, created.text).toBe(200);
  return (JSON.parse(created.text) as { id: string }).id;
}

async function createFixtureAccount(page: Page, label: string): Promise<string> {
  const created = await postJson(page, "/api/accounts", {
    label,
    platform: "fixture",
    mode: "demo",
    tradingEnabled: true,
    credential: "e2e-fixture",
  });
  expect(created.status, created.text).toBe(200);
  return (JSON.parse(created.text) as { id: string }).id;
}

async function openLabAccount(page: Page, labId: string): Promise<void> {
  await switchMode(page, "Lab");
  await expect(page).toHaveURL(/#lab$/);
  const selector = page.getByLabel("Lab account selector");
  await expect(selector).toBeVisible({ timeout: 30_000 });
  await selector.selectOption(labId);
  await expect(page.getByRole("form", { name: "Lab order ticket" })).toBeVisible({
    timeout: 30_000,
  });
}

async function unlockTrading(page: Page): Promise<void> {
  const state = await page.evaluate(async () => {
    const response = await fetch("/api/trading/state", { credentials: "same-origin" });
    return (await response.json()) as { pinSet: boolean; unlocked: boolean };
  });
  if (!state.pinSet) {
    const set = await postJson(page, "/api/trading/pin", { pin: "123456" });
    expect(set.status, set.text).toBe(200);
  }
  if (!state.unlocked) {
    const unlocked = await page.evaluate(async () => {
      const response = await fetch("/api/trading/unlock", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ pin: "123456" }),
        credentials: "same-origin",
      });
      return { status: response.status, text: await response.text() };
    });
    expect(unlocked.status, unlocked.text).toBe(200);
  }
}

test("creating a PIN requires a matching Repeat PIN", async ({ page }) => {
  await login(page);
  const before = await page.evaluate(async () => {
    const response = await fetch("/api/trading/state", { credentials: "same-origin" });
    return (await response.json()) as { pinSet: boolean };
  });
  expect(before.pinSet).toBe(false);
  const locked = page.getByTestId("order-form").getByRole("button", { name: "Trading locked" });
  await expect(locked).toBeVisible({ timeout: 30_000 });
  await locked.click();
  const dialog = page.getByRole("dialog").last();
  await dialog.getByLabel("PIN", { exact: true }).fill("123456");
  await dialog.getByLabel("Repeat PIN").fill("654321");
  await expect(dialog.getByText("PINs do not match")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Set PIN" })).toBeDisabled();
  await dialog.getByRole("button", { name: "Close" }).click();
  await expect(dialog).toHaveCount(0);
  const after = await page.evaluate(async () => {
    const response = await fetch("/api/trading/state", { credentials: "same-origin" });
    return (await response.json()) as { pinSet: boolean };
  });
  expect(after.pinSet).toBe(false);
});

test("a server-side broker account order on BTCUSD opens a position", async ({ page }) => {
  await login(page);
  await clearAccounts(page);
  const label = `E2E broker ${RUN}`;
  const created = await postJson(page, "/api/accounts", {
    label,
    platform: "fixture",
    mode: "demo",
    tradingEnabled: true,
    credential: "e2e-fixture",
  });
  expect(created.status, created.text).toBe(200);
  await unlockTrading(page);
  await page.reload();
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });

  await page.getByRole("button", { name: /^BTCUSD$/ }).click();
  const picker = page.getByRole("dialog", { name: "Search launcher" });
  await expect(picker).toBeVisible();
  await picker.getByLabel("Search markets").fill("BTCUSD");
  await picker.getByRole("option", { name: "BTCUSD", exact: true }).click();
  await picker.getByLabel("Search markets").press("Enter");
  await expect(picker).toHaveCount(0);

  await expect(
    page.getByTestId("order-form").locator("p", { hasText: label }),
  ).toBeVisible({ timeout: 30_000 });
  const buy = page.getByRole("button", { name: /^Buy .* BTCUSD$/i });
  await expect(buy).toBeEnabled({ timeout: 30_000 });
  await buy.click();
  await page.getByRole("button", { name: "Confirm BUY", exact: true }).click();

  const bottom = page.getByTestId("bottom-panel");
  await expect(bottom.getByText("BTCUSD")).toBeVisible({ timeout: 30_000 });
  await expect(bottom.getByText(label)).toBeVisible({ timeout: 30_000 });
  await expect(bottom.getByText("Demo Account")).toHaveCount(0);
});

test("a trading-off account disables the order button with a reason", async ({ page }) => {
  await login(page);
  await clearAccounts(page);
  const label = `E2E off ${RUN}`;
  const created = await postJson(page, "/api/accounts", {
    label,
    platform: "ctrader",
    mode: "demo",
  });
  expect(created.status, created.text).toBe(200);
  await page.reload();
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });

  await expect(
    page.getByTestId("order-form").getByText(`Trading is off for ${label}`),
  ).toBeVisible({ timeout: 30_000 });
  await expect(
    page.getByTestId("order-form").getByRole("button", { name: /^Buy .* BTCUSD$/i }),
  ).toBeDisabled();
});

test("the Accounts tab shows accounts and Manage opens Trading accounts", async ({ page }) => {
  await login(page);
  const label = `E2E off ${RUN}`;
  await page.getByRole("button", { name: "Accounts", exact: true }).click();
  const row = page.locator("[data-account-row]").filter({ hasText: label });
  await expect(row).toBeVisible({ timeout: 30_000 });
  await expect(row).toContainText("ctrader");
  await expect(row).toContainText("not connected");
  await row.getByRole("button", { name: "Manage" }).click();

  const dialog = page.getByRole("dialog", { name: "Settings" });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("heading", { name: "Trading accounts" })).toBeVisible();
  await closeChartSettings(page);
});

test("a paper order lands in the journal", async ({ page }) => {
  await login(page);

  // The hosted build's trading adapter is the bundled paper engine (39.x), so
  // the server-side account and order are driven through the same endpoints
  // the terminal's server panels read. Same origin, same session cookie.
  const created = await postJson(page, "/api/accounts", {
    label: `E2E broker journal ${RUN}`,
    platform: "fixture",
    mode: "demo",
    tradingEnabled: true,
    credential: "e2e-fixture",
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
  await page.getByTestId("bottom-panel").getByRole("button", { name: "Journal" }).click();
  // 73.15 keeps paper fills out of the all-accounts default view; an explicit
  // account filter asks for them.
  await page.getByLabel("Account", { exact: true }).selectOption(account.id);
  await expect(page.locator("table").getByText("EURUSD").first()).toBeVisible({ timeout: 30_000 });
});

test("a UI order request carries a short idempotency key", async ({ page }) => {
  await login(page);
  const created = await postJson(page, "/api/accounts", {
    label: `E2E key ${RUN}`,
    platform: "fixture",
    mode: "demo",
    tradingEnabled: true,
    credential: "e2e-fixture",
  });
  expect(created.status, created.text).toBe(200);
  const account = JSON.parse(created.text) as { id: string };

  const result = await page.evaluate(async (accountId) => {
    const mod = await import("/src/lib/trade-send.ts");
    const keys: string[] = [];
    const realFetch = window.fetch.bind(window);
    const fetchImpl = async (input: RequestInfo | URL, init?: RequestInit) => {
      if (String(input).endsWith("/api/trading/orders")) {
        const body = JSON.parse(String(init?.body ?? "{}")) as { idempotencyKey?: unknown };
        keys.push(String(body.idempotencyKey ?? ""));
      }
      return realFetch(input, init);
    };
    const client = "e2e-client-00000000-0000-4000-8000-000000000000";
    const result = await mod.sendLeg(
      "",
      client,
      "EURUSD",
      { side: "long", type: "market", lots: 0.1 },
      {
        account: accountId,
        label: "broker",
        lots: 0.1,
        riskAmount: 0,
        actualRisk: 0,
        error: null,
      },
      fetchImpl,
    );
    return { keys, ok: result.ok, message: result.message };
  }, account.id);
  expect(result.ok, result.message).toBe(true);
  expect(result.keys).toHaveLength(1);
  expect(result.keys[0]!.length).toBeLessThanOrEqual(50);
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

test("the order panel resizes by drag, remembers the width and resets on double click", async ({
  page,
}) => {
  await login(page);
  const panel = page.getByTestId("right-panel");
  const handle = page.getByRole("separator", { name: "Resize order panel" });
  await expect(handle).toBeVisible();
  const width = () => panel.evaluate((el) => el.getBoundingClientRect().width);
  expect(await width()).toBeGreaterThanOrEqual(310);

  const box = await handle.boundingBox();
  expect(box).not.toBeNull();
  const startX = box!.x + box!.width / 2;
  const startY = box!.y + box!.height / 2;
  await page.mouse.move(startX, startY);
  await page.mouse.down();
  await page.mouse.move(startX - 60, startY, { steps: 5 });
  await page.mouse.up();
  await expect.poll(width).toBeGreaterThan(360);
  const dragged = await width();
  expect(dragged).toBeLessThanOrEqual(481);

  await page.reload();
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
  await expect.poll(width).toBeCloseTo(dragged, 0);

  await page.getByRole("separator", { name: "Resize order panel" }).dblclick();
  await expect.poll(width).toBeGreaterThanOrEqual(310);
  expect(await width()).toBeLessThan(330);
});

test("a wrong PIN stays on the chart and the right PIN unlocks trading", async ({ page }) => {
  await login(page);
  await page.evaluate(() =>
    fetch("/api/trading/lock", { method: "POST", credentials: "same-origin" }),
  );
  await page.reload();
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
  const state = await page.evaluate(async () => {
    const response = await fetch("/api/trading/state", { credentials: "same-origin" });
    return (await response.json()) as { pinSet: boolean };
  });
  if (!state.pinSet) {
    const set = await postJson(page, "/api/trading/pin", { pin: "123456" });
    expect(set.status, set.text).toBe(200);
    // Reload so the toolbar reads the new pinSet state before opening the dialog.
    await page.reload();
    await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
  }

  const orderForm = page.getByTestId("order-form");
  const locked = orderForm.getByRole("button", { name: "Trading locked" });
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
  await expect(orderForm.getByRole("button", { name: "Trading unlocked" })).toBeVisible();
});

test("the top bar groups its actions into dropdowns", async ({ page }) => {
  await login(page);
  const drawing = page.getByRole("button", { name: "Drawing" });
  await drawing.click();
  const drawingMenu = page.getByRole("menu", { name: "Drawing" });
  await expect(drawingMenu).toBeVisible();
  await expect(drawingMenu.getByRole("menuitem", { name: /Horizontal Line/ })).toContainText(
    "Alt+H",
  );
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Escape");
  await expect(drawingMenu).toHaveCount(0);
  await expect(drawing).toBeFocused();

  const layout = page.getByRole("button", { name: "Layout and view" });
  await layout.click();
  const layoutMenu = page.getByRole("menu", { name: "Layout and view" });
  await expect(layoutMenu.getByText("Zen")).toBeVisible();
  await expect(layoutMenu.getByText("Fullscreen")).toBeVisible();
  await expect(layoutMenu.getByText("Theme")).toBeVisible();
  await page.mouse.click(20, 300);
  await expect(layoutMenu).toHaveCount(0);

  await page.setViewportSize({ width: 900, height: 900 });
  await expect(page.getByRole("button", { name: "More actions" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Layout and view" })).toHaveCount(0);
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(page.getByRole("button", { name: "Layout and view" })).toBeVisible();
});

test("the shell is two compact rows at 1360x760 and 1920x1080", async ({ page }) => {
  await login(page);
  for (const [width, height] of [
    [1360, 760],
    [1920, 1080],
  ] as const) {
    await page.setViewportSize({ width, height });
    await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
    await expect(page.locator('[data-testid^="topbar-row-"]')).toHaveCount(2);
    const report = await page.evaluate(() => {
      const visible = (element: HTMLElement) => {
        const box = element.getBoundingClientRect();
        const style = getComputedStyle(element);
        return (
          box.width > 0 &&
          box.height > 0 &&
          style.visibility !== "hidden" &&
          style.display !== "none"
        );
      };
      const textOf = (element: HTMLElement) =>
        (element.innerText || element.textContent || "").replace(/\s+/g, " ").trim();
      const topbarButtons = Array.from(
        document.querySelectorAll<HTMLElement>('[data-testid^="topbar-row-"] button'),
      ).filter(visible);
      const longLabels = topbarButtons
        .map((button) => textOf(button))
        .filter((label) => label.length > 12);
      const iconButtons = topbarButtons.filter((button) => textOf(button) === "");
      const missingTips = iconButtons
        .filter((button) => !button.getAttribute("title") || !button.getAttribute("aria-label"))
        .map((button) => button.outerHTML.slice(0, 120));
      return {
        overflow: document.documentElement.scrollWidth - window.innerWidth,
        longLabels,
        missingTips,
      };
    });
    expect(report.overflow, `${width}: page horizontal overflow`).toBeLessThanOrEqual(0);
    expect(report.longLabels, `${width}: visible button labels`).toEqual([]);
    expect(report.missingTips, `${width}: icon buttons without tooltip/aria-label`).toEqual([]);
    await page.screenshot({
      path: `docs/diagnostics/img/80.1-shell-${width}x${height}.png`,
      fullPage: false,
    });
  }
  await page.setViewportSize({ width: 1440, height: 900 });
});

test("the design language comes from central tokens and saves screenshots", async ({ page }) => {
  test.setTimeout(360_000);
  await login(page);
  for (const [width, height] of [
    [1360, 760],
    [1920, 1080],
  ] as const) {
    await page.setViewportSize({ width, height });
    await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
    const tokens = await page.evaluate(() => {
      // 61.1/80.4: the terminal's tokens are scoped to the `.opencharts` root.
      const root = document.querySelector(".opencharts") ?? document.documentElement;
      const style = getComputedStyle(root);
      return {
        control: style.getPropertyValue("--radius-control").trim(),
        panel: style.getPropertyValue("--radius-panel").trim(),
        pill: style.getPropertyValue("--radius-pill").trim(),
        outline: style.getPropertyValue("--outline").trim(),
        border: style.getPropertyValue("--border-width").trim(),
      };
    });
    expect(tokens.control).not.toBe("");
    expect(tokens.panel).not.toBe("");
    expect(tokens.pill).not.toBe("");
    expect(tokens.outline).not.toBe("");
    expect(tokens.border).not.toBe("");
    await page.screenshot({
      path: `docs/diagnostics/img/80.4-shell-${width}x${height}.png`,
      fullPage: false,
    });

    const row1 = page.getByTestId("topbar-row-1");
    await row1.getByRole("button", { name: "Account menu" }).click();
    await page
      .getByRole("menu", { name: "Account" })
      .getByRole("menuitem", { name: "Account settings", exact: true })
      .click();
    const hub = page.getByRole("dialog", { name: "Settings" });
    await expect(hub).toBeVisible({ timeout: 30_000 });
    await page.screenshot({
      path: `docs/diagnostics/img/80.4-settings-${width}x${height}.png`,
      fullPage: false,
    });
    await hub.getByRole("button", { name: "Close" }).click();
    await expect(hub).toHaveCount(0);

    await switchMode(page, "Lab");
    await expect(
      page
        .getByRole("button", { name: "New lab account", exact: true })
        .or(page.getByLabel("Lab account selector")),
    ).toBeVisible({ timeout: 60_000 });
    await page.screenshot({
      path: `docs/diagnostics/img/80.4-lab-${width}x${height}.png`,
      fullPage: false,
    });
    await switchMode(page, "Trading");
    await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });

    await row1.getByRole("button", { name: "Account menu" }).click();
    await page
      .getByRole("menu", { name: "Account" })
      .getByRole("menuitem", { name: "Keyboard shortcuts", exact: true })
      .click();
    const hotkeys = page.getByRole("dialog", { name: "Hotkeys" });
    await expect(hotkeys).toBeVisible({ timeout: 30_000 });
    await page.screenshot({
      path: `docs/diagnostics/img/80.4-dialog-${width}x${height}.png`,
      fullPage: false,
    });
    await hotkeys.getByRole("button", { name: "Close hotkeys" }).click();
    await expect(hotkeys).toHaveCount(0);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
});

test("workspace tabs rename, reorder, restore and keep Lab separate", async ({ page }) => {
  test.setTimeout(360_000);
  await login(page);
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
  const row1 = page.getByTestId("topbar-row-1");
  const row2 = page.getByTestId("topbar-row-2");
  const tabs = row1.getByRole("tablist", { name: "Workspace tabs" });
  await expect(tabs.getByRole("tab")).toHaveCount(1);
  const initialName = (await tabs.getByRole("tab").first().getAttribute("aria-label"))!;
  const symbolButton = row2
    .getByRole("button", { name: /^(EURUSD|GBPUSD|BTCUSD)$/ })
    .first();
  const initialSymbol = (await symbolButton.innerText()).replace(/[▾\s]/g, "");
  const intervalButton = row2.getByRole("button", { name: "Chart interval" });
  const initialTf = (await intervalButton.innerText()).replace(/[▾\s]/g, "");

  await row1.getByRole("button", { name: "Workspace" }).click();
  const menu = page.getByRole("menu", { name: "Workspace" });
  await expect(menu.getByText("Open tabs", { exact: true })).toBeVisible();
  await expect(menu.getByText("Recent", { exact: true })).toBeVisible();
  await expect(
    menu.getByRole("menuitem", { name: initialName, exact: true }),
  ).toBeVisible();
  await menu.getByRole("menuitem", { name: "Open layout", exact: true }).click();
  await page.getByLabel("Search layouts").fill(initialName);
  await expect(
    menu.getByRole("menuitem", { name: initialName, exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Escape");

  await row1.getByRole("button", { name: "Workspace" }).click();
  await page
    .getByRole("menu", { name: "Workspace" })
    .getByRole("menuitem", { name: "New layout", exact: true })
    .click();
  await expect(tabs.getByRole("tab")).toHaveCount(2);
  await expect(tabs.getByRole("tab", { name: "Layout 2", exact: true })).toHaveAttribute(
    "aria-selected",
    "true",
  );

  await tabs.getByRole("tab", { name: "Layout 2", exact: true }).dblclick();
  const rename = page.getByLabel("Rename workspace tab");
  await rename.fill("Scalp");
  await rename.press("Enter");
  await expect(tabs.getByRole("tab", { name: "Scalp", exact: true })).toBeVisible();

  await row1.getByRole("button", { name: "Search", exact: true }).click();
  const launcher = page.getByRole("dialog", { name: "Search launcher" });
  const input = launcher.getByLabel("Search markets");
  const assets = launcher.getByRole("region", { name: "Assets" });
  await input.fill("GBPUSD");
  await expect(assets.getByRole("option", { name: "GBPUSD" })).toBeVisible();
  await assets.getByRole("option", { name: "GBPUSD" }).click();
  await input.press("Enter");
  await expect(launcher).toHaveCount(0);
  await expect(symbolButton).toContainText("GBPUSD");
  await intervalButton.click();
  await page
    .getByRole("menu", { name: "Timeframe" })
    .getByRole("button", { name: "4 hours", exact: true })
    .click();
  await expect(intervalButton).toContainText("4h");

  await tabs.getByRole("tab", { name: initialName, exact: true }).click();
  await expect(symbolButton).toContainText(initialSymbol);
  await expect(intervalButton).toContainText(initialTf);
  await tabs.getByRole("tab", { name: "Scalp", exact: true }).click();
  await expect(symbolButton).toContainText("GBPUSD");
  await expect(intervalButton).toContainText("4h");

  await page.evaluate(
    ([fromName, toName]) => {
      const list = Array.from(document.querySelectorAll<HTMLElement>('[role="tab"]'));
      const from = list.find((tab) => tab.getAttribute("aria-label") === fromName)!;
      const to = list.find((tab) => tab.getAttribute("aria-label") === toName)!;
      const data = new DataTransfer();
      from.dispatchEvent(new DragEvent("dragstart", { bubbles: true, dataTransfer: data }));
      to.dispatchEvent(new DragEvent("dragover", { bubbles: true, cancelable: true, dataTransfer: data }));
      to.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: data }));
      from.dispatchEvent(new DragEvent("dragend", { bubbles: true, dataTransfer: data }));
    },
    ["Scalp", initialName],
  );
  await expect(tabs.getByRole("tab").first()).toHaveAttribute("aria-label", "Scalp");

  for (const [width, height] of [
    [1360, 760],
    [1920, 1080],
  ] as const) {
    await page.setViewportSize({ width, height });
    await page.screenshot({
      path: `docs/diagnostics/img/80.3-tabs-${width}x${height}.png`,
      fullPage: false,
    });
  }
  await page.setViewportSize({ width: 1440, height: 900 });

  // The saved layout restores on reload, including the active tab's view.
  await page.reload();
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
  const restoredTabs = page.getByTestId("topbar-row-1").getByRole("tablist", {
    name: "Workspace tabs",
  });
  await expect(restoredTabs.getByRole("tab")).toHaveCount(2);
  await expect(restoredTabs.getByRole("tab").first()).toHaveAttribute("aria-label", "Scalp");
  await expect(
    restoredTabs.getByRole("tab", { name: "Scalp", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(
    page.getByTestId("topbar-row-2").getByRole("button", { name: /^GBPUSD$/ }),
  ).toBeVisible();
  await expect(
    page.getByTestId("topbar-row-2").getByRole("button", { name: "Chart interval" }),
  ).toContainText("4h");

  // Lab keeps its own set of layouts.
  await switchMode(page, "Lab");
  await expect(page.getByTestId("workspace-lab")).toBeVisible({ timeout: 30_000 });
  const labTabs = page.getByTestId("topbar-row-1").getByRole("tablist", {
    name: "Workspace tabs",
  });
  await expect(labTabs.getByRole("tab")).toHaveCount(1);
  await expect(labTabs.getByRole("tab", { name: "Scalp", exact: true })).toHaveCount(0);
  await page.getByTestId("topbar-row-1").getByRole("button", { name: "New tab" }).click();
  await page
    .getByRole("menu", { name: "New tab layout" })
    .getByRole("menuitem", { name: "Single chart" })
    .click();
  await expect(labTabs.getByRole("tab")).toHaveCount(2);

  await switchMode(page, "Trading");
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
  const tradingTabs = page.getByTestId("topbar-row-1").getByRole("tablist", {
    name: "Workspace tabs",
  });
  await expect(tradingTabs.getByRole("tab")).toHaveCount(2);
  await expect(tradingTabs.getByRole("tab", { name: "Scalp", exact: true })).toBeVisible();
});

test("the search launcher browses assets, shows details and opens an instrument", async ({ page }) => {
  await login(page);
  await page.getByRole("button", { name: "Search", exact: true }).click();
  const launcher = page.getByRole("dialog", { name: "Search launcher" });
  await expect(launcher).toBeVisible();
  const tabs = launcher.getByRole("tablist", { name: "Categories" });
  await expect(tabs.getByRole("tab", { name: "All" })).toBeVisible();
  await expect(tabs.getByRole("tab", { name: "Forex" })).toBeVisible();
  await expect(tabs.getByRole("tab", { name: "Crypto" })).toBeVisible();
  await expect(tabs.getByRole("tab", { name: "Futures" })).toHaveCount(0);
  await expect(tabs.getByRole("tab", { name: "Equities" })).toHaveCount(0);

  const assets = launcher.getByRole("region", { name: "Assets" });
  await tabs.getByRole("tab", { name: "Crypto" }).click();
  await expect(assets.getByRole("option", { name: "BTCUSD" })).toBeVisible();
  await expect(assets.getByRole("option", { name: "EURUSD" })).toHaveCount(0);

  await tabs.getByRole("tab", { name: "All" }).click();
  const input = launcher.getByLabel("Search markets");
  await input.fill("gbp");
  await expect(assets.getByRole("option", { name: "GBPUSD" })).toBeVisible();
  const details = launcher.getByRole("region", { name: "Details" });
  await expect(details.getByText("GBP/USD")).toBeVisible();
  await expect(details.getByRole("button", { name: /OANDA/ })).toBeVisible();

  for (const [width, height] of [
    [1360, 760],
    [1920, 1080],
  ] as const) {
    await page.setViewportSize({ width, height });
    await page.screenshot({
      path: `docs/diagnostics/img/80.2-launcher-${width}x${height}.png`,
      fullPage: false,
    });
  }
  await page.setViewportSize({ width: 1440, height: 900 });

  await assets.getByRole("option", { name: "GBPUSD" }).click();
  await input.press("Enter");
  await expect(launcher).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^GBPUSD$/ })).toBeVisible();

  await page.keyboard.press("Control+k");
  await expect(launcher).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(launcher).toHaveCount(0);
});

test("the account menu opens every section and the sidebar pins a panel", async ({ page }) => {
  await login(page);
  const row1 = page.getByTestId("topbar-row-1");
  const row2 = page.getByTestId("topbar-row-2");
  await expect(row1.getByRole("button").last()).toHaveAttribute("aria-label", "Account menu");
  await expect(row1.getByRole("button", { name: "Settings", exact: true })).toHaveCount(0);
  await expect(row2.getByRole("button", { name: "Settings", exact: true })).toHaveCount(0);

  for (const [item, heading] of [
    ["Account settings", "Profile and security"],
    ["Trading accounts", "Trading accounts"],
    ["Data sources", "Sources"],
    ["Connections and tokens", "Tokens"],
    ["Scripts and agent requests", "Scripts"],
  ] as const) {
    await row1.getByRole("button", { name: "Account menu" }).click();
    await page
      .getByRole("menu", { name: "Account" })
      .getByRole("menuitem", { name: item, exact: true })
      .click();
    const dialog = page.getByRole("dialog", { name: "Settings" });
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole("heading", { name: heading, exact: true })).toBeVisible();
    await dialog.getByRole("button", { name: "Close" }).click();
    await expect(dialog).toHaveCount(0);
  }

  await row1.getByRole("button", { name: "Account menu" }).click();
  const account = page.getByRole("menu", { name: "Account" });
  await expect(account.getByLabel("Mode").locator("option")).toHaveText(["Dark", "Light", "System"]);
  expect(await account.getByLabel("Color theme").locator("option").count()).toBeGreaterThanOrEqual(4);
  await account.getByLabel("Mode").selectOption("light");
  await expect(page.locator("html")).toHaveClass(/\blight\b/);
  await account.getByLabel("Mode").selectOption("dark");
  await expect(page.locator("html")).not.toHaveClass(/\blight\b/);
  await account.getByRole("menuitem", { name: "Keyboard shortcuts", exact: true }).click();
  const hotkeys = page.getByRole("dialog", { name: "Hotkeys" });
  await expect(hotkeys).toBeVisible();
  await hotkeys.getByRole("button", { name: "Close hotkeys" }).click();
  await expect(hotkeys).toHaveCount(0);

  await row2.getByRole("button", { name: "Replay" }).click();
  const replay = page.getByRole("menu", { name: "Replay" });
  await expect(replay.getByRole("menuitem", { name: /Alerts/ })).toHaveCount(0);
  await page.keyboard.press("Escape");

  await row2.getByRole("button", { name: "Sidebar" }).click();
  const sidebar = page.getByRole("menu", { name: "Sidebar" });
  for (const section of ["Tools", "Lists", "News", "Yours", "Trading"]) {
    await expect(sidebar.getByText(section, { exact: true }).first()).toBeVisible();
  }
  const alerts = sidebar.getByRole("menuitem", { name: "Alerts", exact: true });
  await expect(alerts).toContainText("Alt+Shift+A");
  await sidebar.getByRole("button", { name: "Pin Watchlist", exact: true }).click();
  await sidebar.getByRole("menuitem", { name: "Watchlist", exact: true }).click();
  const panel = page.getByTestId("right-panel");
  await expect(panel.getByRole("heading", { name: "Watchlist", exact: true })).toBeVisible();
  await page.mouse.click(500, 300);
  await expect(panel.getByRole("heading", { name: "Watchlist", exact: true })).toBeVisible();

  await row2.getByRole("button", { name: "Sidebar" }).click();
  await page
    .getByRole("menu", { name: "Sidebar" })
    .getByRole("button", { name: "Unpin Watchlist", exact: true })
    .click();
  await page.keyboard.press("Escape");
  await page.mouse.click(500, 300);
  await expect(panel.getByRole("heading", { name: "Watchlist", exact: true })).toHaveCount(0);
  await expect(page.getByTestId("order-form")).toBeVisible();

  await row1.getByRole("button", { name: "Account menu" }).click();
  await page
    .getByRole("menu", { name: "Account" })
    .getByRole("menuitem", { name: "Sign out", exact: true })
    .click();
  await expect(page.locator("#ocd-password")).toBeVisible({ timeout: 30_000 });
  await login(page);
});

test("the mode switcher changes workspace, hash and survives reload", async ({ page }) => {
  await login(page);
  const toolbar = page.getByTestId("terminal-toolbar");
  await toolbar.getByRole("button", { name: "Mode: Trading" }).click();
  const modeMenu = page.getByRole("menu", { name: "Mode" });
  await expect(modeMenu.getByRole("menuitem")).toHaveCount(3);
  for (const name of ["Trading", "Lab", "Journal"]) {
    await expect(modeMenu.getByRole("menuitem", { name, exact: true })).toBeVisible();
  }
  await expect(modeMenu.getByRole("menuitem", { name: "Settings", exact: true })).toHaveCount(0);
  await modeMenu.getByRole("menuitem", { name: "Lab", exact: true }).click();
  await expect(page).toHaveURL(/#lab$/);
  await expect(page.getByText(/No lab accounts yet/)).toBeVisible({ timeout: 30_000 });
  await expect(page.getByRole("heading", { name: "Experiments" })).toBeVisible();
  await expect(toolbar.getByRole("button", { name: "Mode: Lab" })).toBeVisible();
  await page.reload();
  await expect(page.getByText(/No lab accounts yet/)).toBeVisible({ timeout: 60_000 });
  await expect(page).toHaveURL(/#lab$/);

  await switchMode(page, "Journal");
  await expect(page).toHaveURL(/#journal$/);
  await expect(page.getByLabel("Account", { exact: true })).toBeVisible({ timeout: 30_000 });
  await expect(toolbar.getByRole("button", { name: "Mode: Journal" })).toBeVisible();

  await switchMode(page, "Trading");
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 30_000 });
  await expect(page).toHaveURL(/#trading$/);
  await page.keyboard.press("Alt+2");
  await expect(page).toHaveURL(/#lab$/);
  await switchMode(page, "Trading");
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 30_000 });
});

test("80.5 lab works from the first click (gate)", async ({ page }) => {
  // Cold Vite compilation plus the chart/drawing layers on first open.
  test.setTimeout(360_000);
  await login(page);
  await switchMode(page, "Lab");
  await expect(page.getByTestId("workspace-lab")).toBeVisible({ timeout: 30_000 });

  // The chart opens on the preferred source symbol, and the screen says so.
  await expect(
    page.getByTestId("topbar-row-2").getByRole("button", { name: /^EURUSD$/ }),
  ).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText("No lab accounts yet.")).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText("Chart symbol: EURUSD")).toBeVisible();

  // An empty Lab carries a prefilled inline form; one click creates the account.
  const createForm = page.getByRole("form", { name: "New lab account" });
  await expect(createForm.getByLabel("Name")).toHaveValue("Paper lab");
  await expect(createForm.getByLabel("Starting balance")).toHaveValue("10000");
  await expect(createForm.getByLabel("Currency")).toHaveValue("USD");
  await createForm.getByRole("button", { name: "New lab account" }).click();
  const selector = page.getByLabel("Lab account selector");
  await expect(selector).toBeVisible({ timeout: 30_000 });
  await expect(selector).toContainText("Paper lab");
  await expect(page.getByRole("form", { name: "Lab order ticket" })).toBeVisible({
    timeout: 30_000,
  });
  const labId = await selector.inputValue();

  // The replay control is visible and starts at the chosen date.
  const replay = page.getByRole("region", { name: "Lab replay" });
  await expect(replay).toBeVisible({ timeout: 30_000 });
  await expect(replay.getByLabel("Start replay")).toBeEnabled();
  await replay.getByLabel("Replay start date").click();
  await replay.getByLabel("Session date").fill("2026-01-02");
  await replay.getByLabel("Start replay").click();
  await expect(replay.getByLabel("Exit replay")).toBeEnabled({ timeout: 60_000 });
  await expect(replay.getByLabel("Replay position")).toBeVisible({ timeout: 60_000 });
  await expect
    .poll(
      () =>
        page.evaluate(async (account) => {
          const response = await fetch(`/api/replay/sessions?accountId=${account}`, {
            credentials: "same-origin",
          });
          const rows = (await response.json()) as Array<{
            status: string;
            lastPrice: number | null;
            sessionDate: string;
          }>;
          return (
            rows.find((row) => row.status === "active" && row.sessionDate === "2026-01-02")
              ?.lastPrice ?? null
          );
        }, labId),
      { timeout: 60_000 },
    )
    .not.toBeNull();
  await replay.getByLabel("Pause replay").click();
  await expect(replay.getByLabel("Resume replay")).toBeVisible({ timeout: 30_000 });

  // Open a paper trade by hand with the chart's position tool.
  const chart = page.locator("[data-chart-surface]").first();
  const box = await chart.boundingBox();
  expect(box).not.toBeNull();
  await page.getByRole("button", { name: "Long Position", exact: true }).click();
  const x = box!.x + box!.width * 0.5;
  const y = box!.y + box!.height * 0.5;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 40, y - 50, { steps: 8 });
  await page.mouse.up();
  const useAsTrade = page.getByRole("button", { name: "Use as trade" });
  await expect(useAsTrade).toBeVisible({ timeout: 30_000 });
  await useAsTrade.click();
  await labTab(page, "Orders");
  await expect(
    page.getByRole("table", { name: "Orders" }).getByText("EURUSD"),
  ).toBeVisible({ timeout: 30_000 });

  // Move the cursor three hours on; the sine bars fill it and hit SL or TP.
  const range = replay.getByLabel("Replay position");
  await range.evaluate((element) => {
    const input = element as HTMLInputElement;
    const min = Number(input.min);
    const max = Number(input.max);
    const next = Math.min(max, min + 3 * 60 * 60 * 1000);
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setter.call(input, String(next));
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
  });

  await labTab(page, "History");
  const history = page.getByRole("table", { name: "Lab history" });
  const row = history.locator("tbody tr").filter({ hasText: "EURUSD" }).first();
  await expect(row).toBeVisible({ timeout: 60_000 });
  await expect
    .poll(
      async () => {
        const cells = await row.locator("td").allTextContents();
        return (cells[7] ?? "").trim();
      },
      { timeout: 60_000 },
    )
    .toMatch(/^[-+]?(?!0\.00$)\d+\.\d{2}$/);

  // Clicking the closed trade opens it on the chart.
  await row.click();
  await expect(page.locator("[data-chart-surface][data-lab-trade]")).toHaveCount(1, {
    timeout: 30_000,
  });
});

test("the Lab workspace has its own accounts, order flow and history", async ({ page }) => {
  await login(page);
  const labLabel = `E2E lab ${RUN}`;
  const brokerLabel = `E2E broker lab ${RUN}`;
  const labId = await createPaperAccount(page, labLabel);
  await createFixtureAccount(page, brokerLabel);

  // Pick a symbol no Terminal fill in this run used yet, so the Terminal
  // history check below is unambiguous.
  await selectInstrument(page, "GBPUSD");

  await openLabAccount(page, labId);
  // Lab opens on its own first-run default; pick the same probe symbol here.
  await selectInstrument(page, "GBPUSD");
  const selector = page.getByLabel("Lab account selector");
  const options = await selector.locator("option").allTextContents();
  expect(options).toContain(labLabel);
  expect(options.join(" ")).not.toContain(brokerLabel);

  const ticket = page.getByRole("form", { name: "Lab order ticket" });
  await expect(ticket).toBeVisible({ timeout: 30_000 });
  await ticket.getByLabel("Lab order lots").fill("0.1");
  await ticket.getByRole("button", { name: "Place lab order" }).click();
  await labTab(page, "History");
  await expect(page.getByRole("table", { name: "Lab history" }).getByText("GBPUSD")).toBeVisible({
    timeout: 30_000,
  });
  await labTab(page, "Positions");
  await expect(page.getByRole("table", { name: "Open positions" }).getByText("GBPUSD")).toBeVisible({
    timeout: 30_000,
  });

  await switchMode(page, "Trading");
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
  await expect(page.getByTestId("order-form")).not.toContainText(labLabel);
  const bottom = page.getByTestId("bottom-panel");
  await bottom.getByRole("button", { name: "History" }).click();
  await expect(bottom).not.toContainText("GBPUSD");
});

test("a replay session records paper trades, keeps them on exit and discards them", async ({ page }) => {
  await login(page);
  const labLabel = `E2E replay lab ${RUN}`;
  const labId = await createPaperAccount(page, labLabel);
  await openLabAccount(page, labId);

  const replay = page.getByRole("region", { name: "Lab replay" });
  await replay.getByLabel("Replay start date").click();
  await replay.getByLabel("Session date").fill("2026-01-02");
  await replay.getByLabel("Start replay").click();
  await expect(replay.getByLabel("Exit replay")).toBeEnabled({ timeout: 60_000 });

  // The session exists on the server with bars revealed and the order uses
  // replay time.
  await expect
    .poll(
      () =>
        page.evaluate(async (account) => {
          const response = await fetch(`/api/replay/sessions?accountId=${account}`, {
            credentials: "same-origin",
          });
          const rows = (await response.json()) as Array<{
            status: string;
            lastPrice: number | null;
            sessionDate: string;
          }>;
          return rows.find((row) => row.status === "active" && row.sessionDate === "2026-01-02")
            ?.lastPrice ?? null;
        }, labId),
      { timeout: 60_000 },
    )
    .not.toBeNull();

  const ticket = page.getByRole("form", { name: "Lab order ticket" });
  await ticket.getByLabel("Lab order lots").fill("0.1");
  await ticket.getByRole("button", { name: "Place lab order" }).click();
  await labTab(page, "History");
  const history = page.getByRole("table", { name: "Lab history" });
  await expect(history.getByText("EURUSD")).toBeVisible({ timeout: 30_000 });
  // Replay time is the replayed bar's time, not today's wall clock.
  await expect(history).toContainText(/2026-01-0[12] \d\d:\d\d/);

  await labTab(page, "Sessions");
  const sessions = page.getByRole("region", { name: "Replay sessions" });
  await expect(sessions.getByText("2026-01-02")).toBeVisible({ timeout: 30_000 });
  await replay.getByLabel("Exit replay").click();
  await expect(replay.getByLabel("Start replay")).toBeVisible({ timeout: 30_000 });

  await page.reload();
  await expect(page.locator("body")).toContainText("Lab", { timeout: 60_000 });
  await labTab(page, "History");
  await expect(page.getByRole("table", { name: "Lab history" }).getByText("EURUSD")).toBeVisible({
    timeout: 60_000,
  });

  await labTab(page, "Sessions");
  page.once("dialog", (dialog) => void dialog.accept());
  await page.getByRole("button", { name: "Discard session" }).click();
  await labTab(page, "History");
  await expect(page.getByRole("table", { name: "Lab history" }).getByText("EURUSD")).toHaveCount(0, {
    timeout: 30_000,
  });
  await labTab(page, "Sessions");
  await expect(page.getByRole("region", { name: "Replay sessions" })).toHaveCount(0);
});

test("a lab account screen keeps notes, tags and opens a trade on the chart", async ({ page }) => {
  await login(page);
  const labLabel = `E2E lab screen ${RUN}`;
  const labId = await createPaperAccount(page, labLabel);
  await openLabAccount(page, labId);
  const ticket = page.getByRole("form", { name: "Lab order ticket" });

  await page.getByLabel("Add account tag").fill("swing");
  await page.getByLabel("Add account tag").press("Enter");
  await expect(page.getByRole("button", { name: "Remove tag swing" })).toBeVisible({
    timeout: 30_000,
  });

  await page.getByLabel("New account note").fill("looked at the London open");
  await page.getByRole("button", { name: "Add note" }).click();
  await expect(page.getByText("looked at the London open")).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText("P&L").first()).toBeVisible();
  await labTab(page, "Statistics");
  await expect(page.getByText("Profit factor")).toBeVisible();
  await expect(page.getByText("Max DD")).toBeVisible();

  await ticket.getByLabel("Lab order lots").fill("0.1");
  await ticket.getByRole("button", { name: "Place lab order" }).click();
  await labTab(page, "History");
  const history = page.getByRole("table", { name: "Lab history" });
  await expect(history.getByText("EURUSD")).toBeVisible({ timeout: 30_000 });
  await history.getByText("EURUSD").click();
  await expect(page.locator("[data-chart-surface][data-lab-trade]")).toHaveCount(1, {
    timeout: 30_000,
  });

  await page.reload();
  await expect(page.getByLabel("Lab account selector")).toBeVisible({ timeout: 60_000 });
  await expect(page.getByLabel("Lab account selector")).toHaveValue(labId);
  await expect(page.getByText("looked at the London open")).toBeVisible({ timeout: 30_000 });
  await expect(page.getByRole("button", { name: "Remove tag swing" })).toBeVisible();
  await labTab(page, "History");
  await expect(page.getByRole("table", { name: "Lab history" }).getByText("EURUSD")).toBeVisible();
});

test("the lab position tool opens a paper trade and stays off a broker account", async ({ page }) => {
  await login(page);
  const labLabel = `E2E pos lab ${RUN}`;
  const labId = await createPaperAccount(page, labLabel);
  const brokerId = await createFixtureAccount(page, `E2E pos broker ${RUN}`);

  const drawing = JSON.stringify([
    {
      id: "e2e-lab-position",
      type: "position",
      side: "long",
      color: "#089981",
      price: 1.05,
      stopPrice: 1.04,
      targetPrice: 1.2,
      riskPct: 1,
    },
  ]);
  const put = await page.evaluate(async (value) => {
    const response = await fetch("/api/kv/oc_drawings_EURUSD", {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ value }),
      credentials: "same-origin",
    });
    return { status: response.status, text: await response.text() };
  }, drawing);
  expect(put.status, put.text).toBe(200);
  await page.reload();
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });

  await openLabAccount(page, labId);

  // Use as trade arms a working limit at the tool's entry.
  await page.evaluate(() => {
    window.dispatchEvent(
      new CustomEvent("oc-lab-position-action", {
        detail: { drawingId: "e2e-lab-position", mode: "arm" },
      }),
    );
  });
  await labTab(page, "Orders");
  const orders = page.getByRole("table", { name: "Orders" });
  await expect(orders.getByText("EURUSD")).toBeVisible({ timeout: 30_000 });
  await expect(orders.getByText("limit")).toBeVisible();

  // Fill now sends a market order into the lab account and opens a position.
  await page.evaluate(() => {
    window.dispatchEvent(
      new CustomEvent("oc-lab-position-action", {
        detail: { drawingId: "e2e-lab-position", mode: "fillNow" },
      }),
    );
  });
  await labTab(page, "Positions");
  const positions = page.getByRole("table", { name: "Open positions" });
  await expect(positions.getByText("EURUSD")).toBeVisible({ timeout: 30_000 });

  const brokerTrades = await page.evaluate(async (account) => {
    const response = await fetch(`/api/journal/trades?accounts=${account}`, {
      credentials: "same-origin",
    });
    return (await response.json()) as { total: number };
  }, brokerId);
  expect(brokerTrades.total).toBe(0);
});

test("81.1 lab frame, pins, panels dropdown, resizable edges and layout choice", async ({ page }) => {
  test.setTimeout(360_000);
  await login(page);
  const labId = await createPaperAccount(page, `E2E frame lab ${RUN}`);
  await openLabAccount(page, labId);

  const sidebar = page.getByTestId("lab-sidebar");
  await expect(sidebar).toBeVisible();
  expect(await sidebar.locator("table").count()).toBe(0);
  for (const [width, height] of [
    [1360, 760],
    [1920, 1080],
  ] as const) {
    await page.setViewportSize({ width, height });
    const ratio = await page.evaluate(() => {
      const surface = document.querySelector("[data-chart-surface]")?.getBoundingClientRect();
      return surface ? surface.width / window.innerWidth : 0;
    });
    expect(ratio, `${width}: Lab chart keeps the stage`).toBeGreaterThanOrEqual(0.66);
    await page.screenshot({
      path: `docs/diagnostics/img/81.1-lab-${width}x${height}.png`,
      fullPage: false,
    });
  }
  await page.setViewportSize({ width: 1440, height: 900 });

  // Pins survive a reload.
  await page.getByRole("button", { name: "Unpin drawing rail" }).click();
  await expect(page.getByRole("button", { name: "Pin drawing rail" })).toBeVisible();
  await page.getByRole("button", { name: "Unpin replay bar" }).click();
  await expect(page.getByRole("button", { name: "Pin replay bar" })).toBeVisible();
  await page.reload();
  await expect(page.getByTestId("workspace-lab")).toBeVisible({ timeout: 60_000 });
  await expect(page.getByRole("button", { name: "Pin drawing rail" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Pin replay bar" })).toBeVisible();

  // A panel toggles from the Sidebar menu and disappears again.
  const row2 = page.getByTestId("topbar-row-2");
  await row2.getByRole("button", { name: "Sidebar" }).click();
  const menu = page.getByRole("menu", { name: "Sidebar" });
  const watch = menu.getByRole("menuitemcheckbox", { name: "Watchlist" });
  await expect(watch).toHaveAttribute("aria-checked", "false");
  await watch.click();
  await expect(page.locator('[data-lab-panel="watchlist"]')).toBeVisible();
  await watch.click();
  await expect(page.locator('[data-lab-panel="watchlist"]')).toHaveCount(0);
  await page.keyboard.press("Escape");

  // Drag the sidebar edge to zero, double click to reopen.
  const sidebarHandle = page.getByRole("separator", { name: "Resize lab sidebar" });
  const sideBox = await sidebarHandle.boundingBox();
  expect(sideBox).not.toBeNull();
  await page.mouse.move(sideBox!.x + sideBox!.width / 2, sideBox!.y + sideBox!.height / 2);
  await page.mouse.down();
  await page.mouse.move(sideBox!.x + 420, sideBox!.y + sideBox!.height / 2, { steps: 8 });
  await page.mouse.up();
  await expect(page.getByTestId("lab-sidebar")).toHaveCount(0);
  await sidebarHandle.dblclick();
  await expect(page.getByTestId("lab-sidebar")).toBeVisible();

  // Drag the bottom panel edge to zero; its tabs reopen it.
  const bottomHandle = page.getByRole("separator", { name: "Resize lab bottom panel" });
  const bottomBox = await bottomHandle.boundingBox();
  expect(bottomBox).not.toBeNull();
  await page.mouse.move(
    bottomBox!.x + bottomBox!.width / 2,
    bottomBox!.y + bottomBox!.height / 2,
  );
  await page.mouse.down();
  await page.mouse.move(
    bottomBox!.x + bottomBox!.width / 2,
    bottomBox!.y + 420,
    { steps: 8 },
  );
  await page.mouse.up();
  await expect(page.getByTestId("lab-bottom-panel")).toHaveAttribute("data-collapsed", "true");
  await labTab(page, "Orders");
  await expect(page.getByTestId("lab-bottom-panel")).toHaveAttribute("data-collapsed", "false");

  // "+" offers layout choices and opens a tab with the chosen one.
  const tabs = page.getByTestId("topbar-row-1").getByRole("tablist", {
    name: "Workspace tabs",
  });
  const before = await tabs.getByRole("tab").count();
  await page.getByTestId("topbar-row-1").getByRole("button", { name: "New tab" }).click();
  await page
    .getByRole("menu", { name: "New tab layout" })
    .getByRole("menuitem", { name: "Two charts side by side" })
    .click();
  await expect(tabs.getByRole("tab")).toHaveCount(before + 1);
  await expect(page.locator("[data-chart-surface]")).toHaveCount(2);
});

test("81.2 random day starts at a session open with 300 bars of history", async ({ page }) => {
  test.setTimeout(360_000);
  await login(page);
  const labId = await createPaperAccount(page, `E2E random lab ${RUN}`);
  await openLabAccount(page, labId);
  const replay = page.getByRole("region", { name: "Lab replay" });

  // Read the loaded end date, then configure random day.
  await replay.getByLabel("Replay start date").click();
  const endDate = await replay.getByLabel("Session date").inputValue();
  await replay.getByLabel("Replay start date").click();
  await replay.getByRole("button", { name: "Random day settings" }).click();
  const options = page.getByRole("dialog", { name: "Random day options" });
  await options.getByLabel("Start at").selectOption("london");
  await expect(options.getByLabel("Weekdays only")).toBeChecked();
  await options.getByLabel("Range").selectOption("1y");
  await page.mouse.click(20, 320);

  // The same weekday enumeration as the app: one winter and one summer target.
  const dates: string[] = [];
  const addDays = (date: string, days: number) => {
    const [year, month, day] = date.split("-").map(Number);
    return new Date(Date.UTC(year!, month! - 1, day! + days)).toISOString().slice(0, 10);
  };
  const from = addDays(endDate, -365);
  for (let date = from; date <= endDate; date = addDays(date, 1)) {
    const day = new Date(`${date}T00:00:00Z`).getUTCDay();
    if (day !== 0 && day !== 6) dates.push(date);
  }
  const winterDate = dates.find((date) => [0, 1].includes(Number(date.slice(5, 7))))!;
  const summerDate = dates.find((date) => [6, 7].includes(Number(date.slice(5, 7))))!;
  expect(winterDate).toBeTruthy();
  expect(summerDate).toBeTruthy();
  const winterSeed = (dates.indexOf(winterDate) + 0.5) / dates.length;
  const summerSeed = (dates.indexOf(summerDate) + 0.5) / dates.length;

  const activeSession = () =>
    page.evaluate(async (account) => {
      const response = await fetch(`/api/replay/sessions?accountId=${account}`, {
        credentials: "same-origin",
      });
      const rows = (await response.json()) as Array<{
        status: string;
        sessionDate: string;
        cursorTimestamp: number | null;
      }>;
      return rows.find((row) => row.status === "active") ?? null;
    }, labId);

  for (const [target, seed, utcHour] of [
    [winterDate, winterSeed, 8],
    [summerDate, summerSeed, 7],
  ] as const) {
    await page.evaluate((value) => {
      Math.random = () => value;
    }, seed);
    await replay.getByRole("button", { name: "Random day", exact: true }).click();
    await expect
      .poll(async () => (await activeSession())?.sessionDate ?? null, { timeout: 60_000 })
      .toBe(target);
    const session = await activeSession();
    const openMs = Date.UTC(
      Number(target.slice(0, 4)),
      Number(target.slice(5, 7)) - 1,
      Number(target.slice(8, 10)),
      utcHour,
    );
    expect(session?.cursorTimestamp).toBe(openMs);
    // 08:00 in London, both sides of DST.
    const london = new Intl.DateTimeFormat("en-GB", {
      timeZone: "Europe/London",
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    }).format(new Date(session!.cursorTimestamp!));
    expect(london).toBe("08:00");
    const day = new Date(`${target}T00:00:00Z`).getUTCDay();
    expect(day, `${target} is a weekday`).not.toBe(0);
    expect(day).not.toBe(6);
    await expect.poll(
      async () =>
        Number(
          await page.locator("[data-chart-surface]").first().getAttribute("data-replay-bars-left"),
        ),
      { timeout: 60_000 },
    ).toBeGreaterThanOrEqual(300);
    await expect(replay.getByLabel("Replay start date")).toContainText(target);
    await expect(replay.getByTestId("replay-cursor-time")).toContainText(target);
  }

  for (const [width, height] of [
    [1360, 760],
    [1920, 1080],
  ] as const) {
    await page.setViewportSize({ width, height });
    await page.screenshot({
      path: `docs/diagnostics/img/81.2-replay-${width}x${height}.png`,
      fullPage: false,
    });
  }
  await page.setViewportSize({ width: 1440, height: 900 });

  // Too little stored history says how many bars there are.
  await replay.getByLabel("Exit replay").click();
  await expect(replay.getByLabel("Start replay")).toBeVisible({ timeout: 30_000 });
  await replay.getByLabel("Replay start date").click();
  await replay.getByLabel("Session date").fill("2023-11-15");
  await replay.getByLabel("Start replay").click();
  const short = replay.locator("[data-replay-short-history]");
  await expect(short).toBeVisible({ timeout: 60_000 });
  await expect(short).toContainText(/Only \d+ bars of history/);
});

test("the kill switch shows a red glyph in the top bar", async ({ page }) => {
  await login(page);
  await unlockTrading(page);
  await page.reload();
  await expect(page.locator("[data-chart-surface]")).toBeVisible({ timeout: 60_000 });
  const orderForm = page.getByTestId("order-form");
  await expect(orderForm.getByRole("button", { name: "Trading unlocked" })).toBeVisible({
    timeout: 30_000,
  });
  await orderForm.getByRole("button", { name: "Trading unlocked" }).click();
  await page.getByRole("menuitem", { name: "Kill switch" }).click();
  await expect(orderForm.getByRole("button", { name: "Kill switch on" })).toBeVisible({
    timeout: 30_000,
  });
  const toolbar = page.getByTestId("terminal-toolbar");
  await expect(toolbar.getByRole("button", { name: "Kill switch on" })).toBeVisible();
  await expect(toolbar).not.toContainText("Trading unlocked");
  await expect(toolbar).not.toContainText("Trading locked");
});
