/**
 * The sandbox Worker entry (`docs/EXTENSIBILITY.md` → Browser sandbox).
 *
 * It receives one run per message, loads the script source and returns a
 * `ScriptResult`. It never throws: a broken declaration, a throwing bar or a
 * limit breach all come back as `{error}` so the terminal can show a chip.
 *
 * Bundled to `public/sandbox/worker.js` by `scripts/build-sandbox-worker.mjs`
 * and started from a blob URL inside the opaque-origin iframe.
 */
import { DeclarationError, loadScript, Runner, type ScriptError, type ScriptResult } from "../runtime";
import { TypeScriptStripError, scriptErrorLocation } from "../typescript";
import { invalidRun, type RunMessage } from "./protocol";

export interface RunReply {
  id: number;
  result?: ScriptResult;
  error?: ScriptError;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** One run, no exceptions. The reply always carries the request id. */
export function handleRun(value: unknown): RunReply {
  const id = isRecord(value) && typeof value.id === "number" ? value.id : 0;
  const problem = invalidRun(value);
  if (problem) return { id, error: { kind: "host", message: problem } };
  const message = value as RunMessage;
  const options = message.options ?? {};
  try {
    const script = loadScript(message.source);
    const runner = new Runner(script, {
      symbol: options.symbol,
      timeframe: options.timeframe,
      tickSize: options.tickSize,
      inputs: options.inputs,
      limits: options.limits,
      live: options.live,
    });
    return { id, result: runner.run(message.candles, options.forming) };
  } catch (error) {
    const location = scriptErrorLocation(error, "oc-script");
    return {
      id,
      error: {
        kind:
          error instanceof DeclarationError ||
          error instanceof SyntaxError ||
          error instanceof TypeScriptStripError
            ? "compile"
            : "runtime",
        message: messageOf(error),
        ...(location ?? {}),
      },
    };
  }
}

interface WorkerScope {
  postMessage(message: unknown): void;
  addEventListener(type: "message", listener: (event: { data: unknown }) => void): void;
}

/**
 * Wires the worker to its message port. Called from the bundled entry.
 *
 * The blocked global names in `runtime.ts` are a friendly error, not the
 * security boundary: this Worker inherits the sandbox page's CSP, the page's
 * origin is opaque, and `public/sandbox/host.js` refuses to start a Worker at
 * all when its probe finds the CSP header missing (30.12).
 */
export function startWorker(scope: WorkerScope): void {
  scope.addEventListener("message", (event) => {
    const reply = handleRun(event.data);
    scope.postMessage({ type: "result", ...reply });
  });
}

// The bundle is an IIFE, so this runs once in the Worker global; importing the
// module in a test or in the window does nothing.
const maybeWorker = self as unknown as { importScripts?: unknown; document?: unknown };
if (
  typeof self !== "undefined" &&
  typeof maybeWorker.importScripts === "function" &&
  maybeWorker.document === undefined
) {
  startWorker(self as unknown as WorkerScope);
}
