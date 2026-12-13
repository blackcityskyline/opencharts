// 61.1 — the neutral default and the theme pair. The order bar and the price
// legend both read `--buy`/`--sell`: one neutral grey by default, the theme's
// own long/short pair when it declares one.
import { expect, test } from "./support/fixtures.ts";
import { connectAndSetup, selectSymbol, waitForTerminal } from "./support/app.ts";
import type { Locator, Page } from "@playwright/test";

const buyButton = (page: Page) =>
  page.getByRole("button", { name: /^Buy\b/ }).filter({ visible: true }).last();

const legendChange = (page: Page) => page.getByTestId("ohlc-change");

/** The computed value of one CSS property, as the browser spells it. */
function computed(locator: Locator, property: "background-color" | "color"): Promise<string> {
  return locator.evaluate(
    (element, name) => getComputedStyle(element).getPropertyValue(name),
    property,
  );
}

test.describe("colour tokens (61.1)", () => {
  test("a theme swap recolours the order bar and the price legend", async ({ page, hl }) => {
    await hl.open();
    await waitForTerminal(page);
    await selectSymbol(page, "xyz:EUR");
    await connectAndSetup(page, hl);
    await expect(buyButton(page)).toBeVisible();
    await expect(legendChange(page)).toBeVisible();

    // The default theme: the order bar and the legend share one neutral
    // grey, not the market green the candles keep.
    const neutralBar = await computed(buyButton(page), "background-color");
    const neutralLegend = await computed(legendChange(page), "color");
    expect(neutralLegend).toBe(neutralBar);
    expect(neutralBar).not.toBe("rgb(14, 203, 129)");

    // The real Chart Settings dialog, opened through the toolbar's event.
    await page.evaluate(() => window.dispatchEvent(new Event("oc:open-chart-settings")));
    await page.getByLabel("Chart theme").selectOption("graphite");
    await expect
      .poll(() => computed(buyButton(page), "background-color"))
      .not.toBe(neutralBar);

    const themedBar = await computed(buyButton(page), "background-color");
    const themedLegend = await computed(legendChange(page), "color");

    // Graphite declares a trade pair; both surfaces follow it.
    expect(themedLegend).toBe(themedBar);
    expect(themedLegend).not.toBe(neutralLegend);
    const [red, green, blue] = (themedBar.match(/\d+/g) ?? []).map(Number);
    expect(green).toBeGreaterThan(red as number);
    expect(green).toBeGreaterThan(blue as number);
  });
});
