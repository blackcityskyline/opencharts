// 61.2 — panels hide, the chart stays. Every region has a `ui.panel.*` command
// and a persisted state; `Shift+Z` (the `ui.zen` command) hides the chrome and
// puts it back; below the desktop breakpoint the watchlist opens as a drawer.
import { expect, test } from "./support/fixtures.ts";
import { waitForTerminal } from "./support/app.ts";
import type { Page } from "@playwright/test";

const toolbar = (page: Page) => page.getByTestId("terminal-toolbar");
const bottomPanel = (page: Page) => page.getByTestId("bottom-panel");
const orderForm = (page: Page) => page.getByTestId("order-form");
const legend = (page: Page) => page.getByTestId("ohlc-change");

async function runCommand(page: Page, title: string): Promise<void> {
  await page.keyboard.press("Control+k");
  const palette = page.getByRole("dialog", { name: "Search launcher" });
  await expect(palette).toBeVisible();
  await palette.getByLabel("Search markets").fill(title);
  await page.keyboard.press("Enter");
  await expect(palette).toHaveCount(0);
}

test.describe("hideable panels (61.2)", () => {
  test("zen hides the chrome, keeps the chart, and restores on a second press", async ({
    page,
    hl,
  }) => {
    await hl.open();
    await waitForTerminal(page);
    await expect(toolbar(page)).toBeVisible();
    await expect(bottomPanel(page)).toBeVisible();
    await expect(orderForm(page)).toBeVisible();
    await expect(legend(page)).toBeVisible();

    await page.keyboard.press("Shift+Z");
    await expect(toolbar(page)).toHaveCount(0);
    await expect(bottomPanel(page)).toHaveCount(0);
    await expect(orderForm(page)).toHaveCount(0);
    await expect(legend(page)).toHaveCount(0);
    // The chart itself is still there and still painted.
    await expect(page.locator("canvas").first()).toBeVisible();

    await page.keyboard.press("Shift+Z");
    await expect(toolbar(page)).toBeVisible();
    await expect(bottomPanel(page)).toBeVisible();
    await expect(orderForm(page)).toBeVisible();
    await expect(legend(page)).toBeVisible();
  });

  test("a hidden panel stays hidden after a reload", async ({ page, hl }) => {
    await hl.open();
    await waitForTerminal(page);
    await expect(bottomPanel(page)).toBeVisible();

    await runCommand(page, "Toggle bottom panel");
    await expect(bottomPanel(page)).toHaveCount(0);

    await page.reload();
    await waitForTerminal(page);
    await expect(bottomPanel(page)).toHaveCount(0);
    await expect(toolbar(page)).toBeVisible();

    // And the command puts it back.
    await runCommand(page, "Toggle bottom panel");
    await expect(bottomPanel(page)).toBeVisible();
  });

  test("below the desktop breakpoint the watchlist opens as a drawer", async ({ page, hl }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await hl.open();
    await waitForTerminal(page);
    // The side panel is desktop-only, so the watchlist needs the drawer.
    await expect(orderForm(page)).toHaveCount(0);

    await page.getByRole("button", { name: "Watchlist" }).click();
    const drawer = page.getByTestId("watchlist-drawer");
    await expect(drawer).toBeVisible();
    await expect(drawer.getByText("BTC").first()).toBeVisible();

    await drawer.getByRole("button", { name: "Close watchlist" }).click();
    await expect(drawer).toHaveCount(0);
  });
});
