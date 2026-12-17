// 71.1 — the bug issue form, blank-issue setting and label list.
import { describe, expect, it } from "vitest";

import config from "../../.github/ISSUE_TEMPLATE/config.yml?raw";
import form from "../../.github/ISSUE_TEMPLATE/bug.yml?raw";
import labelsYml from "../../.github/labels.yml?raw";

/** The block of a form item by its `id:` key (up to the next item or EOF). */
function formItem(source: string, id: string): string {
  const match = source.match(
    new RegExp(`- type: [a-z]+\\n\\s+id: ${id}\\n[\\s\\S]*?(?=\\n\\s+- type:|$)`),
  );
  return match?.[0] ?? "";
}

describe("issue intake form (71.1)", () => {
  it("has the required fields of a bug report", () => {
    for (const id of ["what-i-did", "expected", "got", "build", "area"]) {
      const item = formItem(form, id);
      expect(item, id).not.toBe("");
      expect(item, id).toContain("required: true");
    }
  });

  it("requires the no-secrets checkbox", () => {
    const item = formItem(form, "redaction");
    expect(item).toContain("type: checkboxes");
    expect(item).toContain("required: true");
  });

  it("keeps blank issues off", () => {
    expect(config).toMatch(/^blank_issues_enabled:\s*false$/m);
  });
});

describe("label list (71.1)", () => {
  const names = labelsYml
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.startsWith("- "))
    .map((line) => line.slice(2).replace(/^["']|["']$/g, ""));

  it("holds the labels the pipeline uses", () => {
    for (const name of [
      "bug",
      "money",
      "security",
      "ui",
      "data",
      "needs-triage",
      "accepted",
      "cannot-reproduce",
      "duplicate",
      "redact-me",
    ]) {
      expect(names).toContain(name);
    }
  });

  it("has no duplicate names", () => {
    expect(new Set(names).size).toBe(names.length);
  });
});
