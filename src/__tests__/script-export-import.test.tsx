import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import {
  SDK_SCRIPT_ID,
  exportScriptFile,
  parseScriptFile,
  readScripts,
  saveImportedScript,
  saveScript,
  scriptVersions,
  setScriptExecutor,
  type ScriptExecutor,
} from "../lib/indicator-plugins/sdk-scripts.ts";
import { handleRun } from "../sdk/host/worker.ts";
import { ScriptSandboxError } from "../sdk/host/client.ts";
import { SourceDialog } from "../pages/trading/IndicatorLegends.tsx";
import { scriptEditorText, waitForScriptEditor } from "./scriptEditorTestUtils.ts";

const inProcess: ScriptExecutor = (source, candles, options) => {
  const reply = handleRun({ type: "run", id: 1, source, candles, options });
  if (reply.error) throw new ScriptSandboxError(reply.error);
  return reply.result!;
};

function validScript(marker: string): string {
  return `indicator({ id: "fixture", name: "Fixture", plots: { line: {} }, bar(c) { c.plot("line", 1); } });\n// ${marker}`;
}

describe("73.7 script export and import", () => {
  beforeEach(() => {
    localStorage.clear();
    setScriptExecutor(inProcess);
  });

  it("round-trips versions and hashes without applying the imported script", () => {
    saveScript({ id: "exported", name: "Exported", source: validScript("one"), message: "v1" });
    saveScript({
      id: "exported",
      name: "Exported",
      source: validScript("two"),
      message: "v2",
      appliedVersion: 2,
    });
    const source = readScripts().find((item) => item.id === "exported")!;
    const raw = exportScriptFile(source);
    const parsed = parseScriptFile(raw);
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) return;
    const original = scriptVersions("exported");
    expect(parsed.script.versions?.map((version) => version.number)).toEqual(
      original.map((version) => version.number),
    );
    expect(parsed.script.versions?.map((version) => version.sha256)).toEqual(
      original.map((version) => version.sha256),
    );
    expect(parsed.script.appliedVersion).toBeUndefined();
    expect(parsed.script.versions?.every((version) => version.author === "import")).toBe(true);
    saveImportedScript(parsed.script);
    const stored = readScripts().find((item) => item.id === "exported")!;
    expect(stored.appliedVersion).toBeUndefined();
    expect(stored.source).toBe(validScript("two"));
    expect(stored.versions?.map((version) => version.sha256)).toEqual(
      original.map((version) => version.sha256),
    );
  });

  it("uses SHA-256 version hashes, not ad-hoc ids", () => {
    saveScript({ id: "hash", name: "Hash", source: "abc" });
    const raw = exportScriptFile(readScripts().find((item) => item.id === "hash")!);
    const parsed = parseScriptFile(raw);
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) return;
    expect(parsed.script.versions?.[0]?.sha256).toBe(
      "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    );
  });

  it("refuses malformed files with a reason", () => {
    for (const bad of [
      "not json",
      '{"format":"other"}',
      JSON.stringify({ format: "opencharts-script", formatVersion: 1, id: "x", name: "X", source: "a", versions: [] }),
      JSON.stringify({
        format: "opencharts-script",
        formatVersion: 1,
        id: "x",
        name: "X",
        source: "a",
        versions: [{ number: 1, source: "a", author: "owner", at: 1, sha256: "0".repeat(64) }],
      }),
    ]) {
      const parsed = parseScriptFile(bad);
      expect(parsed.ok).toBe(false);
      if (!parsed.ok) expect(parsed.error.length).toBeGreaterThan(3);
    }
  });

  it("shows the imported source and waits for confirmation before saving", async () => {
    const instance = createInstance(SDK_SCRIPT_ID)!;
    saveScript({ id: instance.uid, name: "Source", source: validScript("local") });
    const raw = exportScriptFile(readScripts().find((item) => item.id === instance.uid)!);
    render(
      <SourceDialog
        instance={instance}
        onUpdate={() => undefined}
        onClose={() => undefined}
      />,
    );
    await waitForScriptEditor();
    const input = screen.getByLabelText("Import script file") as HTMLInputElement;
    const file = new File([raw], "source.json", { type: "application/json" });
    fireEvent.change(input, { target: { files: [file] } });

    await waitFor(() => expect(screen.getByText(/Save imported draft/i)).toBeInTheDocument(), {
      timeout: 5_000,
    });
    expect(
      document.querySelector("[data-import-source]")?.textContent,
      "preview shows the source",
    ).toBe(validScript("local"));
    expect(readScripts().find((item) => item.id === instance.uid)?.versions).toHaveLength(1);

    fireEvent.click(screen.getByRole("button", { name: "Save imported draft" }));
    await waitFor(() =>
      expect(
        readScripts().find((item) => item.id === instance.uid)?.versions?.[0]?.author,
      ).toBe("import"),
    );
    expect(readScripts().find((item) => item.id === instance.uid)?.appliedVersion).toBeUndefined();
    expect(scriptEditorText()).toBe(validScript("local"));
  });

  it("keeps imported drafts bound to the placed script so Apply updates the chart", async () => {
    saveScript({ id: "file-origin", name: "File origin", source: validScript("imported") });
    const raw = exportScriptFile(readScripts().find((item) => item.id === "file-origin")!);
    const instance = createInstance(SDK_SCRIPT_ID)!;
    const updates: Array<Record<string, unknown>> = [];
    render(
      <SourceDialog
        instance={instance}
        onUpdate={(patch) => updates.push(patch as Record<string, unknown>)}
        onClose={() => undefined}
      />,
    );
    await waitForScriptEditor();
    const input = screen.getByLabelText("Import script file") as HTMLInputElement;
    fireEvent.change(input, {
      target: { files: [new File([raw], "origin.json", { type: "application/json" })] },
    });
    await waitFor(() => expect(screen.getByText(/Save imported draft/i)).toBeInTheDocument(), {
      timeout: 5_000,
    });
    fireEvent.click(screen.getByRole("button", { name: "Save imported draft" }));

    const imported = readScripts().find((item) => item.id === instance.uid);
    expect(imported?.source).toBe(validScript("imported"));
    expect(imported?.versions?.[0]?.author).toBe("import");
    expect(imported?.appliedVersion).toBeUndefined();

    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(readScripts().find((item) => item.id === instance.uid)?.appliedVersion).toBe(1);
    expect(updates.at(-1)?.source).toBe(validScript("imported"));
  });

  it("refuses a malformed import in the dialog without touching storage", async () => {
    const instance = createInstance(SDK_SCRIPT_ID)!;
    render(
      <SourceDialog
        instance={instance}
        onUpdate={() => undefined}
        onClose={() => undefined}
      />,
    );
    await waitForScriptEditor();
    const input = screen.getByLabelText("Import script file") as HTMLInputElement;
    fireEvent.change(input, {
      target: { files: [new File(["not json"], "bad.json", { type: "application/json" })] },
    });
    await waitFor(() => expect(screen.getByText(/not a script file|invalid/i)).toBeInTheDocument());
    expect(readScripts()).toHaveLength(0);
  });
});
