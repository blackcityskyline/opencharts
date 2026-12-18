import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import {
  SDK_SCRIPT_ID,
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

function validScript(marker: string): string {
  return `indicator({ id: "fixture", name: "Fixture", overlay: true, plots: { line: {} }, setup(c) { return { line: c.ta.sma(c.close, 3) }; }, bar(c, s) { c.plot("line", s.line.at(0)); } });\n// ${marker}`;
}

function renderDialog(instance: ReturnType<typeof createInstance> & object) {
  const updates: Array<Record<string, unknown>> = [];
  const view = render(
    <SourceDialog
      instance={instance}
      onUpdate={(patch) => updates.push(patch as Record<string, unknown>)}
      onClose={() => undefined}
    />,
  );
  return { view, updates };
}

describe("script version history and apply", () => {
  beforeEach(() => {
    localStorage.clear();
    setScriptExecutor(inProcess);
  });

  it("lists number, author, time and message, and lets a version be tagged", () => {
    const instance = createInstance(SDK_SCRIPT_ID)!;
    renderDialog(instance);
    const area = screen.getByLabelText("Indicator source");
    const message = screen.getByLabelText("Version message");

    fireEvent.change(area, { target: { value: validScript("first") } });
    fireEvent.change(message, { target: { value: "first draft" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    fireEvent.change(area, { target: { value: validScript("second") } });
    fireEvent.change(message, { target: { value: "second draft" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    expect(screen.getByText("first draft")).toBeInTheDocument();
    expect(screen.getByText("second draft")).toBeInTheDocument();
    const first = document.querySelector("[data-script-version='1']")!;
    expect(first.textContent).toMatch(/#1/);
    expect(first.textContent).toMatch(/owner/);
    expect(first.textContent).not.toBe("#1 · owner");

    const tag = screen.getByLabelText("Tag version 1");
    fireEvent.change(tag, { target: { value: "release" } });
    const stored = scriptVersions(instance.uid).find((version) => version.number === 1);
    expect(stored?.label).toBe("release");
    expect(document.querySelector("[data-script-version='1']")!.textContent).toContain("release");
  });

  it("restore appends a new version and keeps the old history", () => {
    const instance = createInstance(SDK_SCRIPT_ID)!;
    renderDialog(instance);
    const area = screen.getByLabelText("Indicator source");
    const first = validScript("first");
    const second = validScript("second");

    fireEvent.change(area, { target: { value: first } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    fireEvent.change(area, { target: { value: second } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    fireEvent.click(screen.getByTitle("Restore version 1"));

    const versions = scriptVersions(instance.uid);
    expect(versions.map((version) => [version.number, version.source])).toEqual([
      [1, first],
      [2, second],
      [3, first],
    ]);
    expect(versions[2]?.message).toMatch(/restore/i);
    expect(area).toHaveValue(first);
    expect(document.querySelectorAll("[data-script-version]")).toHaveLength(3);
  });

  it("restore keeps the applied pointer and does not touch the live instance", () => {
    const instance = createInstance(SDK_SCRIPT_ID)!;
    const { updates } = renderDialog(instance);
    const area = screen.getByLabelText("Indicator source");
    const applied = validScript("applied");
    const broken = "indicator({ id: 'broken',";

    fireEvent.change(area, { target: { value: applied } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(updates).toHaveLength(1);

    fireEvent.change(area, { target: { value: broken } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    fireEvent.click(screen.getByTitle("Restore version 1"));

    expect(updates).toHaveLength(1);
    expect(readScripts().find((item) => item.id === instance.uid)?.appliedVersion).toBe(1);
    expect(scriptVersions(instance.uid).map((version) => version.number)).toEqual([1, 2, 3]);
  });

  it("shows a text diff marking changed lines between two versions", () => {
    const instance = createInstance(SDK_SCRIPT_ID)!;
    const { view } = renderDialog(instance);
    const area = screen.getByLabelText("Indicator source");

    fireEvent.change(area, { target: { value: validScript("old line") } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    fireEvent.change(area, { target: { value: validScript("new line") } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    const diff = view.container.querySelector("[data-script-diff]");
    expect(diff).not.toBeNull();
    const removed = Array.from(diff!.querySelectorAll("[data-diff-removed]"))
      .map((line) => line.textContent)
      .join("\n");
    const added = Array.from(diff!.querySelectorAll("[data-diff-added]"))
      .map((line) => line.textContent)
      .join("\n");
    expect(removed).toContain("// old line");
    expect(added).toContain("// new line");
    expect(removed).not.toContain("// new line");
    expect(added).not.toContain("// old line");

    // Any two versions can be diffed; selecting 2 against 2 shows no change.
    fireEvent.change(screen.getByLabelText("Diff base version"), { target: { value: "2" } });
    fireEvent.change(screen.getByLabelText("Diff against version"), { target: { value: "2" } });
    expect(diff!.querySelectorAll("[data-diff-added]")).toHaveLength(0);
    expect(diff!.querySelectorAll("[data-diff-removed]")).toHaveLength(0);
  });

  it("keeps a draft off the live chart until Apply, and Apply points at the version", () => {
    const instance = createInstance(SDK_SCRIPT_ID)!;
    const { updates } = renderDialog(instance);
    const area = screen.getByLabelText("Indicator source");
    const first = validScript("working");

    fireEvent.change(area, { target: { value: first } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(updates).toHaveLength(0);
    expect(readScripts().find((item) => item.id === instance.uid)?.appliedVersion).toBeUndefined();

    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(updates.at(-1)?.source).toBe(first);
    expect(readScripts().find((item) => item.id === instance.uid)?.appliedVersion).toBe(1);

    // A broken draft is saved as version 2 but the applied pointer stays at 1
    // and the instance update callback is not called again.
    const broken = "indicator({ id: 'broken',";
    fireEvent.change(area, { target: { value: broken } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(updates).toHaveLength(1);
    expect(scriptVersions(instance.uid).map((version) => version.number)).toEqual([1, 2]);
    expect(readScripts().find((item) => item.id === instance.uid)?.appliedVersion).toBe(1);
    expect(document.querySelector("[data-script-version='1']")!.textContent).toMatch(/applied/i);
  });
});
