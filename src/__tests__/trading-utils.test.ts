import { describe, expect, it } from "vitest";
import { formatCountdown, hexToHslTriplet } from "../pages/trading/utils.ts";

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
  it("uses plain seconds below a minute and M:SS above it", () => {
    expect(formatCountdown(45)).toBe("45s");
    expect(formatCountdown(5)).toBe("5s");
    expect(formatCountdown(60)).toBe("1:00");
    expect(formatCountdown(125)).toBe("2:05");
    expect(formatCountdown(3_725)).toBe("1:02:05");
    expect(formatCountdown(0)).toBe("0:00");
  });
});
