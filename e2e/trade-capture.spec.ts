import { expect, test } from "@playwright/test";

/**
 * 42.8 — the offscreen capture, in a real browser canvas.
 *
 * The page is only a Vite host: the spec imports `src/lib/trade-capture.ts`
 * directly, renders one image per timeframe and compares it with a golden.
 * Goldens are small snapshots of a synthetic chart, so a per-pixel tolerance
 * absorbs font rasterisation differences between machines.
 */

const SIZE = { width: 800, height: 450 };

const VIEW_STATE = {
  drawings: [
    {
      id: "trend-1",
      type: "trendline",
      price: 1.101,
      price2: 1.1045,
      time: 1_700_000_000,
      time2: 1_700_007_200,
      color: "#f0b90b",
      width: 2,
    },
    {
      id: "rect-1",
      type: "rectangle",
      price: 1.1035,
      price2: 1.1005,
      time: 1_700_003_600,
      time2: 1_700_007_200,
      color: "#2196f3",
      fillOpacity: 0.12,
    },
  ],
  indicators: [{ uid: "sma-1", type: "SMA", params: { length: 9 } }],
  chartType: "candlestick",
  theme: "dark",
  timezone: "utc",
};

for (const tf of ["M5", "H1"] as const) {
  test(`renders the frozen chart on ${tf}`, async ({ page }) => {
    await page.goto("/", { waitUntil: "domcontentloaded" });
    const captured = await page.evaluate(
      async ({ tf, size, viewState }) => {
        const { renderTradeImage } = await import("/src/lib/trade-capture.ts");
        const start = 1_700_000_000;
        const step = tf === "M5" ? 300 : 3_600;
        const candles = Array.from({ length: 90 }, (_, index) => {
          const base = 1.1 + Math.sin(index / 6) * 0.0012 + index * 0.00002;
          return {
            time: start + index * step,
            open: base,
            high: base + 0.0004,
            low: base - 0.0004,
            close: base + (index % 2 === 0 ? 0.0002 : -0.0002),
          };
        });
        const at = start + 60 * step;
        const started = performance.now();
        const blob = await renderTradeImage({
          symbol: "EURUSD",
          tf,
          candles,
          viewState,
          levels: { entry: 1.1006, stop: 1.0996, take: 1.103, exit: 1.1024 },
          size,
          timezone: "utc",
          at,
          window: 60,
          side: "long",
          lots: 0.5,
          riskMoney: 200,
          rewardMoney: 480,
          closed: true,
        });
        const elapsed = performance.now() - started;
        const bytes = new Uint8Array(await blob.arrayBuffer());
        let binary = "";
        for (const byte of bytes) binary += String.fromCharCode(byte);
        return {
          type: blob.type,
          length: bytes.byteLength,
          elapsed,
          data: btoa(binary),
        };
      },
      { tf, size: SIZE, viewState: VIEW_STATE },
    );

    // A PNG of the requested size (the raw blob is 2× for devicePixelRatio 2).
    expect(captured.type).toBe("image/png");
    expect(captured.length).toBeGreaterThan(5_000);
    console.log(`42.8 ${tf}: ${captured.elapsed.toFixed(0)} ms, ${captured.length} bytes`);

    const png = await page.evaluate(
      ({ data, size }) =>
        new Promise<{ width: number; height: number }>((resolve, reject) => {
          const image = new Image();
          image.onload = () => resolve({ width: image.naturalWidth, height: image.naturalHeight });
          image.onerror = () => reject(new Error("the blob is not a PNG"));
          image.src = `data:image/png;base64,${data}`;
          document.body.replaceChildren(image);
          image.style.width = `${size.width}px`;
          image.style.height = `${size.height}px`;
          document.body.style.margin = "0";
        }),
      { data: captured.data, size: SIZE },
    );
    expect(png).toEqual({ width: SIZE.width * 2, height: SIZE.height * 2 });

    await expect(page.locator("img")).toHaveScreenshot(`trade-capture-${tf}.png`, {
      maxDiffPixelRatio: 0.01,
    });
  });
}
