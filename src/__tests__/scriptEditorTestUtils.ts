import { EditorView } from "@codemirror/view";
import { act, screen } from "@testing-library/react";

/** Resolve from a DOM mutation instead of a wall-clock polling deadline. */
function waitForDom<T>(read: () => T | null): Promise<T> {
  const found = read();
  if (found != null) return Promise.resolve(found);
  return new Promise<T>((resolve) => {
    const check = () => {
      const value = read();
      if (value == null) return;
      observer.disconnect();
      resolve(value);
    };
    const observer = new MutationObserver(check);
    observer.observe(document.body, { childList: true, subtree: true, attributes: true });
  });
}

/** The CodeMirror view behind the source editor, once its lazy chunk loads. */
export async function waitForScriptEditor(
  label = "Indicator source",
): Promise<EditorView> {
  // A slow lazy chunk must not race a one-second polling deadline.
  const dom = await waitForDom(() => {
    const element = screen.queryByLabelText(label);
    return element ?? null;
  });
  return waitForDom(() => {
    const view = EditorView.findFromDOM(dom);
    return view ?? null;
  });
}

export function scriptEditorView(label = "Indicator source"): EditorView {
  const dom = screen.getByLabelText(label);
  const view = EditorView.findFromDOM(dom);
  if (!view) throw new Error("CodeMirror view not found");
  return view;
}

export function setScriptEditorText(text: string, label = "Indicator source"): void {
  const view = scriptEditorView(label);
  act(() => {
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } });
  });
}

export function scriptEditorText(label = "Indicator source"): string {
  return scriptEditorView(label).state.doc.toString();
}
