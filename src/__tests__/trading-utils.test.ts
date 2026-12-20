import { describe, expect, it } from "vitest";
import {
  formatCountdown,
  getPipDigits,
  hexToHslTriplet,
  tickSizeDecimals,
} from "../pages/trading/utils.ts";

/**
 * The panels are painted from `--card` / `--background`, which are `hsl()`
 * triplets. When the chart background is overridden, those two variables are
 * rewritten from the chart's hex, so this conversion is what keeps the
 * terminal one plate. A wrong result shows up as a seam, not an error.
 */
describe("hexToHslTriplet", () => {
  it("converts the default chart backgrounds", () => {
    expect(hexToHslTriplet("#0b0e14")).toBe("220 29% 6.1%");
    expect(hexToHslTriplet("#ffffff")).toBe("0 0% 100%");
  });

  it("expands shorthand hex and ignores case and the hash", () => {
    expect(hexToHslTriplet("#fff")).toBe("0 0% 100%");
    expect(hexToHslTriplet("0B0E14")).toBe("220 29% 6.1%");
  });

  it("returns null for anything that is not a hex color", () => {
    expect(hexToHslTriplet("")).toBeNull();
    expect(hexToHslTriplet("rebeccapurple")).toBeNull();
    expect(hexToHslTriplet("rgb(1, 2, 3)")).toBeNull();
  });
});

describe("formatCountdown", () => {
  it("drops the hour part under an hour", () => {
    expect(formatCountdown(0)).toBe("00:00");
    expect(formatCountdown(5)).toBe("00:05");
    expect(formatCountdown(59)).toBe("00:59");
    expect(formatCountdown(60)).toBe("01:00");
    expect(formatCountdown(3_600 - 1)).toBe("59:59");
  });

  it("keeps hours once they are non-zero", () => {
    expect(formatCountdown(3_600)).toBe("01:00:00");
    expect(formatCountdown(3_725)).toBe("01:02:05");
  });

  it("switches to days and hours above a day", () => {
    expect(formatCountdown(86_399)).toBe("23:59:59");
    expect(formatCountdown(86_400)).toBe("1d 00h");
    expect(formatCountdown(86_400 + 5 * 3600 + 59)).toBe("1d 05h");
    expect(formatCountdown(6 * 86_400 + 23 * 3600)).toBe("6d 23h");
  });
});

describe("tick size decimals", () => {
  it("handles tiny tick sizes that stringify in scientific notation", () => {
    expect(tickSizeDecimals(1e-7)).toBe(7);
    expect(tickSizeDecimals(0.0001)).toBe(4);
    expect(tickSizeDecimals(0.05)).toBe(2);
    expect(tickSizeDecimals(100)).toBe(0);
    expect(getPipDigits({ tickSize: 1e-7 }, "EURUSD")).toBe(7);
    expect(getPipDigits({ tickSize: "1e-7" }, "EURUSD")).toBe(7);
  });
});
