// 66.2 — the gate that keeps every outbound client in the factory. The fixture
// under `scripts/fixtures/outbound` is a client built by hand: it must be caught,
// and the real tree must be clean.
import { describe, expect, it } from "vitest";

import { scan } from "../../scripts/check-outbound.mjs";

describe("outbound factory gate (66.2)", () => {
  it("catches a direct client and a bare dial in the fixtures", () => {
    const issues = scan("scripts/fixtures/outbound");
    expect(issues.map((issue) => issue.path.split("/").at(-1))).toEqual([
      "direct.rs",
      "socket.rs",
    ]);
    expect(issues[0]?.why).toContain("reqwest client");
    expect(issues[0]?.line).toBe(4);
    expect(issues[1]?.why).toContain("websocket");
    expect(issues[1]?.line).toBe(4);
  });

  it("passes the server tree: no client outside net.rs", () => {
    expect(scan()).toEqual([]);
  });
});
