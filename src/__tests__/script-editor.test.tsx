import { EditorView } from "@codemirror/view";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import emaCrossSource from "../../examples/sdk/ema-cross.js?raw";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import {
  SDK_SCRIPT_ID,
  setScriptExecutor,
  type ScriptExecutor,
} from "../lib/indicator-plugins/sdk-scripts.ts";
import { ScriptSandboxError } from "../sdk/host/client.ts";
import { handleRun } from "../sdk/host/worker.ts";
import type { Candle } from "../sdk/runtime.ts";
import { SourceDialog } from "../pages/trading/IndicatorLegends.tsx";
import { SCRIPT_COMPLETIONS, ScriptEditor, completionSource } from "../pages/trading/ScriptEditor.tsx";

const inProcess: ScriptExecutor = (source, candles, options) => {
  const reply = handleRun({ type: "run", id: 1, source, candles, options });
  if (reply.error) throw new ScriptSandboxError(reply.error);
  return reply.result!;
};

function editorView(): EditorView {
  const dom = screen.getByLabelText("Indicator source");
  const view = EditorView.findFromDOM(dom);
  if (!view) throw new Error("CodeMirror view not found");
  return view;
}

function setEditorText(text: string): void {
  const view = editorView();
  act(() => {
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } });
  });
}

const candles: Candle[] = Array.from({ length: 3 }, (_value, index) => ({
  time: 1_700_000_000 + index * 300,
  open: 100 + index,
  high: 102 + index,
  low: 99 + index,
  close: 101 + index,
  volume: 10,
}));

beforeEach(() => {
  localStorage.clear();
  setScriptExecutor(inProcess);
});

describe("73.3 code editor", () => {
  it("completes the SDK surface, including ta.sma", () => {
    const labels = SCRIPT_COMPLETIONS.map((entry) => entry.label);
    expect(labels).toContain("ta.sma");
    expect(labels).toContain("c.plot");
    expect(labels).toContain("c.ta");
    expect(labels).toContain("c.inputs");
    expect(labels).toContain("draw.box");
    expect(labels).toContain("input.int");

    const result = completionSource({
      aborted: false,
      pos: 3,
      matchBefore: () => ({ from: 0, to: 3, text: "ta." }),
    } as never);
    expect(result && "options" in result ? result.options.map((o) => o.label) : []).toContain(
      "ta.sma",
    );
  });

  it("marks an error on its source line and shows the runtime bar", async () => {
    const value = "indicator({\n  id: 'x',\n  bar(c) { throw new Error('boom'); }\n});";
    render(
      <ScriptEditor
        value={value}
        onChange={() => undefined}
        error={{ kind: "runtime", message: "boom", bar: 2, line: 3 }}
      />,
    );
    await waitFor(() => expect(editorView().state.doc.toString()).toBe(value));
    const marked = await waitFor(() => {
      const element = document.querySelector("[data-error-line='3']");
      if (!element) throw new Error("error marker not rendered");
      return element;
    });
    expect(marked).not.toBeNull();
    expect(marked!.textContent).toContain("boom");
    expect(marked!.textContent).toContain("bar 2");
    expect(document.querySelector("[data-error-line='1']")).toBeNull();
  });

  it("edits through CodeMirror and saves with Mod-s", async () => {
    let saved = 0;
    const changes: string[] = [];
    render(
      <ScriptEditor
        value="one"
        onChange={(next) => changes.push(next)}
        onSave={() => {
          saved += 1;
        }}
      />,
    );
    await waitFor(() => expect(editorView().state.doc.toString()).toBe("one"));
    setEditorText("two");
    expect(changes.at(-1)).toBe("two");
    editorView().contentDOM.dispatchEvent(
      new KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true }),
    );
    await waitFor(() => expect(saved).toBe(1));
  });

  it("runs the draft on the chart candles and lists console output", async () => {
    const instance = createInstance(SDK_SCRIPT_ID)!;
    render(
      <SourceDialog
        instance={instance}
        candles={candles}
        onUpdate={() => undefined}
        onClose={() => undefined}
      />,
    );
    await waitFor(() => expect(document.querySelector(".cm-editor")).not.toBeNull());
    setEditorText(
      'indicator({ id: "logs", name: "Logs", plots: {}, bar(c) { c.log("hello", c.i); } });',
    );
    fireEvent.click(screen.getByRole("button", { name: "Run" }));
    const output = await waitFor(() => {
      const element = document.querySelector("[data-source-output]");
      if (!element) throw new Error("no script output panel");
      return element;
    });
    expect(output!.textContent).toContain("hello 0");
    expect(output!.textContent).toContain("hello 2");
    expect(screen.getByText(/Ran on 3 bars/)).toBeInTheDocument();
  });

  it("runs a draft over a replay slice without touching the applied version", async () => {
    const instance = createInstance(SDK_SCRIPT_ID)!;
    render(
      <SourceDialog
        instance={instance}
        candles={candles}
        replayCandles={candles.slice(0, 2)}
        onUpdate={() => undefined}
        onClose={() => undefined}
      />,
    );
    await waitFor(() => expect(document.querySelector(".cm-editor")).not.toBeNull());
    setEditorText(
      'indicator({ id: "replay", name: "Replay", plots: { line: {} }, bar(c) { c.plot("line", c.close.at(0)); } });',
    );
    fireEvent.click(screen.getByRole("button", { name: "Run replay" }));
    expect(await screen.findByText(/Ran replay on 2 bars/)).toBeInTheDocument();
  });

  it("applies the example from the editor so the real chart renders it", async () => {
    const instance = createInstance(SDK_SCRIPT_ID)!;
    const patches: Array<Record<string, unknown>> = [];
    render(
      <SourceDialog
        instance={instance}
        onUpdate={(patch) => patches.push(patch as Record<string, unknown>)}
        onClose={() => undefined}
      />,
    );
    await waitFor(() => expect(document.querySelector(".cm-editor")).not.toBeNull());
    setEditorText(emaCrossSource);
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(patches.at(-1)?.source).toBe(emaCrossSource);
    expect(patches.at(-1)?.pane).toBeUndefined();
  });
});
