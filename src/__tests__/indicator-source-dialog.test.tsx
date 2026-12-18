import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import {
  SDK_SCRIPT_ID,
  builtinScriptId,
  readScripts,
  scriptVersions,
  setScriptExecutor,
  type ScriptExecutor,
} from "../lib/indicator-plugins/sdk-scripts.ts";
import { handleRun } from "../sdk/host/worker.ts";
import { ScriptSandboxError } from "../sdk/host/client.ts";
import { SourceDialog } from "../pages/trading/IndicatorLegends.tsx";

const inProcess: ScriptExecutor = (source, candles, options) => {
  const reply = handleRun({ type: "run", id: 1, source, candles, options });
  if (reply.error) throw new ScriptSandboxError(reply.error);
  return reply.result!;
};

function script(source: string): string {
  return `indicator({ id: "test", name: "Test", overlay: true, plots: { line: {} }, setup(c) { return { line: c.ta.sma(c.close, 3) }; }, bar(c, s) { c.plot("line", s.line.at(0)); } });\n// ${source}`;
}

describe("indicator source dialog", () => {
  beforeEach(() => {
    localStorage.clear();
    setScriptExecutor(inProcess);
  });

  it("reports the sandbox's compile message for broken source", async () => {
    const instance = createInstance("SMA")!;
    render(<SourceDialog instance={instance} onUpdate={() => undefined} onClose={() => undefined} />);

    fireEvent.change(screen.getByLabelText("Indicator source"), {
      target: { value: "indicator({ id: 'x'," },
    });
    fireEvent.click(screen.getByRole("button", { name: "Run" }));

    await waitFor(() => expect(screen.getByText(/Unexpected|missing|Invalid|Unterminated/i)).toBeInTheDocument());
    expect(screen.queryByText(/Ran on/)).toBeNull();
  });

  it("keeps saved versions and restores an earlier one", () => {
    const instance = createInstance(SDK_SCRIPT_ID)!;
    render(<SourceDialog instance={instance} onUpdate={() => undefined} onClose={() => undefined} />);
    const area = screen.getByLabelText("Indicator source");
    const first = script("first");
    const second = script("second");

    fireEvent.change(area, { target: { value: first } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    fireEvent.change(area, { target: { value: second } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    const versions = scriptVersions(instance.uid);
    expect(versions.map((version) => [version.number, version.source, version.author])).toEqual([
      [1, first, "owner"],
      [2, second, "owner"],
    ]);

    // The list is newest first; clicking version 1 puts its source back.
    fireEvent.click(screen.getByTitle("Restore version 1"));
    expect(area).toHaveValue(first);
  });

  it("seeds a built-in with an SDK script and runs it in the sandbox", async () => {
    const instance = createInstance("SMA")!;
    const calls: string[] = [];
    setScriptExecutor((source, candles, options) => {
      calls.push(source);
      return inProcess(source, candles, options);
    });
    render(<SourceDialog instance={instance} onUpdate={() => undefined} onClose={() => undefined} />);
    const area = screen.getByLabelText("Indicator source");

    expect((area as HTMLTextAreaElement).value).toContain("indicator({");
    expect((area as HTMLTextAreaElement).value).toContain("c.ta.sma");
    fireEvent.click(screen.getByRole("button", { name: "Run" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toContain("indicator({");
    await waitFor(() => expect(screen.getByText(/Ran on 0 bars/)).toBeInTheDocument());
  });

  it("saves a built-in edit as a draft version and applies it on Apply", () => {
    const instance = createInstance("SMA")!;
    const updates: Array<Record<string, unknown>> = [];
    render(
      <SourceDialog
        instance={instance}
        onUpdate={(patch) => updates.push(patch as Record<string, unknown>)}
        onClose={() => undefined}
      />,
    );
    const area = screen.getByLabelText("Indicator source");
    const edited =
      'indicator({ id: "SMA", name: "SMA edited", overlay: true, plots: { sma: {} }, setup(c) { return { line: c.ta.ema(c.close, 5) }; }, bar(c, s) { c.plot("sma", s.line.at(0)); } });';

    fireEvent.change(area, { target: { value: edited } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(updates).toEqual([]);

    const stored = readScripts().find((item) => item.id === builtinScriptId("SMA"));
    expect(stored?.source).toBe(edited);
    expect(stored?.versions?.map((version) => version.number)).toEqual([1]);

    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(updates.at(-1)?.source).toBe(edited);
    expect(readScripts().find((item) => item.id === builtinScriptId("SMA"))?.appliedVersion).toBe(1);
  });

  it("imports saved source revisions into the version history once", () => {
    const instance = createInstance("SMA")!;
    localStorage.setItem(
      "oc_indicator_source_revisions",
      JSON.stringify({
        SMA: [
          { at: 2000, text: "(candles) => old2" },
          { at: 1000, text: "(candles) => old1" },
        ],
      }),
    );
    const view = render(
      <SourceDialog instance={instance} onUpdate={() => undefined} onClose={() => undefined} />,
    );

    const versions = scriptVersions(builtinScriptId("SMA"));
    expect(versions.map((version) => [version.number, version.source, version.author])).toEqual([
      [1, "(candles) => old1", "import"],
      [2, "(candles) => old2", "import"],
    ]);
    const rows = view.container.querySelectorAll("[data-script-version]");
    expect(Array.from(rows).map((row) => row.getAttribute("data-script-version"))).toEqual(["2", "1"]);
    expect(view.container.textContent).toMatch(/import/i);
    // Imported once: the legacy table is gone and a second read adds nothing.
    expect(localStorage.getItem("oc_indicator_source_revisions")).toBeNull();
    expect(scriptVersions(builtinScriptId("SMA"))).toHaveLength(2);
  });
});
