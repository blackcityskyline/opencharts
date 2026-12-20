//! 54.1 — the deploy guards the ledger pins. Two of the fixed defects lived in
//! `scripts/smoke.sh` and one in `deploy/nginx.conf`; nothing executed them, so
//! these tests read the files and fail if the fix is reverted. They are text
//! pins on purpose: the defect was the line, and there is no smaller seam.
import { describe, expect, it } from "vitest";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { readFileSync, readdirSync } from "node:fs";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { join } from "node:path";

import nginx from "../../deploy/nginx.conf?raw";
import smoke from "../../scripts/smoke.sh?raw";

const runtime = globalThis as unknown as { process: { cwd(): string } };
const workflowDir = join(runtime.process.cwd(), ".github/workflows");
const workflows = Object.fromEntries(
  readdirSync(workflowDir)
    .filter((name: string) => name.endsWith(".yml"))
    .map((name: string) => [name, readFileSync(join(workflowDir, name), "utf8")]),
);

describe("deploy guards (54.1)", () => {
  it("the ctrader smoke check matches the symbol id, not the venue name", () => {
    // a323fbf: cTrader's `name` is the venue's own `EURUSD`; the id carries
    // the venue, which is what a client sends and what the check needs.
    expect(smoke).toContain('symbol.id === "ctrader:EURUSD"');
    expect(smoke).not.toContain('names.has("ctrader:EURUSD")');
  });

  it("the ctrader candle check allows a gapped venue's short window", () => {
    // 241ec32: 100 bars are asked for; a weekend inside the window leaves 96.
    // The floor is 50 bars, so the count cannot be the lie.
    expect(smoke).toContain("candles.length < 50");
    expect(smoke).not.toContain("candles.length < 100");
  });

  it("nginx never lets a browser cache the shell", () => {
    const start = nginx.indexOf("location / {");
    expect(start, "the root location block").toBeGreaterThan(-1);
    const root = nginx.slice(start, nginx.indexOf("}", start));
    // A cached `index.html` hides every new bundle from a returning tab.
    expect(root).toContain('add_header Cache-Control "no-cache"');
    expect(root).toContain("try_files $uri $uri/ /index.html");
  });

  it("nginx sends the browser security headers on the shell, assets and sandbox", () => {
    const security = [
      'add_header Referrer-Policy "no-referrer" always;',
      'add_header X-Content-Type-Options "nosniff" always;',
      'add_header Permissions-Policy "camera=(), microphone=(), geolocation=(), payment=(), usb=(), serial=(), bluetooth=(), interest-cohort=()" always;',
      'add_header Strict-Transport-Security "max-age=63072000; includeSubDomains" always;',
      'add_header Cross-Origin-Opener-Policy "same-origin-allow-popups" always;',
    ];
    const location = (name: string): string => {
      const start = nginx.indexOf(`location ${name} {`);
      expect(start, `location ${name}`).toBeGreaterThan(-1);
      return nginx.slice(start, nginx.indexOf("}", start));
    };
    const root = location("/");
    const assets = location("/assets/");
    const sandbox = location("/sandbox/");
    for (const block of [root, assets]) {
      expect(block).toContain("add_header Content-Security-Policy \"frame-ancestors 'none'\" always;");
      expect(block).toContain('add_header X-Frame-Options "DENY" always;');
      for (const header of security) expect(block).toContain(header);
    }
    expect(sandbox).toContain("frame-ancestors 'self'");
    for (const header of security) expect(sandbox).toContain(header);
    // The proxied locations define no add_header of their own, so the TLS
    // server block's headers reach /api, /mcp and /ws too.
    expect(nginx).toContain("add_header Content-Security-Policy \"frame-ancestors 'none'\" always;");
    expect(nginx).toContain('add_header X-Frame-Options "DENY" always;');
  });

  it("workflows never leave the checkout token on disk and CI runs the generated artefact gates", () => {
    for (const [name, text] of Object.entries(workflows)) {
      const checkouts = text.match(/uses: actions\/checkout@/g)?.length ?? 0;
      const guarded = text.match(/persist-credentials: false/g)?.length ?? 0;
      expect.soft(guarded, `${name} persists credentials`).toBeGreaterThanOrEqual(checkouts);
      expect.soft(text, `${name} persists credentials on purpose`).not.toContain("persist-credentials: true");
      for (const match of text.matchAll(/uses:\s+([^@\s]+)@([^\s#]+)/g)) {
        expect.soft(match[2], `${name} ${match[1]} must be pinned to a commit`).toMatch(/^[0-9a-f]{40}$/);
      }
    }
    const ci = workflows["ci.yml"] as string;
    expect(ci).toContain("npm run check:generated");
    expect(ci).toContain("npm run check:tokens");
    expect(ci).toContain("VITE_ADAPTER: oanda");
    expect(ci).toContain('VITE_OCD: "1"');
    const demo = workflows["deploy-demo.yml"] as string;
    expect(demo, "upstream demo workflow runs on push").not.toMatch(/^\s{2}push:/m);
  });

  it("smoke keeps the password and session cookie out of process arguments", () => {
    expect(smoke).not.toContain('process.argv[1] }))\' "$PASSWORD"');
    expect(smoke).not.toContain('-d "$LOGIN_JSON"');
    expect(smoke).not.toContain('node --no-warnings - "$BASE" "$COOKIE"');
    expect(smoke).toContain('--data-binary @"$TMP/login-body.json"');
    expect(smoke).toContain('"$TMP/session-cookie"');
  });

  it("smoke checks the kv value and the real lockout transition", () => {
    expect(smoke).toContain('message.t === "kv" && message.key === key && message.value === value');
    expect(smoke).toContain("first_five_ok == 1 && ${codes[5]} == 429");
  });
});
