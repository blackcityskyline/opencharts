/**
 * Erasable TypeScript stripping for scripts (ROADMAP 56.5b).
 *
 * Runtime stays JavaScript: this pure function removes types and type-only
 * declarations through sucrase (chosen in `docs/spikes/ts-strip.md`), refuses
 * decorators and preserves original line numbers so runtime errors point at
 * the script the author wrote. The same bundle runs in the browser sandbox and
 * the server QuickJS host; sucrase itself lowers enums with full TS semantics.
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
    ? new RegExp(`(?:${sourceName}\\.js|<input>):(\\d+):(\\d+)`).exec(error.stack)
    : null;
  if (stackMatch) {
    const generatedLine = Number(stackMatch[1]);
    const column = Number(stackMatch[2]);
    if (!Number.isFinite(generatedLine) || !Number.isFinite(column)) return null;
    // The function wrapper adds two header lines.
    return { line: Math.max(1, generatedLine - 2), column };
  }
  // Sucrase / V8 syntax errors carry `(line:column)` in the message.
  const messageMatch = /\((\d+):(\d+)\)/.exec(error.message);
  if (!messageMatch) return null;
  const line = Number(messageMatch[1]);
  const column = Number(messageMatch[2]);
  return Number.isFinite(line) && Number.isFinite(column) ? { line, column } : null;
}

/**
 * Replace comments (and optionally string bodies) with spaces while keeping
 * the exact length and newlines, so regex index -> line/column mapping stays
 * identical to the original source.
 */
function maskNonCode(source: string, blankStrings: boolean): string {
  const out = source.split("");
  let index = 0;
  const blank = (start: number, end: number) => {
    for (let i = start; i < end; i += 1) {
      if (source[i] !== "\n") out[i] = " ";
    }
  };
  while (index < source.length) {
    const ch = source[index]!;
    const next = source[index + 1];
    if (ch === "/" && next === "/") {
      const start = index;
      while (index < source.length && source[index] !== "\n") index += 1;
      blank(start, index);
      continue;
    }
    if (ch === "/" && next === "*") {
      const start = index;
      index += 2;
      while (index < source.length && !(source[index] === "*" && source[index + 1] === "/")) {
        index += 1;
      }
      index = Math.min(source.length, index + 2);
      blank(start, index);
      continue;
    }
    if (ch === "'" || ch === '"' || ch === "`") {
      const quote = ch;
      const start = index;
      index += 1;
      while (index < source.length) {
        const current = source[index]!;
        if (current === "\\") {
          index += 2;
          continue;
        }
        index += 1;
        if (current === quote) break;
      }
      if (blankStrings) blank(start, index);
      continue;
    }
    if (blankStrings && ch === "/") {
      let previous = index - 1;
      while (previous >= 0 && /\s/.test(source[previous]!)) previous -= 1;
      const prev = previous >= 0 ? source[previous]! : "";
      if (prev === "" || "=(:,![&|?{};+-*~^%<>".includes(prev)) {
        const start = index;
        let inClass = false;
        index += 1;
        while (index < source.length) {
          const current = source[index]!;
          if (current === "\\") {
            index += 2;
            continue;
          }
          if (current === "[") inClass = true;
          else if (current === "]") inClass = false;
          else if (current === "/" && !inClass) {
            index += 1;
            break;
          } else if (current === "\n") break;
          index += 1;
        }
        blank(start, index);
        continue;
      }
    }
    index += 1;
  }
  return out.join("");
}

function assertNoDecorators(source: string): void {
  const withoutLiterals = maskNonCode(source, true);
  if (/(^|[^\w$])@[A-Za-z_$][\w$]*/.test(withoutLiterals)) {
    throw new TypeScriptStripError("decorators are not supported in scripts");
  }
}

/** Strip TS syntax while preserving line numbers; plain JS returns unchanged. */
export function stripTypeScript(source: string): string {
  assertNoDecorators(source);
  try {
    return transform(source, {
      transforms: ["typescript"],
      disableESTransforms: true,
    }).code;
  } catch (error) {
    const message = error instanceof Error ? error.message.split("\n")[0] : String(error);
    throw new TypeScriptStripError(`TypeScript could not be stripped: ${message}`);
  }
}

interface TypeDiagnostic {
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
  "modify", "breakEven", "trail", "exitAt", "plot", "mark",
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

function inputKeys(code: string): string[] {
  const keys: string[] = [];
  const match = /\binputs\s*:\s*\{/.exec(code);
  if (!match) return keys;
  let index = match.index + match[0].length;
  let depth = 1;
  let current = "";
  const flush = () => {
    const key = /^(?:readonly\s+)?([A-Za-z_$][\w$]*)\s*[?:]/.exec(current.trim());
    if (key?.[1] && !keys.includes(key[1])) keys.push(key[1]);
    current = "";
  };
  for (; index < code.length; index += 1) {
    const ch = code[index]!;
    if (ch === "{" || ch === "(" || ch === "[") {
      depth += 1;
      current += ch;
      continue;
    }
    if (ch === "}" || ch === ")" || ch === "]") {
      depth -= 1;
      if (depth === 0) break;
      current += ch;
      continue;
    }
    if (ch === "," && depth === 1) {
      flush();
      continue;
    }
    current += ch;
  }
  flush();
  return keys;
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
  const code = maskNonCode(source, true);
  const text = maskNonCode(source, false);
  const isStrategy = /\bstrategy\s*\(/.test(code);
  const allowed = isStrategy ? STRATEGY_FIELDS : INDICATOR_FIELDS;
  const localContext = /\b(?:const|let|var|function|class)\s+c\b/.test(code);
  const declaredInputs = inputKeys(code);
  let match: RegExpExecArray | null;
  if (!localContext) {
    const ctx = /(?<![\w$.])c\.([A-Za-z_$][\w$]*)\b/g;
    while ((match = ctx.exec(code))) {
      const field = match[1]!;
      if (!allowed.has(field)) {
        const { line, column } = lineCol(source, match.index);
        diagnostics.push({ line, column, message: `no such field '${field}' on context c` });
      }
    }
    const ta = /(?<![\w$.])c\.ta\.([A-Za-z_$][\w$]*)\b/g;
    while ((match = ta.exec(code))) {
      const field = match[1]!;
      if (!TA_FIELDS.has(field)) {
        const { line, column } = lineCol(source, match.index);
        diagnostics.push({ line, column, message: `no such field '${field}' on c.ta` });
      }
    }
    const inputs = /(?<![\w$.])c\.inputs\.([A-Za-z_$][\w$]*)\b/g;
    while ((match = inputs.exec(code))) {
      const field = match[1]!;
      if (!declaredInputs.includes(field)) {
        const { line, column } = lineCol(source, match.index);
        diagnostics.push({
          line,
          column,
          message: `no such field '${field}' on c.inputs`,
        });
      }
    }
    const plotArg =
      /\bc\.plot\s*\(\s*(?:`[^`]*`|"[^"]*"|'[^']*')[^,]*,\s*("[^"]*"|'[^']*'|`[^`]*`)/g;
    while ((match = plotArg.exec(text))) {
      if (code[match.index] === " ") continue;
      const { line, column } = lineCol(source, match.index);
      diagnostics.push({
        line,
        column,
        message: "Type 'string' is not assignable to type 'number'",
      });
    }
  }
  const typed =
    /\b(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*:\s*(number|string|boolean)\s*=\s*("[^"]*"|'[^']*'|`[^`]*`|true|false|-?\d+(?:\.\d+)?)/g;
  while ((match = typed.exec(text))) {
    if (code[match.index] === " ") continue;
    const declared = match[2]!;
    const literal = match[3]!;
    const actual =
      /^["'`]/.test(literal)
        ? "string"
        : literal === "true" || literal === "false"
          ? "boolean"
          : "number";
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
