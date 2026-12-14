//! The connection page's per-harness snippets (docs/ROADMAP.md → 51.11).
//!
//! One JSON file is the source for the page and for the conformance test: the
//! test sends each header set exactly as written here, so a snippet that stops
//! matching the server is a red gate, not a stale paragraph.
import content from "./harness-snippets.json";

export interface HarnessSnippet {
  id: string;
  label: string;
  note: string;
  text: string;
}

interface Harness {
  id: string;
  label: string;
  note: string;
  snippet: unknown;
}

/** The TLS paragraph every harness shares. */
export const HARNESS_TLS_NOTE: string = content.tls;

/** `{url}` is the one substitution; the token stays a placeholder. */
export function harnessSnippets(mcpUrl: string): HarnessSnippet[] {
  return (content.harnesses as Harness[]).map((harness) => ({
    id: harness.id,
    label: harness.label,
    note: harness.note,
    text:
      typeof harness.snippet === "string"
        ? harness.snippet.replaceAll("{url}", mcpUrl)
        : JSON.stringify(harness.snippet, null, 2).replaceAll("{url}", mcpUrl),
  }));
}
