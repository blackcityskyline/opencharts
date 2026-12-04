import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import { validateSource } from "../lib/indicator-plugins/custom-source.ts";
import { readRevisions } from "../lib/indicator-plugins/source-revisions.ts";
import { SourceDialog } from "../pages/trading/IndicatorLegends.tsx";

describe("indicator source dialog", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("reports the compiler's message for broken source", () => {
    const instance = createInstance("SMA")!;
    render(<SourceDialog instance={instance} onUpdate={() => undefined} onClose={() => undefined} />);

    fireEvent.change(screen.getByLabelText("Indicator source"), {
      target: { value: "(candles) => ({ series: [ })" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Validate" }));

    expect(screen.getByText(/SyntaxError/)).toBeInTheDocument();
    // A failed validation is not saved.
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(readRevisions("SMA")).toHaveLength(0);
  });

  it("keeps saved versions and restores an earlier one", () => {
    const instance = createInstance("SMA")!;
    render(<SourceDialog instance={instance} onUpdate={() => undefined} onClose={() => undefined} />);
    const area = screen.getByLabelText("Indicator source");

    fireEvent.change(area, { target: { value: "(candles) => ({ series: [] })" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    fireEvent.change(area, { target: { value: "(candles) => ({ series: [1] })" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    expect(readRevisions("SMA").map((revision) => revision.text)).toEqual([
      "(candles) => ({ series: [1] })",
      "(candles) => ({ series: [] })",
    ]);

    // Newest first: the second button is the first save.
    fireEvent.click(screen.getAllByTitle("Restore this revision")[1]!);
    expect(area).toHaveValue("(candles) => ({ series: [] })");
  });

  it("accepts the built-in source unchanged and refuses non-functions", () => {
    expect(validateSource("(candles) => ({ series: [] })").error).toBeNull();
    expect(validateSource("42").error).toMatch(/must evaluate to a function/);
  });
});
