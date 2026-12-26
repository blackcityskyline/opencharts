import { act, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@/pages/trading/ScriptEditor.tsx", async (importOriginal) => {
  // A deterministic slow lazy chunk: no CPU load, just a slower module.
  await new Promise((resolve) => setTimeout(resolve, 1_100));
  return importOriginal();
});

import { createInstance } from "../lib/indicator-plugins/instances.ts";
import { SDK_SCRIPT_ID, setScriptExecutor } from "../lib/indicator-plugins/sdk-scripts.ts";
import { handleRun } from "../sdk/host/worker.ts";
import { ScriptSandboxError } from "../sdk/host/client.ts";
import { SourceDialog } from "../pages/trading/IndicatorLegends.tsx";
import { waitForScriptEditor } from "./scriptEditorTestUtils.ts";

const inProcess = (source: string, candles: unknown, options: unknown) => {
  const reply = handleRun({ type: "run", id: 1, source, candles, options } as never);
  if (reply.error) throw new ScriptSandboxError(reply.error);
  return reply.result!;
};

describe("script history editor loading", () => {
  afterEach(() => {
    localStorage.clear();
  });

  it("waits for the lazy editor chunk without a wall-clock timeout", async () => {
    localStorage.clear();
    setScriptExecutor(inProcess as never);
    const instance = createInstance(SDK_SCRIPT_ID)!;
    render(
      <SourceDialog
        instance={instance}
        onUpdate={() => undefined}
        onClose={() => undefined}
      />,
    );
    await act(async () => {
      await waitForScriptEditor();
    });
    expect(screen.getByLabelText("Indicator source")).toBeInTheDocument();
  });
});
