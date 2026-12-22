/**
 * The parent side of the sandbox (`docs/EXTENSIBILITY.md` → Browser sandbox).
 *
 * One hidden iframe (`sandbox="allow-scripts"`, opaque origin) hosts the Worker
 * that runs scripts. Runs are serialized: the protocol is one request at a time.
 * A run that outlives its budget is killed by the iframe; the backstop here
 * throws the whole iframe away so a wedged page can never leak into the next run.
 */
import type { Candle, ScriptError, ScriptResult } from "../runtime";
import {
  HOST_PROTOCOL,
  invalidRun,
  isScriptResult,
  type ResultMessage,
  type RunMessage,
  type RunOptions,
} from "./protocol";

export class ScriptSandboxError extends Error {
  readonly kind: ScriptError["kind"];
  readonly bar?: number;
  readonly line?: number;
  readonly column?: number;

  constructor(error: ScriptError) {
    super(error.message);
    this.name = "ScriptSandboxError";
    this.kind = error.kind;
    if (error.bar !== undefined) this.bar = error.bar;
    if (error.line !== undefined) this.line = error.line;
    if (error.column !== undefined) this.column = error.column;
  }
}

export interface ScriptHost {
  run(source: string, candles: Candle[], options?: RunOptions): Promise<ScriptResult>;
  dispose(): void;
}

export interface ScriptHostConfig {
  /** Where the sandbox page lives; same origin, relative to the app root. */
  url?: string;
  /** Extra time on top of the script's own budget before the iframe is killed. */
  graceMs?: number;
  /** How long to wait for the iframe to announce itself. */
  readyMs?: number;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function createScriptHost(
  doc: Document = document,
  config: ScriptHostConfig = {},
): ScriptHost {
  const view = doc.defaultView;
  const url = config.url ?? "/sandbox/host.html";
  const graceMs = config.graceMs ?? 2000;
  const readyMs = config.readyMs ?? 10_000;

  let frame: HTMLIFrameElement | null = null;
  let ready: Promise<void> | null = null;
  let nextId = 1;
  let chain: Promise<unknown> = Promise.resolve();
  let disposed = false;
  const pending = new Map<
    number,
    { resolve: (result: ScriptResult) => void; reject: (error: Error) => void; timer: number }
  >();

  function receive(event: MessageEvent): void {
    if (!frame || event.source !== frame.contentWindow) return;
    const data = event.data;
    if (!isRecord(data) || data.type !== "result" || typeof data.id !== "number") return;
    const entry = pending.get(data.id);
    if (!entry) return;
    pending.delete(data.id);
    view?.clearTimeout(entry.timer);
    const message = data as unknown as ResultMessage;
    if (message.result !== undefined && isScriptResult(message.result)) entry.resolve(message.result);
    else if (message.error !== undefined) entry.reject(new ScriptSandboxError(message.error));
    else entry.reject(new Error("the sandbox returned a malformed result"));
  }

  function kill(reason?: Error): void {
    frame?.remove();
    frame = null;
    ready = null;
    for (const entry of pending.values()) {
      view?.clearTimeout(entry.timer);
      entry.reject(reason ?? new Error("the script sandbox was closed"));
    }
    pending.clear();
  }

  function open(): Promise<void> {
    if (disposed) return Promise.reject(new Error("the script host has been disposed"));
    if (ready) return ready;
    const iframe = doc.createElement("iframe");
    iframe.setAttribute("sandbox", "allow-scripts");
    iframe.setAttribute("aria-hidden", "true");
    iframe.setAttribute("title", "Script sandbox");
    iframe.src = url;
    iframe.hidden = true;
    frame = iframe;
    ready = new Promise<void>((resolve, reject) => {
      const timer = view?.setTimeout(() => {
        reject(new Error(`the script sandbox did not start within ${readyMs} ms`));
      }, readyMs);
      const onReady = (event: MessageEvent) => {
        if (event.source !== iframe.contentWindow) return;
        const data = event.data;
        if (!isRecord(data) || data.type !== "ready") return;
        view?.removeEventListener("message", onReady);
        view?.clearTimeout(timer);
        if (data.protocol !== HOST_PROTOCOL) {
          reject(new Error(`sandbox protocol ${String(data.protocol)} is not ${HOST_PROTOCOL}`));
          return;
        }
        resolve();
      };
      view?.addEventListener("message", onReady);
      doc.body.append(iframe);
    });
    ready.catch((error: Error) => {
      kill(error);
    });
    return ready;
  }

  async function execute(
    source: string,
    candles: Candle[],
    options: RunOptions,
  ): Promise<ScriptResult> {
    await open();
    if (!frame?.contentWindow) throw new Error("the script sandbox is not running");
    const id = nextId++;
    const message: RunMessage = { type: "run", id, source, candles, options };
    const problem = invalidRun(message);
    if (problem) throw new Error(`invalid run: ${problem}`);
    const timeout = (options.limits?.runMs ?? 1000) + graceMs;
    return new Promise<ScriptResult>((resolve, reject) => {
      const timer = view?.setTimeout(() => {
        pending.delete(id);
        const error = new ScriptSandboxError({
          kind: "limit",
          message: "script exceeded its time budget",
        });
        kill(error);
        reject(error);
      }, timeout);
      pending.set(id, { resolve, reject, timer: timer ?? 0 });
      frame!.contentWindow!.postMessage(message, "*");
    });
  }

  function run(source: string, candles: Candle[], options: RunOptions = {}): Promise<ScriptResult> {
    const task = chain.then(() => execute(source, candles, options));
    chain = task.then(
      () => undefined,
      () => undefined,
    );
    return task;
  }

  function dispose(): void {
    disposed = true;
    view?.removeEventListener("message", receive);
    kill();
  }

  view?.addEventListener("message", receive);
  return { run, dispose };
}
