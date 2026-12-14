// 68.1 — the hygiene gate. The fixtures hold one sample per pattern; the real
// tree must be clean. A guard that only ever passes is a comment.
import { describe, expect, it } from "vitest";

import { scanFixture, scanTree } from "../../scripts/check-identifiers.mjs";

const cases: Array<[file: string, name: string]> = [
  ["rfc1918.txt", "rfc1918"],
  ["link-local.txt", "link-local"],
  ["zerotier.txt", "zerotier"],
  ["password-auth.txt", "password-auth"],
  ["ctid.txt", "ctid"],
  ["account-login.txt", "account-login"],
];

describe("identifier guard (68.1)", () => {
  it.each(cases)("refuses %s as %s", (file, name) => {
    expect(scanFixture(file).some((problem: string) => problem.endsWith(`matches ${name}`))).toBe(
      true,
    );
  });

  it("passes every tracked file", () => {
    expect(scanTree()).toEqual([]);
  });
});
