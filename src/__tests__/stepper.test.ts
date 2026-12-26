import { describe, expect, it } from "vitest";
import fixture from "../../server/fixtures/stepper/cases.json";
import calendar from "../../server/fixtures/stepper/calendar.json";
import {
  anchorForSymbol,
  bucketStart,
  resolveStep,
  Stepper,
  type Anchor,
  type Bar,
  type Order,
  type Side,
  type Touch,
} from "../lib/stepper.ts";

/**
 * Pins the TS stepping engine to `server/fixtures/stepper/cases.json`, the
 * same file `server/crates/oc-core/src/stepper.rs` reads.
 */

interface FixtureBar {
  time: number;
  open: number;
  high: number;
  low: number;
  close: number;
  volume: number;
}

interface AggregateCase {
  name: string;
  note: string;
  stepSeconds: number;
  chartSeconds: number;
  limit: number;
  steps: FixtureBar[];
  outcomes: string[];
  forming: FixtureBar | null;
  closed: FixtureBar[];
}

interface FillCase {
  name: string;
  note: string;
  step: FixtureBar;
  stepSeconds: number;
  side: string;
  stop: number;
  target: number;
  rule: string;
  finer: FixtureBar[];
  expect: { touch: string | null; rule: string; finerUsed: boolean; partial: boolean };
}

interface ErrorCase {
  name: string;
  note: string;
  kind: "new" | "aggregate" | "fill";
  stepSeconds: number;
  chartSeconds?: number;
  steps?: FixtureBar[];
  step?: FixtureBar;
  side?: string;
  stop?: number;
  target?: number;
  rule?: string;
  finer?: FixtureBar[];
  expect: string;
}

const aggregate = (fixture as { aggregate: AggregateCase[] }).aggregate;
const fills = (fixture as { fills: FillCase[] }).fills;
const errors = (fixture as { errors: ErrorCase[] }).errors;

describe("stepping engine", () => {
  it("keeps a hand-checked note on every case", () => {
    for (const entry of [...aggregate, ...fills, ...errors]) {
      expect(entry.note.length, entry.name).toBeGreaterThan(20);
      expect(entry.note, entry.name).toMatch(/=/);
    }
  });

  for (const entry of aggregate) {
    it(`aggregates: ${entry.name}`, () => {
      const stepper = new Stepper(entry.stepSeconds, entry.chartSeconds, entry.limit);
      const outcomes = entry.steps.map((step) => stepper.push(step as Bar));
      expect(outcomes, entry.name).toEqual(entry.outcomes);
      expect(stepper.cursor(), entry.name).toBe(entry.steps[entry.steps.length - 1]!.time);
      expect(stepper.forming(), entry.name).toEqual(entry.forming as Bar | null);
      expect(stepper.closed(), entry.name).toEqual(entry.closed as Bar[]);
    });
  }

  for (const entry of fills) {
    it(`fills: ${entry.name}`, () => {
      const got = resolveStep(
        entry.step as Bar,
        entry.stepSeconds,
        entry.side as Side,
        entry.stop,
        entry.target,
        entry.rule as Order,
        entry.finer as Bar[],
      );
      expect(got.touch, entry.name).toBe(entry.expect.touch as Touch | null);
      expect(got.rule, entry.name).toBe(entry.expect.rule);
      expect(got.finerUsed, entry.name).toBe(entry.expect.finerUsed);
      expect(got.partial, entry.name).toBe(entry.expect.partial);
    });
  }

  for (const entry of errors) {
    it(`refuses: ${entry.name}`, () => {
      const run = (): unknown => {
        if (entry.kind === "new") {
          return new Stepper(entry.stepSeconds, entry.chartSeconds as number, 10);
        }
        if (entry.kind === "aggregate") {
          const stepper = new Stepper(entry.stepSeconds, entry.chartSeconds as number, 10);
          for (const step of entry.steps ?? []) stepper.push(step as Bar);
          return stepper;
        }
        return resolveStep(
          entry.step as Bar,
          entry.stepSeconds,
          entry.side as Side,
          entry.stop as number,
          entry.target as number,
          entry.rule as Order,
          (entry.finer ?? []) as Bar[],
        );
      };
      expect(run).toThrow(entry.expect);
    });
  }
});

/** The same series the Rust test builds: `%` on integers, exact in both. */
function price(i: number): number {
  return 1.1 + ((i * 37) % 100) / 100_000;
}

function bars(count: number, start: number): Bar[] {
  return Array.from({ length: count }, (_, i) => {
    const open = price(i);
    const close = price(i + 1);
    return {
      time: start + i * 60,
      open,
      high: Math.max(open, close) + 0.00002,
      low: Math.min(open, close) - 0.00002,
      close,
      volume: (i % 7) + 1,
    };
  });
}

function run(steps: Bar[], limit = 500): { closed: Bar[]; forming: Bar | null } {
  const stepper = new Stepper(60, 300, limit);
  for (const step of steps) stepper.push(step);
  return { closed: stepper.closed(), forming: stepper.forming() };
}

describe("no look-ahead", () => {
  it("after k steps the forming bar is their exact aggregate", () => {
    // Every 60s step is on the grid; a five-minute bucket holds five of them.
    const steps = bars(120, 1_700_000_100);
    const stepper = new Stepper(60, 300);
    steps.forEach((step, k) => {
      stepper.push(step);
      const bucket = Math.floor(step.time / 300) * 300;
      const inside = steps.slice(0, k + 1).filter((bar) => Math.floor(bar.time / 300) * 300 === bucket);
      const forming = stepper.forming() as Bar;
      expect(forming.time, `k = ${k}`).toBe(bucket);
      expect(forming.open, `k = ${k}`).toBe(inside[0]!.open);
      expect(forming.close, `k = ${k}`).toBe(inside[inside.length - 1]!.close);
      expect(forming.high, `k = ${k}`).toBe(Math.max(...inside.map((bar) => bar.high)));
      expect(forming.low, `k = ${k}`).toBe(Math.min(...inside.map((bar) => bar.low)));
      expect(forming.volume, `k = ${k}`).toBe(inside.reduce((sum, bar) => sum + bar.volume, 0));
    });
  });

  it("a closed bar never changes on ten thousand bars", () => {
    const steps = bars(10_000, 1_700_000_100);
    const full = run(steps, 10_000);
    expect(full.closed.length).toBeGreaterThan(1_900);
    expect(full.forming).not.toBeNull();
    for (let i = 1; i < full.closed.length; i += 1) {
      expect(full.closed[i]!.time, `bar ${i}`).toBe(full.closed[i - 1]!.time + 300);
    }
    for (let k = 1; k <= steps.length; k += 137) {
      const partial = run(steps.slice(0, k), 10_000);
      expect(partial.closed, `k = ${k}`).toEqual(full.closed.slice(0, partial.closed.length));
      // The count follows from the cursor, not from what the engine kept: a
      // "closes one bucket late" bug fails here.
      const cursor = steps[k - 1]!.time;
      const firstBucket = Math.floor(steps[0]!.time / 300) * 300;
      expect(partial.closed.length, `k = ${k}`).toBe(Math.floor((cursor - firstBucket) / 300));
      const forming = partial.forming as Bar;
      expect(forming.time, `k = ${k}`).toBe(Math.floor(cursor / 300) * 300);
      const last = partial.closed[partial.closed.length - 1];
      if (last) expect(last.time + 300, `k = ${k}`).toBeLessThanOrEqual(forming.time);
      // The next step either closes exactly the bar that was forming or
      // extends it; it never closes anything else.
      const next = steps[k]!;
      const after = run(steps.slice(0, k + 1), 10_000);
      if (Math.floor(next.time / 300) !== Math.floor(forming.time / 300)) {
        expect(after.closed.length, `k = ${k}`).toBe(partial.closed.length + 1);
        expect(after.closed[after.closed.length - 1], `k = ${k}`).toEqual(forming);
      } else {
        expect(after.closed.length, `k = ${k}`).toBe(partial.closed.length);
        expect(after.forming?.time, `k = ${k}`).toBe(forming.time);
      }
    }
  });
});

describe("refusals", () => {
  it("rejects a step that does not move forward", () => {
    const stepper = new Stepper(60, 300, 10);
    const step = bars(1, 1_700_000_100)[0]!;
    stepper.push(step);
    expect(() => stepper.push({ ...step })).toThrow(/does not follow/);
  });

  it("cannot build a chart finer than the step, or a non-multiple", () => {
    expect(() => new Stepper(300, 60)).toThrow(/cannot be built/);
    expect(() => new Stepper(90, 120)).toThrow(/cannot be built/);
  });
});

function allBars(stepper: Stepper): Bar[] {
  const forming = stepper.forming();
  return forming ? [...stepper.closed(), forming] : stepper.closed();
}

function expectSameBar(got: Bar, want: FixtureBar, what: string): void {
  expect(got.time, `${what}: bucket start`).toBe(want.time);
  expect(Math.abs(got.open - want.open), `${what} open at ${got.time}`).toBeLessThanOrEqual(1e-5);
  expect(Math.abs(got.high - want.high), `${what} high at ${got.time}`).toBeLessThanOrEqual(1e-5);
  expect(Math.abs(got.low - want.low), `${what} low at ${got.time}`).toBeLessThanOrEqual(1e-5);
  expect(Math.abs(got.close - want.close), `${what} close at ${got.time}`).toBeLessThanOrEqual(1e-5);
}

interface CalendarBucketCase {
  anchor: Anchor;
  chartSeconds: number;
  time: number;
  expect: number;
  note: string;
}

interface CalendarFile {
  buckets: CalendarBucketCase[];
  ctrader: {
    symbol: string;
    from: number;
    to: number;
    h1: FixtureBar[];
    h4: FixtureBar[];
    d1: FixtureBar[];
  };
  m1: { symbol: string; steps: FixtureBar[]; h4: FixtureBar[] };
  futures: { anchor: Anchor; steps: FixtureBar[]; h4: FixtureBar[] };
  utc: { anchor: Anchor; steps: FixtureBar[]; h4: FixtureBar[] };
}

const calendarFixture = calendar as CalendarFile;

describe("calendar anchors (56.4a)", () => {
  it("matches the hand-computed bucket boundaries", () => {
    for (const entry of calendarFixture.buckets) {
      expect(entry.note.length).toBeGreaterThan(20);
      expect(bucketStart(entry.time, entry.chartSeconds, entry.anchor), entry.note).toBe(
        entry.expect,
      );
    }
  });

  it("builds a real venue's H4 and D1 bars across a DST change", () => {
    const { ctrader } = calendarFixture;
    expect(ctrader.symbol).toBe("ctrader:EURUSD");
    expect(ctrader.to - ctrader.from).toBeGreaterThanOrEqual(12 * 86_400);
    for (const [chartSeconds, want] of [
      [14_400, ctrader.h4],
      [86_400, ctrader.d1],
    ] as const) {
      const stepper = new Stepper(3_600, chartSeconds, 10_000, "calendar_day");
      for (const step of ctrader.h1) stepper.push(step as Bar);
      const got = allBars(stepper);
      expect(got.length, `${chartSeconds}s bar count`).toBe(want.length);
      got.forEach((bar, index) => expectSameBar(bar, want[index]!, `${chartSeconds}s`));
    }
  });

  it("builds a real venue's H4 bars from real M1 bars", () => {
    const { m1 } = calendarFixture;
    const stepper = new Stepper(60, 14_400, 10_000, "calendar_day");
    for (const step of m1.steps) stepper.push(step as Bar);
    const got = allBars(stepper);
    expect(got.length).toBe(m1.h4.length);
    got.forEach((bar, index) => expectSameBar(bar, m1.h4[index]!, "M1 to H4"));
  });

  it("builds a futures day from its 18:00 New York open", () => {
    const { futures } = calendarFixture;
    expect(futures.anchor).toBe("futures_day");
    const stepper = new Stepper(3_600, 14_400, 1_000, "futures_day");
    for (const step of futures.steps) stepper.push(step as Bar);
    const got = allBars(stepper);
    expect(got.length).toBe(futures.h4.length);
    got.forEach((bar, index) => expectSameBar(bar, futures.h4[index]!, "futures H4"));
    expect(got[0]!.time % 3_600).toBe(0);
  });

  it("builds a utc-day fixture on its UTC midnight buckets", () => {
    const { utc } = calendarFixture;
    expect(utc.anchor).toBe("utc_day");
    const stepper = new Stepper(3_600, 14_400, 1_000, "utc_day");
    for (const step of utc.steps) stepper.push(step as Bar);
    const got = allBars(stepper);
    expect(got.length).toBe(utc.h4.length);
    got.forEach((bar, index) => expectSameBar(bar, utc.h4[index]!, "utc H4"));
    expect(got[0]!.time % 3_600).toBe(0);
  });

  it("never forms a Saturday bar and opens a Sunday bar at 17:00 New York", () => {
    const stepper = new Stepper(3_600, 14_400, 10_000, "calendar_day");
    for (const step of calendarFixture.ctrader.h1) stepper.push(step as Bar);
    const format = new Intl.DateTimeFormat("en-US", {
      timeZone: "America/New_York",
      weekday: "short",
      hour: "2-digit",
      hourCycle: "h23",
    });
    for (const bar of allBars(stepper)) {
      const parts = format.formatToParts(new Date(bar.time * 1000));
      const weekday = parts.find((part) => part.type === "weekday")?.value;
      const hour = Number(parts.find((part) => part.type === "hour")?.value);
      expect(weekday, `bar at ${bar.time}`).not.toBe("Sat");
      if (weekday === "Sun") expect(hour).toBeGreaterThanOrEqual(17);
    }
  });

  it("derives the anchor from the symbol's own category", () => {
    expect(anchorForSymbol({ category: "FOREX", market: "fx" })).toBe("calendar_day");
    expect(anchorForSymbol({ category: "INDICES", market: "fx" })).toBe("calendar_day");
    expect(anchorForSymbol({ category: "FUTURES" })).toBe("futures_day");
    expect(anchorForSymbol({ category: "CRYPTO" })).toBe("utc_day");
    expect(anchorForSymbol({ category: "FOREX", source: "binance" })).toBe("utc_day");
    expect(anchorForSymbol({ category: "FOREX", rolloverAnchor: "futures_day" })).toBe(
      "futures_day",
    );
    expect(anchorForSymbol(undefined)).toBe("utc_day");
    expect(() => bucketStart(0, 14_400, "typo" as Anchor)).toThrow(/unknown anchor/);
  });
});
