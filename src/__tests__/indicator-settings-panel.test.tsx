import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import { IndicatorMenu } from "../pages/trading/IndicatorMenu.tsx";
import { IndicatorSettingsPanel } from "../pages/trading/IndicatorSettingsPanel.tsx";

describe("indicator settings panel", () => {
  it("opens from the Indicators dropdown instead of inlining the form", () => {
    const onOpenSettings = vi.fn();
    const instance = createInstance("RSI")!;
    render(
      <IndicatorMenu
        instances={[instance]}
        onToggle={() => undefined}
        onRemove={() => undefined}
        onUpdatePane={() => undefined}
        onOpenSettings={onOpenSettings}
      />,
    );

    fireEvent.click(screen.getByTitle("Settings"));
    expect(onOpenSettings).toHaveBeenCalledWith(instance.uid);
    // No period field inside the dropdown: the panel owns the form.
    expect(screen.queryAllByRole("spinbutton")).toHaveLength(0);
  });

  it("edits a parameter in the floating panel", () => {
    const instance = createInstance("RSI")!;
    const onUpdate = vi.fn();
    render(
      <IndicatorSettingsPanel
        instance={instance}
        onUpdate={onUpdate}
        onClose={() => undefined}
      />,
    );

    const period = screen.getByRole("spinbutton");
    fireEvent.change(period, { target: { value: "21" } });
    expect(onUpdate).toHaveBeenCalledWith({ params: { ...instance.params, period: 21 } });
    expect(screen.getByText("Relative Strength Index")).toBeInTheDocument();
  });

  it("paints a series from the Style tab", () => {
    const instance = createInstance("SMA")!;
    const onUpdate = vi.fn();
    render(
      <IndicatorSettingsPanel
        instance={instance}
        onUpdate={onUpdate}
        onClose={() => undefined}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Style" }));
    fireEvent.change(screen.getByLabelText("Line colour"), { target: { value: "#ff0000" } });

    // One flat record, keyed like the renderer reads it.
    expect(onUpdate).toHaveBeenCalledWith({ style: { "series:sma:color": "#ff0000" } });
  });
});
