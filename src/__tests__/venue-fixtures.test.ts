// 54.3 — the age check that keeps a stale venue fixture visible. The gate is a
// warning by design, so the logic is pinned here: 90 days is the threshold and
// every fixture in the tree must be listed.
import { describe, expect, it } from "vitest";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { tmpdir } from "node:os";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { join } from "node:path";

import manifestRaw from "../../server/fixtures/venues.json?raw";
import { ageDays, evaluate, fixtureFiles } from "../../scripts/check-venue-fixtures.mjs";

describe("venue fixture ages (54.3)", () => {
  it("counts whole days and rejects a malformed date", () => {
    expect(ageDays("2026-12-06", "2026-12-12")).toBe(6);
    expect(ageDays("2026-12-06", "2026-03-01")).toBeLessThan(0);
    expect(ageDays("6 December", "2026-12-12")).toBe(null);
    expect(ageDays("2026-02-30", "2026-03-02")).toBe(null);
  });

  it("uses a custom fixture root for both listing and evaluation", () => {
    const dir = mkdtempSync(join(tmpdir(), "oc-venue-"));
    try {
      writeFileSync(join(dir, "binance-spot-klines.json"), "{}");
      mkdirSync(join(dir, "ctrader"));
      writeFileSync(join(dir, "ctrader", "a.json"), "{}");
      expect(fixtureFiles(dir)).toEqual(["binance-spot-klines.json", "ctrader/a.json"]);
      const { warnings } = evaluate({ fixtures: {} }, "2026-12-12", undefined, dir);
      expect(warnings.sort()).toEqual([
        "binance-spot-klines.json is not in venues.json, so its age is unknown",
        "ctrader/a.json is not in venues.json, so its age is unknown",
      ]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("warns past ninety days but never throws", () => {
    const old = evaluate(
      { fixtures: { "binance-spot-klines.json": "2026-01-01" } },
      "2026-12-12",
      [],
    );
    expect(old.warnings.some((warning) => warning.includes("> 90"))).toBe(true);

    const fresh = evaluate(
      { fixtures: { "binance-spot-klines.json": "2026-12-06" } },
      "2026-12-12",
      [],
    );
    expect(fresh.warnings).toEqual([]);
    expect(fresh.rows).toEqual([
      { path: "binance-spot-klines.json", captured: "2026-12-06", age: 6 },
    ]);
  });

  it("names a fixture that is in the tree but not the manifest", () => {
    const { warnings } = evaluate({ fixtures: {} }, "2026-12-12", ["binance-spot-klines.json"]);
    expect(warnings.some((warning) => warning.includes("binance-spot-klines.json"))).toBe(true);
  });

  it("tracks the archive, calendar and sdk captures too", () => {
    const manifest = JSON.parse(manifestRaw) as { fixtures: Record<string, string> };
    const files = fixtureFiles();
    for (const path of [
      "archive/btcusdt-m1.json",
      "archive/btcusdt-m5.json",
      "calendar/ff_calendar_dec2026_trimmed.html",
      "calendar/ff_calendar_thisweek.json",
      "sdk/btcusdt-5m.json",
    ]) {
      expect(files, path).toContain(path);
      expect(manifest.fixtures[path], `${path} capture date`).toBeTruthy();
    }
  });

  it("every committed venue fixture has a capture date and none is missing", () => {
    const manifest = JSON.parse(manifestRaw) as { fixtures: Record<string, string> };
    const { warnings } = evaluate(manifest, "2026-12-12");
    expect(warnings.filter((warning) => warning.includes("not in venues.json"))).toEqual([]);
    expect(warnings.filter((warning) => warning.includes("missing from the tree"))).toEqual([]);
  });
});
