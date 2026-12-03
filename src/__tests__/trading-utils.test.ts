import { describe, expect, it } from "vitest";
import { hexToHslTriplet } from "../pages/trading/utils.ts";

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
