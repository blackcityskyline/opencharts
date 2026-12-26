/**
 * Erasable TypeScript stripping for scripts (ROADMAP 56.5b).
 *
 * Runtime stays JavaScript: this pure function removes types and type-only
 * declarations through sucrase (chosen in `docs/spikes/ts-strip.md`), lowers
 * enums to objects, refuses decorators and preserves original line numbers so
 * runtime errors point at the script the author wrote. The same bundle runs in
 * the browser sandbox and the server QuickJS host.
 */
import { transform } from "sucrase";

export class TypeScriptStripError extends Error {}

/** Map a V8/QuickJS stack frame for a compiled script back to its source line. */
export function scriptErrorLocation(
  error: unknown,
  sourceName = "oc-script",
): { line: number; column: number } | null {
  if (!(error instanceof Error)) return null;
  const stackMatch = error.stack
    ? new RegExp(`${sourceName}\\.js:(\\d+):(\\d+)`).exec(error.stack)
    : null;
  if (stackMatch) {
    const generatedLine = Number(stackMatch[1]);
    const column = Number(stackMatch[2]);
    if (!Number.isFinite(generatedLine) || !Number.isFinite(column)) return null;
    // `new Function` wraps the body in two header lines.
    return { line: Math.max(1, generatedLine - 2), column };
  }
  // Sucrase / V8 syntax errors carry `(line:column)` in the message.
  const messageMatch = /\((\d+):(\d+)\)/.exec(error.message);
  if (!messageMatch) return null;
  const line = Number(messageMatch[1]);
  const column = Number(messageMatch[2]);
  return Number.isFinite(line) && Number.isFinite(column) ? { line, column } : null;
}

function lowerEnums(source: string): string {
  const regex = /\b(const\s+)?enum\s+([A-Za-z_$][\w$]*)\s*\{([\s\S]*?)\}/g;
  return source.replace(regex, (match, _constKw, name: string, body: string) => {
    const members: string[] = [];
    let next = 0;
    for (const raw of body.split(",")) {
      const item = raw.trim();
      if (!item) continue;
      const eq = item.indexOf("=");
      if (eq === -1) {
        members.push(`${item}: ${next}`);
        next += 1;
      } else {
        const key = item.slice(0, eq).trim();
        const value = item.slice(eq + 1).trim();
        members.push(`${key}: ${value}`);
        if (/^-?\d+$/.test(value)) next = Number(value) + 1;
      }
    }
    const lines = (match.match(/\n/g) ?? []).length;
    return `const ${name} = { ${members.join(", ")} };${"\n".repeat(lines)}`;
  });
}

function assertNoDecorators(source: string): void {
  const withoutLiterals = source
    .replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, " "))
    .replace(/\/\/[^\n]*/g, (m) => " ".repeat(m.length))
    .replace(/(["'`])(?:\\.|(?!\1)[^\\])*\1/g, (m) => m.replace(/[^\n]/g, " "));
  const decorator = /(^|[;{}\n])\s*@[A-Za-z_$][\w$]*/.exec(withoutLiterals);
  if (decorator) {
    throw new TypeScriptStripError("decorators are not supported in scripts");
  }
}

/** Strip TS syntax while preserving line numbers; plain JS returns unchanged. */
export function stripTypeScript(source: string): string {
  assertNoDecorators(source);
  const lowered = lowerEnums(source);
  try {
    return transform(lowered, {
      transforms: ["typescript"],
      disableESTransforms: true,
    }).code;
  } catch (error) {
    const message = error instanceof Error ? error.message.split("\n")[0] : String(error);
    throw new TypeScriptStripError(`TypeScript could not be stripped: ${message}`);
  }
}

export interface TypeDiagnostic {
  line: number;
  column: number;
  message: string;
}

const INDICATOR_FIELDS = new Set([
  "i", "time", "open", "high", "low", "close", "volume", "hl2", "hlc3", "ohlc4",
  "isLast", "isForming", "symbol", "timeframe", "tickSize", "inputs", "ta",
  "derive", "var", "request", "plot", "hline", "bg", "mark", "draw", "alert", "log",
]);
const STRATEGY_FIELDS = new Set([
  "now", "step", "symbol", "spec", "inputs", "account", "price", "bid", "ask",
  "session", "ta", "series", "indicator", "state", "random", "log", "bars",
  "forming", "calendar", "symbols", "order", "oco", "close", "closeAll",
  "modify", "breakEven", "trail", "exitAt",
]);
const TA_FIELDS = new Set([
  "sma", "ema", "rma", "wma", "rsi", "atr", "tr", "stdev", "highest", "lowest",
  "change", "crossover", "crossunder", "cross",
]);

function lineCol(source: string, index: number): { line: number; column: number } {
  const before = source.slice(0, index);
  const line = before.split("\n").length;
  const last = before.lastIndexOf("\n");
  return { line, column: index - last };
}

/** A lightweight, syntax-only check used by MCP `script_check` (never a run gate). */
export function checkTypeScript(source: string): TypeDiagnostic[] {
  const diagnostics: TypeDiagnostic[] = [];
  try {
    stripTypeScript(source);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    const loc = /\((\d+):(\d+)\)/.exec(message);
    diagnostics.push({
      line: loc ? Number(loc[1]) : 1,
      column: loc ? Number(loc[2]) : 1,
      message,
    });
    return diagnostics;
  }
  const isStrategy = /\bstrategy\s*\(/.test(source);
  const allowed = isStrategy ? STRATEGY_FIELDS : new Set([...INDICATOR_FIELDS, ...(source.includes("c.order(") ? STRATEGY_FIELDS : [])]);
  let match: RegExpExecArray | null;
  const ctx = /(?<![\w$.])c\.([A-Za-z_$][\w$]*)\b/g;
  while ((match = ctx.exec(source))) {
    const field = match[1]!;
    if (!allowed.has(field)) {
      const { line, column } = lineCol(source, match.index);
      diagnostics.push({ line, column, message: `no such field '${field}' on context c` });
    }
  }
  const ta = /(?<![\w$.])c\.ta\.([A-Za-z_$][\w$]*)\b/g;
  while ((match = ta.exec(source))) {
    const field = match[1]!;
    if (!TA_FIELDS.has(field)) {
      const { line, column } = lineCol(source, match.index);
      diagnostics.push({ line, column, message: `no such field '${field}' on c.ta` });
    }
  }
  const typed = /\b(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*:\s*(number|string|boolean)\s*=\s*("[^"]*"|'[^']*'|`[^`]*`|true|false|-?\d+(?:\.\d+)?)/g;
  while ((match = typed.exec(source))) {
    const declared = match[2]!;
    const literal = match[3]!;
    const actual = /^["'`]/.test(literal) ? "string" : literal === "true" || literal === "false" ? "boolean" : "number";
    if (declared !== actual) {
      const { line, column } = lineCol(source, match.index);
      diagnostics.push({
        line,
        column,
        message: `Type '${actual}' is not assignable to type '${declared}'`,
      });
    }
  }
  return diagnostics.sort((a, b) => a.line - b.line || a.column - b.column);
}
