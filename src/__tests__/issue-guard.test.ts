// 71.2 — the intake guard scanner: the issue path prints pattern names only,
// never the matched value, so the workflow comment cannot republish a secret.
import { describe, expect, it } from "vitest";

import clean from "../../scripts/fixtures/identifiers/issue-clean.txt?raw";
import hit from "../../scripts/fixtures/identifiers/issue-hit.txt?raw";
import { stdinReport } from "../../scripts/check-identifiers.mjs";

describe("issue intake guard (71.2)", () => {
  it("prints nothing for a clean issue", () => {
    expect(stdinReport(clean)).toBe("");
  });

  it("prints only the matched pattern names", () => {
    const out = stdinReport(hit);
    expect(out).toBe("rfc1918\npassword-auth\naccount-login\n");
    expect(out).not.toContain("10.20.30.40");
    expect(out).not.toContain("12345678");
  });

  it("names each pattern once even if it matches twice", () => {
    expect(stdinReport("10.0.0.1 and 10.0.0.2")).toBe("rfc1918\n");
  });
});
