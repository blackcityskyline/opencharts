import { EditorView } from "@codemirror/view";
import { act, screen, waitFor } from "@testing-library/react";

/** The CodeMirror view behind the source editor, once its lazy chunk loads. */
export async function waitForScriptEditor(
  label = "Indicator source",
): Promise<EditorView> {
  const dom = await waitFor(() => {
    const element = screen.getByLabelText(label);
    if (!element) throw new Error("editor label not found");
    return element;
  });
  return waitFor(() => {
    const view = EditorView.findFromDOM(dom);
    if (!view) throw new Error("CodeMirror view not found");
    return view;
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
