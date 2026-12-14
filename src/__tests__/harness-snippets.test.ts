//! 51.11 — the harness snippets are valid config and never carry a token.
import { describe, expect, it } from "vitest";

import {
  HARNESS_TLS_NOTE,
  harnessSnippets,
  type HarnessSnippet,
} from "@/ocd/harness-snippets";

const URL = "http://ocd.test/mcp";

function byId(id: string): HarnessSnippet {
  const snippet = harnessSnippets(URL).find((entry) => entry.id === id);
  expect(snippet, id).toBeDefined();
  return snippet as HarnessSnippet;
}

function jsonOf(snippet: HarnessSnippet): Record<string, any> {
  return JSON.parse(snippet.text) as Record<string, any>;
}

describe("harness snippets (51.11)", () => {
  it("renders every harness with a placeholder, never a token", () => {
    const snippets = harnessSnippets(URL);
    expect(snippets.map((entry) => entry.id)).toEqual([
      "opencode",
      "kilo",
      "claude-code",
      "claude-desktop",
      "generic",
      "agents-md",
    ]);
    for (const snippet of snippets) {
      expect(snippet.label.length, snippet.id).toBeGreaterThan(0);
      expect(snippet.note.length, snippet.id).toBeGreaterThan(20);
      expect(
        snippet.text.includes("<token>") || snippet.text.includes("{env:OCD_MCP_TOKEN}"),
        snippet.id,
      ).toBe(true);
      expect(snippet.text).toContain(URL);
      // A minted token is long and opaque; none may be baked into a snippet.
      expect(snippet.text, snippet.id).not.toMatch(/Bearer [A-Za-z0-9_-]{24,}/);
      expect(snippet.text, snippet.id).not.toMatch(/\b[0-9a-f]{48,}\b/);
    }
    expect(HARNESS_TLS_NOTE).toContain("certificate");
  });

  it("uses the opencode v2 layout with the env header and no oauth", () => {
    const config = jsonOf(byId("opencode"));
    expect(config.$schema).toBe("https://opencode.ai/config.json");
    const server = config.mcp.servers.opencharts;
    expect(server).toEqual({
      type: "remote",
      url: URL,
      oauth: false,
      headers: { Authorization: "Bearer {env:OCD_MCP_TOKEN}" },
    });
    // `tools/list` never sees the token: the file keeps the reference.
    expect(JSON.stringify(config)).not.toContain("Bearer <token>");
  });

  it("uses the Kilo Code layout a kilo.jsonc accepts", () => {
    const config = jsonOf(byId("kilo"));
    const server = config.mcp.opencharts;
    expect(server.type).toBe("remote");
    expect(server.url).toBe(URL);
    expect(server.enabled).toBe(true);
    expect(server.headers).toEqual({ Authorization: "Bearer {env:OCD_MCP_TOKEN}" });
  });

  it("keeps the Claude and generic commands usable", () => {
    expect(byId("claude-code").text).toContain(
      "claude mcp add --transport http opencharts http://ocd.test/mcp",
    );
    const desktop = jsonOf(byId("claude-desktop"));
    expect(desktop.mcpServers.opencharts.command).toBe("npx");
    expect(desktop.mcpServers.opencharts.args).toContain("mcp-remote");
    expect(desktop.mcpServers.opencharts.args).toContain(
      "Authorization: Bearer <token>",
    );
    expect(byId("generic").text).toContain('"method":"tools/list"');
  });

  it("tells a project agent to propose, not execute", () => {
    const text = byId("agents-md").text;
    expect(text).toContain("## OpenCharts terminal");
    expect(text).toContain("Propose, do not execute");
    expect(text).toContain("`order_propose`");
    expect(text).toContain("`order_execute`");
    expect(text).toContain("mode");
    // The rule is the server's, not the client's: say so, so an "always
    // allow" in a harness does not read as a permission.
    expect(text).toContain("caps");
  });
});
