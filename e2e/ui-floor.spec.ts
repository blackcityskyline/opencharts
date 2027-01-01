// 61.3 — the size floor, as a ratchet. The counter is proved on a fixture page
// here and then run over the screens of the 33.1 audit at both the desktop and
// the narrow size; `docs/diagnostics/ui-floor.json` holds the last measured
// numbers and a screen that gets worse fails this spec.
import { readFileSync, writeFileSync } from "node:fs";

import { expect, test } from "./support/fixtures.ts";
import { openSymbolPicker, waitForTerminal } from "./support/app.ts";
import { countUiFloor, type UiFloorCounts } from "./support/ui-floor.ts";
import type { Page } from "@playwright/test";

const FLOOR = "docs/diagnostics/ui-floor.json";
/** Mouse needs 24 px; a finger needs 40. */
const VIEWPORTS = [
  { id: "1440", width: 1440, height: 900, minTarget: 24 },
  { id: "390", width: 390, height: 844, minTarget: 40 },
] as const;

interface FloorFile {
  note: string;
  minTextPx: number;
  touchMinTargetPx: number;
  mouseMinTargetPx: number;
  screens: Record<string, UiFloorCounts>;
}

function readFloor(): FloorFile {
  return JSON.parse(readFileSync(FLOOR, "utf8")) as FloorFile;
}

/** The toolbar's indicator button; the legend has its own "Collapse indicators". */
const indicatorsButton = (page: Page) =>
  page.getByTestId("terminal-toolbar").getByRole("button", { name: "Indicators and templates" });

/** Turn one indicator on through the toolbar menu, reopening it when it closed. */
async function toggleIndicator(page: Page, label: RegExp): Promise<void> {
  const item = page.getByRole("button", { name: label }).first();
  if (!(await item.isVisible())) await indicatorsButton(page).click();
  await item.click();
}

/** The legend over the chart, not the same label inside the add menu. */
const legend = (page: Page) => page.locator("[data-indicator-legends]");

/** The screens of the 33.1 audit, in the order that keeps the state cheap. */
async function recordScreens(
  page: Page,
  viewport: (typeof VIEWPORTS)[number],
  out: Record<string, UiFloorCounts>,
): Promise<void> {
  const record = async (screen: string) => {
    out[`${viewport.id}/${screen}`] = await page.evaluate(countUiFloor, {
      minTarget: viewport.minTarget,
    });
  };

  await waitForTerminal(page);
  await record("01-empty");

  // The tool row (indicators, drawings, templates) is `min-[900px]`, so a phone
  // has no way to place an indicator and screens 02, 04, 05 and 07 do not
  // exist there. That gap is measured by the fact they are absent, not skipped
  // silently: the narrow pass records the four screens it can reach.
  const hasTools = viewport.width >= 900;

  if (hasTools) {
    // 02: a moving average on the chart and RSI in its own pane.
    await toggleIndicator(page, /Simple Moving Average/);
    await toggleIndicator(page, /Relative Strength Index/);
    // The add menu stays open until its button is pressed again; Escape does not
    // close it. Left open it would swallow the legend clicks below.
    await indicatorsButton(page).click();
    await expect(page.getByRole("button", { name: /Exponential Moving Average/ })).toHaveCount(0);
    await expect(legend(page).getByRole("button", { name: "Relative Strength Index" })).toBeVisible();
    await record("02-chart-indicators");

    // 04: the settings panel of the moving average, opened from the legend.
    await legend(page).getByRole("button", { name: "Simple Moving Average" }).click();
    const closeSettings = page.getByRole("button", { name: "Close indicator settings" });
    await expect(closeSettings).toBeVisible();
    await record("04-indicator-settings");
    await closeSettings.click();
    await expect(page.locator("[data-indicator-settings]")).toHaveCount(0);

    // 05: "Add alert" for the same indicator, from the legend's row menu.
    await legend(page).getByRole("button", { name: "Simple Moving Average" }).hover();
    await legend(page).getByRole("button", { name: "More" }).click();
    await page.getByRole("button", { name: "Add alert…" }).first().click();
    // The legend's own modal is a plain card, not a `role=dialog`; its title is the anchor.
    const addAlert = page.getByRole("heading", { name: /^Add alert/ });
    await expect(addAlert).toBeVisible();
    await record("05-add-alert");
    await page.keyboard.press("Escape");
    await expect(addAlert).toHaveCount(0);
  }

  // 03: the symbol picker over an otherwise unchanged terminal.
  await openSymbolPicker(page);
  await record("03-symbol-search");
  await page.keyboard.press("Escape");
  await expect(page.getByPlaceholder("Search symbols...").filter({ visible: true })).toHaveCount(0);

  // 06: the watchlist — the side panel on desktop, the drawer on a phone.
  if (viewport.width < 768) {
    await page.getByLabel("Watchlist").click();
    await expect(page.getByTestId("watchlist-drawer")).toBeVisible();
  } else {
    await page.getByRole("button", { name: "Watchlist" }).first().click();
    await expect(page.getByRole("heading", { name: /^(Markets|Watchlist)$/ })).toBeVisible();
  }
  await record("06-watchlist");

  if (hasTools) {
    // 07: a script instance, added like any other indicator.
    await toggleIndicator(page, /^Script\b/);
    await expect(legend(page).getByRole("button", { name: /^Script\b/ })).toBeVisible();
    await record("07-script");
  }

  // 08: the chart settings dialog.
  await page.evaluate(() => window.dispatchEvent(new Event("oc:open-chart-settings")));
  await expect(page.getByText("Chart theme")).toBeVisible();
  await record("08-chart-settings");
}

test.describe("UI floor (61.3)", () => {
  test("the counter counts a fixture page the way the audit defined it", async ({ page }) => {
    await page.setContent(`
      <button style="height:30px;width:60px">big</button>
      <button style="height:20px;width:60px">small</button>
      <button style="height:10px;width:60px;display:none">hidden</button>
      <span style="font-size:12px">twelve</span>
      <span style="font-size:10px">ten</span>
      <span style="font-size:10px;position:absolute;top:-50px">offscreen</span>
    `);
    expect(await page.evaluate(countUiFloor)).toEqual({
      targets: 2,
      smallTargets: 1,
      smallText: 1,
    });
    expect(await page.evaluate(countUiFloor, { minTarget: 40 })).toEqual({
      targets: 2,
      smallTargets: 2,
      smallText: 1,
    });
  });

  test("no measured screen gets worse than the stored numbers", async ({ page, hl }) => {
    const floor = readFloor();
    expect(floor.minTextPx).toBe(12);
    expect(floor.mouseMinTargetPx).toBe(24);
    expect(floor.touchMinTargetPx).toBe(40);

    const measured: Record<string, UiFloorCounts> = {};
    for (const viewport of VIEWPORTS) {
      await page.setViewportSize({ width: viewport.width, height: viewport.height });
      await hl.open();
      await recordScreens(page, viewport, measured);
    }

    if (process.env.UPDATE_UI_FLOOR === "1") {
      floor.screens = { ...floor.screens, ...measured };
      writeFileSync(FLOOR, `${JSON.stringify(floor, null, 2)}\n`);
    }

    for (const [name, counts] of Object.entries(measured)) {
      const before = floor.screens[name];
      expect(before, `${name} is missing from ${FLOOR}`).toBeDefined();
      expect(counts.targets, `${name}: targets`).toBeGreaterThan(0);
      expect(counts.smallTargets, `${name}: targets below the floor`).toBeLessThanOrEqual(
        before!.smallTargets,
      );
      expect(counts.smallText, `${name}: text below the floor`).toBeLessThanOrEqual(
        before!.smallText,
      );
    }
  });
});
