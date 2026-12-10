import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { PlansSettings } from "@/components/trading/PlansSettings";
import { allTradePlans, nextPlannedAction, planErrors } from "@/lib/trade-plans";
import { DEFAULT_TRADE_PLAN, type TradePlan } from "@/lib/trade-plan";
import { readTradePlans } from "@/lib/trading-prefs";

/**
 * The plans form and its rules (44.9). The validation is the shared
 * `planErrors`, so the form cannot save something the manager would reject.
 */

beforeEach(() => localStorage.clear());
afterEach(() => cleanup());

const plan = (): TradePlan => JSON.parse(JSON.stringify(DEFAULT_TRADE_PLAN)) as TradePlan;

describe("scheme validation", () => {
  it("accepts the reference scheme", () => {
    expect(planErrors(DEFAULT_TRADE_PLAN)).toEqual([]);
  });

  it("refuses shares above the whole volume and out-of-order levels", () => {
    const shares = plan();
    shares.partials = [
      { r: 1, share: 0.6 },
      { r: 2, share: 0.6 },
    ];
    expect(planErrors(shares)).toContain(
      "Partial shares must leave the final take something (at most 100%).",
    );

    const levels = plan();
    levels.partials = [
      { r: 2, share: 0.3 },
      { r: 1, share: 0.3 },
    ];
    expect(planErrors(levels).some((error) => error.startsWith("Partial 2: levels must increase"))).toBe(
      true,
    );
  });

  it("refuses a final take below the last partial", () => {
    const bad = plan();
    bad.take = { r: 1 };
    expect(planErrors(bad)).toContain("Final take must be above the last partial (2R).");
  });
});

describe("the plans form", () => {
  it("shows the reference scheme and flags a bad take", () => {
    render(<PlansSettings />);
    expect((screen.getByLabelText("Scheme") as HTMLSelectElement).value).toBe("DEFAULTS");

    fireEvent.change(screen.getByLabelText("Take R"), { target: { value: "0" } });
    expect(screen.getByText("Final take must be above 0R.")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Save scheme" }) as HTMLButtonElement).disabled).toBe(
      true,
    );
  });

  it("adds and removes a partial row", () => {
    render(<PlansSettings />);
    expect(screen.getByLabelText("Partial R 1")).toBeTruthy();
    expect(screen.queryByLabelText("Partial R 3")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Add partial" }));
    expect(screen.getByLabelText("Partial R 3")).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Remove partial 3"));
    expect(screen.queryByLabelText("Partial R 3")).toBeNull();
  });

  it("saves the scheme under its name", () => {
    render(<PlansSettings />);
    fireEvent.change(screen.getByLabelText("Take R"), { target: { value: "4" } });
    fireEvent.change(screen.getByLabelText("Scheme name"), { target: { value: "Swing" } });
    fireEvent.click(screen.getByRole("button", { name: "Save scheme" }));

    expect(screen.getByText("Saved")).toBeTruthy();
    expect(readTradePlans().Swing?.take.r).toBe(4);
    expect(allTradePlans().DEFAULTS?.take.r).toBe(3);
  });
});

describe("the next planned action", () => {
  const context = { side: "long" as const, entry: 1.1, stop: 1.095 };

  it("names break-even before the first partial", () => {
    expect(nextPlannedAction(DEFAULT_TRADE_PLAN, { ...context, price: 1.1004 })).toBe(
      "break-even at 0.8R",
    );
  });

  it("moves to the next take once a level is passed", () => {
    // 0.8R is 1.104, 1R is 1.105.
    expect(nextPlannedAction(DEFAULT_TRADE_PLAN, { ...context, price: 1.1046 })).toBe(
      "partial 1R (33%)",
    );
    expect(nextPlannedAction(DEFAULT_TRADE_PLAN, { ...context, price: 1.2 })).toBe(
      "closing the remainder",
    );
  });
});
