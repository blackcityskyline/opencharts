// 71.2 — the intake guard scanner: the issue path prints pattern names only,
// never the matched value, so the workflow comment cannot republish a secret.
import { describe, expect, it } from "vitest";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { execFileSync } from "node:child_process";

import clean from "../../scripts/fixtures/identifiers/issue-clean.txt?raw";
import hit from "../../scripts/fixtures/identifiers/issue-hit.txt?raw";
import { stdinReport } from "../../scripts/check-identifiers.mjs";

const runtime = globalThis as unknown as { process: { execPath: string } };
const script = "scripts/check-identifiers.mjs";
const sample = ["10", "20", "30", "40"].join(".");

describe("issue intake guard (71.2)", () => {
  it("prints nothing for a clean issue", () => {
    expect(stdinReport(clean)).toBe("");
  });

  it("prints only the matched pattern names", () => {
    const out = stdinReport(hit);
    expect(out).toBe("rfc1918\npassword-auth\naccount-login\n");
    expect(out).not.toContain(sample);
    expect(out).not.toContain("12345678");
  });

  it("names each pattern once even if it matches twice", () => {
    expect(stdinReport(`${sample} and ${sample}`)).toBe("rfc1918\n");
  });

  it("runs the CLI in stdin mode: clean exits 0, a hit exits 1 with names only", () => {
    expect(
      execFileSync(runtime.process.execPath, [script, "--stdin"], {
        input: clean,
        encoding: "utf8",
      }),
    ).toBe("");
    try {
      execFileSync(runtime.process.execPath, [script, "--stdin"], {
        input: hit,
        encoding: "utf8",
      });
      expect.unreachable("a hit must exit non-zero");
    } catch (error) {
      const result = error as { status: number; stdout: string };
      expect(result.status).toBe(1);
      expect(result.stdout).toBe("rfc1918\npassword-auth\naccount-login\n");
    }
  });
});
