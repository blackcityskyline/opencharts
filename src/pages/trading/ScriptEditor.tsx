import {
  autocompletion,
  closeBrackets,
  type CompletionContext,
  type CompletionResult,
  type Completion,
} from "@codemirror/autocomplete";
import { history, historyKeymap, defaultKeymap, indentWithTab } from "@codemirror/commands";
import { javascript } from "@codemirror/lang-javascript";
import {
  bracketMatching,
  defaultHighlightStyle,
  indentOnInput,
  syntaxHighlighting,
} from "@codemirror/language";
import { EditorState, StateEffect, StateField, type Text } from "@codemirror/state";
import {
  Decoration,
  EditorView,
  WidgetType,
  type DecorationSet,
  drawSelection,
  dropCursor,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
} from "@codemirror/view";
import { useEffect, useRef } from "react";
import type { ScriptError } from "../../sdk/runtime.ts";
import { TOKENS } from "../../styles/tokens.ts";

/**
 * The script editor (`docs/ROADMAP.md` 73.3).
 *
 * CodeMirror is loaded only when the source modal opens, so its weight stays
 * out of the initial payload. The completion list is the SDK surface from
 * `docs/INDICATOR_SDK.md`, and runtime errors are placed on their source line
 * with the bar number the runner reported.
 */

export interface ScriptEditorError extends ScriptError {
  /** 1-based source line; absent for errors that carry no location. */
  line?: number;
  column?: number;
}

import sdkDeclaration from "../../sdk/sdk.d.ts?raw";

/** The text between the opening `{` of a declaration and its matching `}`. */
function blockAfter(source: string, marker: string): string {
  const start = source.indexOf(marker);
  if (start === -1) return "";
  const open = source.indexOf("{", start + marker.length - 1);
  if (open === -1) return "";
  let depth = 0;
  for (let index = open; index < source.length; index += 1) {
    if (source[index] === "{") depth += 1;
    else if (source[index] === "}") {
      depth -= 1;
      if (depth === 0) return source.slice(open + 1, index);
    }
  }
  return "";
}

function topLevelStatements(block: string): string[] {
  const statements: string[] = [];
  let current = "";
  let paren = 0;
  let brace = 0;
  let bracket = 0;
  let angle = 0;
  let quote: string | null = null;
  for (let index = 0; index < block.length; index += 1) {
    const ch = block[index]!;
    if (quote) {
      current += ch;
      if (ch === "\\") {
        index += 1;
        current += block[index] ?? "";
      } else if (ch === quote) {
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'" || ch === "`") {
      quote = ch;
      current += ch;
      continue;
    }
    if (ch === "(") paren += 1;
    else if (ch === ")") paren = Math.max(0, paren - 1);
    else if (ch === "{") brace += 1;
    else if (ch === "}") brace = Math.max(0, brace - 1);
    else if (ch === "[") bracket += 1;
    else if (ch === "]") bracket = Math.max(0, bracket - 1);
    else if (ch === "<") angle += 1;
    else if (ch === ">") angle = Math.max(0, angle - 1);
    if (ch === ";" && paren === 0 && brace === 0 && bracket === 0 && angle === 0) {
      if (current.trim()) statements.push(current.trim());
      current = "";
      continue;
    }
    current += ch;
  }
  if (current.trim()) statements.push(current.trim());
  return statements;
}

function memberNames(block: string, propertyOnly = false): string[] {
  const names: string[] = [];
  for (const statement of topLevelStatements(block)) {
    const match = propertyOnly
      ? /^(?:readonly\s+)?([A-Za-z_$][\w$]*)\s*[?:]/.exec(statement)
      : /^([A-Za-z_$][\w$]*)\s*(?:<[^>]*>)?\s*\(/.exec(statement);
    if (match?.[1] && !names.includes(match[1])) names.push(match[1]);
  }
  return names;
}

function sdkSurface(): Array<[string, string, string]> {
  const ta = memberNames(blockAfter(sdkDeclaration, "interface Ta "));
  const context = blockAfter(sdkDeclaration, "interface ScriptContext<");
  const draw = blockAfter(context, "draw:");
  const contextWithoutDraw = context.replace(/draw\s*:\s*\{[\s\S]*?\};/, "");
  const contextMethods = memberNames(contextWithoutDraw);
  const contextProperties = memberNames(contextWithoutDraw, true);
  const inputs = memberNames(blockAfter(sdkDeclaration, "declare const input:"), true);
  const rows: Array<[string, string, string]> = [];
  for (const name of ta) rows.push([`ta.${name}`, `ta.${name}()`, "ta"]);
  for (const name of contextProperties) rows.push([`c.${name}`, `c.${name}`, "context"]);
  for (const name of contextMethods) rows.push([`c.${name}`, `c.${name}()`, "context"]);
  rows.push(["c.ta", "c.ta", "technical analysis"]);
  rows.push(["c.draw", "c.draw", "drawing"]);
  for (const name of memberNames(draw)) rows.push([`draw.${name}`, `draw.${name}(opts)`, "drawing"]);
  for (const name of inputs) rows.push([`input.${name}`, `input.${name}(def, opts)`, "input"]);
  return rows;
}

const SDK_SURFACE = sdkSurface();

// eslint-disable-next-line react-refresh/only-export-components
export const SCRIPT_COMPLETIONS: Completion[] = SDK_SURFACE.map(([label, apply, detail]) => ({
  label,
  apply,
  detail,
  type: label.startsWith("input.") || label.startsWith("ta.") || label.startsWith("draw.")
    ? "function"
    : "property",
}));

/** Completions matching the identifier path under the cursor (`ta.`, `c.plot`). */
// eslint-disable-next-line react-refresh/only-export-components
export function completionSource(context: CompletionContext): CompletionResult | null {
  const word = context.matchBefore(/[A-Za-z_$][\w$]*(?:\.[\w$]*)?/);
  if (!word) return null;
  if (word.from === context.pos && !context.explicit) return null;
  const typed = word.text.toLowerCase();
  const options = SCRIPT_COMPLETIONS.filter((entry) =>
    entry.label.toLowerCase().startsWith(typed),
  );
  if (options.length === 0) return null;
  return { from: word.from, options };
}

class ErrorLineWidget extends WidgetType {
  constructor(
    readonly line: number,
    readonly text: string,
  ) {
    super();
  }

  eq(other: ErrorLineWidget): boolean {
    return other.line === this.line && other.text === this.text;
  }

  toDOM(): HTMLElement {
    const element = document.createElement("div");
    element.setAttribute("data-error-line", String(this.line));
    element.className = "cm-error-widget";
    element.textContent = this.text;
    return element;
  }
}

function errorMessage(error: ScriptEditorError): string {
  const bar = error.bar === undefined ? "" : ` (bar ${error.bar})`;
  return `${error.message}${bar}`;
}

const setErrorLine = StateEffect.define<ScriptEditorError | null>();

function errorDecorations(
  error: ScriptEditorError | null,
  doc: Text,
): DecorationSet {
  if (!error || error.line === undefined) return Decoration.none;
  const lineNumber = Math.max(1, Math.min(error.line, doc.lines));
  const line = doc.line(lineNumber);
  return Decoration.set(
    [
      Decoration.line({ class: "cm-error-line" }).range(line.from),
      Decoration.widget({
        widget: new ErrorLineWidget(lineNumber, errorMessage(error)),
        side: 1,
      }).range(line.to),
    ],
    true,
  );
}

const errorField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(decorations, transaction) {
    let next = decorations.map(transaction.changes);
    for (const effect of transaction.effects) {
      if (effect.is(setErrorLine)) {
        next = errorDecorations(effect.value, transaction.state.doc);
      }
    }
    return next;
  },
});

const editorTheme = EditorView.theme({
  "&": {
    height: "100%",
    fontSize: "11px",
    backgroundColor: "transparent",
    color: "inherit",
  },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": {
    fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
    lineHeight: "1.25rem",
    overflow: "auto",
  },
  ".cm-content": { padding: "8px 0", caretColor: "currentColor" },
  ".cm-line": { padding: "0 8px 0 6px" },
  ".cm-gutters": {
    backgroundColor: "transparent",
    color: "rgba(148, 163, 184, 0.55)",
    border: "none",
  },
  ".cm-activeLine": { backgroundColor: "rgba(148, 163, 184, 0.08)" },
  ".cm-activeLineGutter": { backgroundColor: "transparent" },
  ".cm-error-line": { backgroundColor: "rgba(239, 68, 68, 0.16)" },
  ".cm-error-widget": {
    color: TOKENS.errorText,
    padding: "2px 8px 4px 6px",
    fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
    fontSize: "11px",
    whiteSpace: "pre-wrap",
  },
});

interface ScriptEditorProps {
  value: string;
  onChange: (value: string) => void;
  onSave?: () => void;
  error?: ScriptEditorError | null;
  ariaLabel?: string;
}

export function ScriptEditor({
  value,
  onChange,
  onSave,
  error = null,
  ariaLabel = "Indicator source",
}: ScriptEditorProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const onChangeRef = useRef(onChange);
  const onSaveRef = useRef(onSave);
  useEffect(() => {
    onChangeRef.current = onChange;
    onSaveRef.current = onSave;
  }, [onChange, onSave]);

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    const view = new EditorView({
      parent: host,
      state: EditorState.create({
        doc: value,
        extensions: [
          lineNumbers(),
          highlightActiveLineGutter(),
          history(),
          drawSelection(),
          dropCursor(),
          indentOnInput(),
          bracketMatching(),
          closeBrackets(),
          javascript(),
          syntaxHighlighting(defaultHighlightStyle, { fallback: true }),
          autocompletion({ override: [completionSource], activateOnTyping: true }),
          keymap.of([
            {
              key: "Mod-s",
              preventDefault: true,
              run: () => {
                onSaveRef.current?.();
                return true;
              },
            },
            ...defaultKeymap,
            ...historyKeymap,
            indentWithTab,
          ]),
          EditorView.updateListener.of((update) => {
            if (update.docChanged) onChangeRef.current(update.state.doc.toString());
          }),
          EditorView.contentAttributes.of({
            "aria-label": ariaLabel,
            spellcheck: "false",
          }),
          editorTheme,
          errorField,
          EditorView.decorations.from(errorField),
        ],
      }),
    });
    viewRef.current = view;
    return () => {
      view.destroy();
      viewRef.current = null;
    };
    // The editor is created once; prop updates are synced by the effects below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ariaLabel]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    if (value === view.state.doc.toString()) return;
    view.dispatch({
      changes: { from: 0, to: view.state.doc.length, insert: value },
    });
  }, [value]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({ effects: setErrorLine.of(error) });
  }, [error]);

  return <div ref={hostRef} data-script-editor className="h-full min-h-0 w-full overflow-hidden" />;
}
