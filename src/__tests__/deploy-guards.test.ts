//! 54.1 — the deploy guards the ledger pins. Two of the fixed defects lived in
//! `scripts/smoke.sh` and one in `deploy/nginx.conf`; nothing executed them, so
//! these tests read the files and fail if the fix is reverted. They are text
//! pins on purpose: the defect was the line, and there is no smaller seam.
import { describe, expect, it } from "vitest";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { spawn } from "node:child_process";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { createHash } from "node:crypto";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { tmpdir } from "node:os";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { createServer } from "node:http";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { join } from "node:path";

import deployScript from "../../deploy/deploy.sh?raw";
import nginx from "../../deploy/nginx.conf?raw";
import smoke from "../../scripts/smoke.sh?raw";

const runtime = globalThis as unknown as {
  process: { cwd(): string; env: Record<string, string | undefined> };
};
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

  it("the ctrader candle check derives its floor from the market", () => {
    // 73.14: 100 H1 bars over a holiday week can be 42; a fixed floor of 50
    // failed a healthy deploy. The floor comes from the symbol's market.
    expect(smoke).not.toContain("candles.length < 50");
    expect(smoke).not.toContain("candles.length < 100");
    expect(smoke).toContain("ctraderCandleFloor(ctraderMarket, 100)");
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

  it("smoke checks the real kv message and the lockout transition", () => {
    expect(smoke).toContain('message.t === "kv" && message.key === key && Number.isInteger(message.rev)');
    expect(smoke).toContain("stored?.value !== value");
    expect(smoke).toContain("first_five_ok == 1 && ${codes[5]} == 429");
  });

  it("deploy checks row counts on a backup copy before the live migration", () => {
    const check = deployScript.indexOf("/ocd migrate-check");
    const up = deployScript.indexOf("docker compose up -d");
    expect(check, "the migration row-count check").toBeGreaterThan(-1);
    expect(up, "the compose up").toBeGreaterThan(check);
    expect(deployScript).toContain("--rm --no-deps --entrypoint sh api");
    expect(deployScript).toContain("exec /ocd migrate-check");
  });

  it("the API memory limit leaves room for an in-container backup", () => {
    const compose = readFileSync(join(runtime.process.cwd(), "deploy", "docker-compose.yml"), "utf8");
    const limit = compose.match(/mem_limit:\s*(\d+)m/);
    expect(limit, "api mem_limit in MiB").not.toBeNull();
    expect(Number(limit![1])).toBeGreaterThanOrEqual(256);
    expect(compose).not.toContain("mem_limit: 96m");
  });
});


// ── 73.14: the smoke script against a local fake server ──────────────────
const BINANCE = { id: "binance:BTCUSDT", name: "binance:BTCUSDT", source: "binance", market: "spot" };
const BYBIT = { id: "bybit:BTCUSDT", name: "bybit:BTCUSDT", source: "bybit", market: "spot" };
const CTRADER = { id: "ctrader:EURUSD", name: "EURUSD", source: "ctrader", market: "fx" };

function makeCandles(count: number, step: number): any[] {
  return Array.from({ length: count }, (_, index) => {
    const close = 100 + index * 0.25;
    return {
      time: 1_700_000_000 + index * step,
      open: close - 0.1,
      high: close + 0.2,
      low: close - 0.3,
      close,
      volume: 10 + index,
    };
  });
}

function scenario(overrides: any = {}): any {
  const symbols = overrides.symbols ?? [BINANCE, BYBIT];
  const hasCtrader = symbols.some((symbol: any) => symbol.id === CTRADER.id);
  const ticks: Record<string, any[]> = {
    "binance:BTCUSDT": [
      { t: "tick", symbol: "binance:BTCUSDT", bid: 100, ask: 100.5, ts: 1_700_000_000 },
    ],
  };
  if (hasCtrader) {
    ticks["ctrader:EURUSD"] = [
      { t: "tick", symbol: "ctrader:EURUSD", bid: 1.1, ask: 1.1002, ts: 1_700_000_000 },
    ];
  }
  return {
    symbols,
    states: {
      "binance:spot": "connected",
      "bybit:spot": "connected",
      ...(hasCtrader ? { "ctrader:fx": "connected" } : {}),
      ...(overrides.states ?? {}),
    },
    candles: {
      "binance:BTCUSDT": makeCandles(3, 900),
      ...(overrides.candles ?? {}),
    },
    ticks: { ...ticks, ...(overrides.ticks ?? {}) },
    kvEvent: overrides.kvEvent !== false,
  };
}

function wsFrame(value: any): Uint8Array {
  const payload = new TextEncoder().encode(JSON.stringify(value));
  const length = payload.length;
  const header = length < 126 ? [0x81, length] : [0x81, 126, length >> 8, length & 0xff];
  const frame = new Uint8Array(header.length + length);
  frame.set(header, 0);
  frame.set(payload, header.length);
  return frame;
}

async function runSmoke(input: any, options: { password?: string; user?: string } = {}): Promise<{ code: number | null; stdout: string; stderr: string }> {
  const sockets: any[] = [];
  const values = new Map<string, string>();
  const json = (res: any, value: any, status = 200) => {
    res.writeHead(status, { "content-type": "application/json" });
    res.end(JSON.stringify(value));
  };
  const server = createServer((req: any, res: any) => {
    const url = new URL(req.url ?? "/", `http://${req.headers.host}`);
    if (req.method === "HEAD" && url.pathname === "/") {
      res.writeHead(301, { location: "https://example.test/" });
      res.end();
      return;
    }
    if (req.method === "POST" && url.pathname === "/api/login") {
      let body = "";
      req.on("data", (chunk: any) => {
        body += chunk;
      });
      req.on("end", () => {
        input.loginBody = JSON.parse(body);
        res.writeHead(200, {
          "content-type": "application/json",
          "set-cookie": "ocd_session=test; Path=/; HttpOnly; SameSite=Lax",
        });
        res.end(JSON.stringify({ ok: true, user_id: 2 }));
      });
      return;
    }
    if (req.method === "GET" && url.pathname === "/api/health") {
      json(res, { ok: true, version: "test" });
      return;
    }
    if (req.method === "GET" && url.pathname === "/api/me") {
      json(res, { auth: "network", ok: true, user_id: 1 });
      return;
    }
    if (req.method === "GET" && url.pathname === "/api/symbols") {
      json(res, input.symbols);
      return;
    }
    if (req.method === "GET" && url.pathname === "/api/candles") {
      const symbol = url.searchParams.get("symbol") ?? "";
      json(res, input.candles[symbol] ?? []);
      return;
    }
    if (url.pathname.startsWith("/api/kv/")) {
      const key = decodeURIComponent(url.pathname.slice("/api/kv/".length));
      if (req.method === "PUT") {
        let body = "";
        req.on("data", (chunk: any) => {
          body += chunk;
        });
        req.on("end", () => {
          values.set(key, JSON.parse(body).value);
          json(res, { rev: 1 });
          if (input.kvEvent) {
            for (const socket of sockets) {
              socket.write(wsFrame({ t: "kv", key, rev: 1 }));
            }
          }
        });
        return;
      }
      if (req.method === "GET") {
        const value = values.get(key);
        if (value === undefined) {
          json(res, { error: { code: "not_found", message: "not found" } }, 404);
        } else {
          json(res, { key, value, rev: 1, updatedAt: 1_700_000_000 });
        }
        return;
      }
      if (req.method === "DELETE") {
        values.delete(key);
        res.writeHead(204);
        res.end();
        return;
      }
    }
    res.writeHead(404);
    res.end();
  });
  server.on("upgrade", (req: any, socket: any) => {
    const accept = createHash("sha1")
      .update(`${req.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
      .digest("base64");
    socket.write(
      "HTTP/1.1 101 Switching Protocols\r\n" +
        "Upgrade: websocket\r\n" +
        "Connection: Upgrade\r\n" +
        `Sec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );
    sockets.push(socket);
    socket.write(wsFrame({ t: "state", oanda: "down", sources: input.states }));
    let buffered = new Uint8Array(0);
    const handle = (text: string) => {
      let message: any;
      try {
        message = JSON.parse(text);
      } catch {
        return;
      }
      if (message.t !== "interest" || !Array.isArray(message.symbols)) return;
      for (const symbol of message.symbols) {
        for (const tick of input.ticks[symbol] ?? []) socket.write(wsFrame(tick));
      }
    };
    socket.on("data", (chunk: any) => {
      const next = new Uint8Array(buffered.length + chunk.length);
      next.set(buffered, 0);
      next.set(chunk, buffered.length);
      buffered = next;
      for (;;) {
        if (buffered.length < 2) return;
        const opcode = buffered[0]! & 0x0f;
        const masked = (buffered[1]! & 0x80) !== 0;
        let length = buffered[1]! & 0x7f;
        let offset = 2;
        if (length === 126) {
          if (buffered.length < 4) return;
          length = (buffered[2]! << 8) | buffered[3]!;
          offset = 4;
        } else if (length === 127) {
          socket.destroy();
          return;
        }
        const maskAt = offset;
        if (masked) offset += 4;
        if (buffered.length < offset + length) return;
        const payload = new Uint8Array(length);
        for (let index = 0; index < length; index += 1) {
          payload[index] = buffered[offset + index]! ^ (masked ? buffered[maskAt + (index % 4)]! : 0);
        }
        buffered = buffered.slice(offset + length);
        if (opcode === 1) handle(new TextDecoder().decode(payload));
        if (opcode === 8) {
          socket.end();
          return;
        }
      }
    });
    socket.on("close", () => {
      const index = sockets.indexOf(socket);
      if (index >= 0) sockets.splice(index, 1);
    });
    socket.on("error", () => {});
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  const port = server.address().port;
  const result = await new Promise<{ code: number | null; stdout: string; stderr: string }>((resolve) => {
    const args = [join(runtime.process.cwd(), "scripts", "smoke.sh"), `http://127.0.0.1:${port}`];
    if (options.password !== undefined) args.push(options.password);
    const child = spawn("bash", args, {
      cwd: runtime.process.cwd(),
      env: {
        ...runtime.process.env,
        SMOKE_SKIP_LOCKOUT: "1",
        ...(options.user ? { SMOKE_USER: options.user } : {}),
      },
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk: any) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk: any) => {
      stderr += chunk;
    });
    const timer = setTimeout(() => child.kill("SIGKILL"), 45_000);
    child.on("close", (code: number | null) => {
      clearTimeout(timer);
      resolve({ code, stdout, stderr });
    });
  });
  for (const socket of sockets) socket.destroy();
  await new Promise<void>((resolve) => server.close(() => resolve()));
  return result;
}

describe("smoke script against a fake server (73.14)", () => {
  it("skips a closed cTrader market with a reason instead of failing", async () => {
    const result = await runSmoke(
      scenario({
        symbols: [BINANCE, BYBIT, CTRADER],
        candles: { "ctrader:EURUSD": makeCandles(42, 3600) },
        ticks: { "ctrader:EURUSD": [] },
      }),
    );
    expect(result.stdout).not.toMatch(/^FAIL\s/m);
    expect(result.code, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.stdout).toMatch(/ok\s+candles ctrader:EURUSD 1h: 42 bars/);
    expect(result.stdout).toMatch(/skip\s+tick ctrader:EURUSD:.*market.*closed/i);
  }, 40_000);

  it("fails when a source is disconnected", async () => {
    const result = await runSmoke(
      scenario({ states: { "binance:spot": "down", "bybit:spot": "connected" } }),
    );
    expect(result.code).toBe(1);
    expect(result.stdout).toMatch(/FAIL\s+\/ws state:.*binance:spot=down/);
  }, 20_000);

  it("passes a kv event with key and rev, then reads the written value back", async () => {
    const result = await runSmoke(scenario());
    expect(result.code, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.stdout).toMatch(/ok\s+kv round trip: oc_smoke/);
  }, 20_000);

  it("fails when no kv event arrives", async () => {
    const result = await runSmoke(scenario({ kvEvent: false }));
    expect(result.code).toBe(1);
    expect(result.stdout).toMatch(/FAIL\s+kv event/);
  }, 20_000);

  it("fails when a candle is malformed", async () => {
    const candles = makeCandles(3, 900);
    candles[1] = { ...candles[1], high: candles[1].low - 1 };
    const result = await runSmoke(scenario({ candles: { "binance:BTCUSDT": candles } }));
    expect(result.code).toBe(1);
    expect(result.stdout).toMatch(/FAIL\s+candles binance:BTCUSDT/);
  }, 20_000);

  it("fails when a tick has ask below bid", async () => {
    const result = await runSmoke(
      scenario({
        ticks: {
          "binance:BTCUSDT": [
            { t: "tick", symbol: "binance:BTCUSDT", bid: 101, ask: 100, ts: 1_700_000_000 },
            { t: "tick", symbol: "binance:BTCUSDT", bid: 100, ask: 101, ts: 1_700_000_001 },
          ],
        },
      }),
    );
    expect(result.code).toBe(1);
    expect(result.stdout).toMatch(/FAIL\s+tick binance:BTCUSDT: ask 100 < bid 101/);
  }, 20_000);

  it("logs in as SMOKE_USER with the password from stdin", async () => {
    const input = scenario();
    const result = await runSmoke(input, { password: "temp-pass", user: "smoke_test" });
    expect(result.code, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(input.loginBody).toEqual({ name: "smoke_test", password: "temp-pass" });
  }, 20_000);
});


async function runDeploy(extraEnv: Record<string, string> = {}): Promise<{
  code: number | null;
  stdout: string;
  stderr: string;
  log: string;
}> {
  const dir = mkdtempSync(join(tmpdir(), "oc-deploy-"));
  const bin = join(dir, "bin");
  const src = join(dir, "src");
  const site = join(dir, "site");
  mkdirSync(bin);
  mkdirSync(site);
  mkdirSync(join(src, "deploy", "certs"), { recursive: true });
  mkdirSync(join(src, "scripts"), { recursive: true });
  writeFileSync(join(src, "deploy", "certs", "fullchain.pem"), "cert");
  writeFileSync(join(src, "deploy", "certs", "privkey.pem"), "key");
  writeFileSync(join(src, "deploy", ".env.api"), "OCD_PASSWORD=test\n");
  const log = join(dir, "log");
  writeFileSync(log, "");
  const put = (name: string, body: string) => {
    const path = join(bin, name);
    writeFileSync(path, body);
    chmodSync(path, 0o755);
  };
  put(
    "git",
    `#!/bin/sh
echo "git $*" >> "$HARNESS_LOG"
case "$*" in
  *"rev-parse --short HEAD"*) echo old1234 ;;
  *"rev-parse HEAD"*) echo new5678 ;;
esac
`,
  );
  put("ip", "#!/bin/sh\necho '192.0.2.1 via 192.0.2.254 dev eth0 src 192.0.2.10'\n");
  put("curl", `#!/bin/sh\necho "curl $*" >> "$HARNESS_LOG"\necho '{"ok":true,"version":"test"}'\n`);
  put(
    "docker",
    `#!/bin/sh
echo "docker $*" >> "$HARNESS_LOG"
case "$*" in
  *"inspect --format {{.Image}} opencharts-api"*) echo sha256:oldimage ;;
  *"image inspect"*) echo 'ghcr.io/blackcityskyline/ocd@sha256:newdigest' ;;
  *"schema-status"*)
    case "$*" in
      *"exec -T api"*) echo "schema-status: exists=yes current=62 head=62 pending=no" ;;
      *) echo "schema-status: exists=yes current=61 head=62 pending=\${FAKE_PENDING:-no}" ;;
    esac ;;
  *"backup create --json"*) echo '{"dir":"/data/backups/2027-01-02T10-00-00Z"}' ;;
  *"migrate-check"*) echo "migration-check: ok trades=1" ;;
  *"test -n"*) exit \${FAKE_HAS_BACKUP:-0} ;;
  *"user-create"*) cat >/dev/null; echo "user-create: ok" ;;
  *"user-delete"*) echo "user-delete: ok" ;;
esac
`,
  );
  const smokeStub = join(src, "scripts", "smoke.sh");
  writeFileSync(
    smokeStub,
    `#!/bin/sh\necho "smoke user=$SMOKE_USER" >> "$HARNESS_LOG"\nexit \${FAKE_SMOKE_CODE:-0}\n`,
  );
  chmodSync(smokeStub, 0o755);
  const result = await new Promise<{ code: number | null; stdout: string; stderr: string }>((resolve) => {
    const child = spawn("bash", [join(runtime.process.cwd(), "deploy", "deploy.sh")], {
      cwd: runtime.process.cwd(),
      env: {
        ...runtime.process.env,
        PATH: `${bin}:${runtime.process.env.PATH ?? ""}`,
        SRC: src,
        SITE: site,
        HARNESS_LOG: log,
        ...extraEnv,
      },
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk: any) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk: any) => {
      stderr += chunk;
    });
    child.on("close", (code: number | null) => resolve({ code, stdout, stderr }));
  });
  return { ...result, log: readFileSync(log, "utf8") };
}

describe("one-command deploy ritual", () => {
  it("backs up only for a pending migration and runs the steps in order", async () => {
    const result = await runDeploy({ FAKE_PENDING: "yes" });
    expect(result.code, `${result.stdout}\n${result.stderr}`).toBe(0);
    const order = [
      "compose pull",
      "schema-status",
      "backup create --json",
      "tag ",
      "migrate-check",
      "compose up -d",
      "restart web",
      "curl -fsSk",
      "user-create",
      "smoke user=",
      "user-delete",
    ];
    let at = -1;
    for (const step of order) {
      const next = result.log.indexOf(step, at + 1);
      expect(next, `missing or out-of-order step: ${step}\n${result.log}`).toBeGreaterThan(at);
      at = next;
    }
    expect(result.stdout).toContain("backup path: /data/backups/2027-01-02T10-00-00Z");
    expect(result.stdout).toContain("image digest: sha256:newdigest");
    expect(result.stdout).toContain("schema version: 62");
    expect(result.stdout).toContain("health: ok");
    expect(result.stdout).toContain("smoke: ok (temporary user removed)");
    expect(result.stdout).toMatch(/rollback tag: .*commit old1234/);
    const summary = result.stdout
      .trim()
      .split("\n")
      .filter((line) => /^(commit deployed|image:|image digest|schema version|backup path|health|smoke|rollback tag|deployed:)/.test(line));
    expect(summary).toHaveLength(10);
  }, 20_000);

  it("skips backup and migration check when nothing is pending and no snapshot exists", async () => {
    const result = await runDeploy({ FAKE_PENDING: "no", FAKE_HAS_BACKUP: "1" });
    expect(result.code, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.log).not.toContain("backup create");
    expect(result.log).not.toContain("migrate-check");
    expect(result.stdout).toContain("migration-check: skipped");
    expect(result.stdout).toContain("backup path: none");
  }, 20_000);

  it("removes the temporary smoke user even when smoke fails", async () => {
    const result = await runDeploy({ FAKE_PENDING: "no", FAKE_HAS_BACKUP: "0", FAKE_SMOKE_CODE: "1" });
    expect(result.code).toBe(1);
    expect(result.stdout).toContain("smoke: failed (temporary user removed)");
    expect(result.log).toContain("user-create");
    expect(result.log).toContain("user-delete");
    expect(result.log.indexOf("user-delete")).toBeGreaterThan(result.log.indexOf("smoke user="));
  }, 20_000);
});


describe("pipeline guards (73.20)", () => {
  it("CI runs every job on Node 22 and package engines require it", () => {
    const ci = workflows["ci.yml"] as string;
    const versions = [...ci.matchAll(/node-version:\s*(\d+)/g)].map((m) => m[1]);
    expect(versions.length).toBeGreaterThanOrEqual(3);
    expect(versions.every((version) => version === "22")).toBe(true);
    expect(ci).not.toMatch(/node-version:\s*20/);
    const pkg = JSON.parse(
      readFileSync(join(runtime.process.cwd(), "package.json"), "utf8"),
    ) as { engines?: { node?: string } };
    expect(pkg.engines?.node).toMatch(/^>=\s*22/);
  });

  it("smoke script prints the required Node version before failing on old Node", async () => {
    const dir = mkdtempSync(join(tmpdir(), "oc-smoke-node-"));
    const fake = join(dir, "node");
    writeFileSync(fake, "#!/bin/sh\necho v20.0.0\n");
    chmodSync(fake, 0o755);
    const result = await new Promise<{ code: number | null; stdout: string; stderr: string }>(
      (resolve) => {
        const child = spawn(
          "bash",
          [join(runtime.process.cwd(), "scripts", "smoke.sh"), "http://127.0.0.1:1"],
          {
            cwd: runtime.process.cwd(),
            env: { ...runtime.process.env, PATH: `${dir}:${runtime.process.env.PATH ?? ""}` },
          },
        );
        let stdout = "";
        let stderr = "";
        child.stdout.on("data", (chunk: any) => {
          stdout += chunk;
        });
        child.stderr.on("data", (chunk: any) => {
          stderr += chunk;
        });
        child.on("close", (code: number | null) => resolve({ code, stdout, stderr }));
      },
    );
    expect(result.code).toBe(2);
    expect(result.stderr).toMatch(/node 22 or newer is required/i);
    expect(result.stderr).toContain("v20.0.0");
  }, 20_000);

  it("PIPELINE.md records the GitHub CI line for every report", () => {
    const pipeline = readFileSync(
      join(runtime.process.cwd(), "docs", "PIPELINE.md"),
      "utf8",
    );
    expect(pipeline).toContain("GitHub CI on the pushed commit:");
    expect(pipeline).toContain("gh run list");
    expect(pipeline).toMatch(/red run is a finding/i);
  });

  it("deploy waits for green CI on the same commit and logs a manual red override", () => {
    const deploy = workflows["deploy.yml"] as string;
    expect(deploy, "deploy still triggers directly on push").not.toMatch(/^\s{2}push:/m);
    expect(deploy).toContain("workflow_run:");
    expect(deploy).toMatch(/workflows:\s*\[\s*["']CI["']\s*\]/);
    expect(deploy).toMatch(/conclusion\s*==\s*['"]success['"]/);
    expect(deploy).toContain("workflow_run.head_sha");
    expect(deploy).toContain("workflow_dispatch:");
    expect(deploy).toContain("allow_red");
    expect(deploy).toMatch(/::warning::/);
  });
});


describe("settings labels and ocd e2e gate (74.6)", () => {
  it("CI runs the built ocd browser suite and the local gate includes it", () => {
    const ci = workflows["ci.yml"] as string;
    expect(ci).toContain("npm run e2e:ocd");
    const ocdJob = ci.slice(ci.indexOf("ocd-e2e:"));
    expect(ocdJob).toMatch(/runs-on:\s*ubuntu-24\.04/);
    const e2e = workflows["e2e.yml"] as string;
    expect(e2e).toMatch(/runs-on:\s*ubuntu-24\.04/);
    const pkg = JSON.parse(
      readFileSync(join(runtime.process.cwd(), "package.json"), "utf8"),
    ) as { scripts?: Record<string, string> };
    expect(pkg.scripts?.["e2e:ocd"]).toContain("cargo build");
    expect(pkg.scripts?.["e2e:ocd"]).toContain("playwright test --config playwright.ocd.config.ts");
    const loop = readFileSync(
      join(runtime.process.cwd(), "scripts", "agent-loop", "loop.sh"),
      "utf8",
    );
    expect(loop).toMatch(/GATE_TS=.*npm run e2e:ocd/);
    const prompt = readFileSync(
      join(runtime.process.cwd(), "scripts", "agent-loop", "prompt.md"),
      "utf8",
    );
    expect(prompt).toContain("npm run e2e:ocd");
    const roadmap = readFileSync(join(runtime.process.cwd(), "docs", "ROADMAP.md"), "utf8");
    expect(roadmap).toContain("npm run e2e:ocd");
  });

  it("ocd e2e uses a temp database, an env-only password and no retries", () => {
    const config = readFileSync(
      join(runtime.process.cwd(), "playwright.ocd.config.ts"),
      "utf8",
    );
    const spec = readFileSync(join(runtime.process.cwd(), "e2e", "ocd.spec.ts"), "utf8");
    const retiredLiteral = ["e2e", "password"].join("-");
    expect(config).not.toContain(retiredLiteral);
    expect(spec).not.toContain(retiredLiteral);
    expect(config).toContain("mkdtempSync");
    expect(config).toContain("OCD_E2E_PASSWORD");
    expect(spec).toContain("process.env.OCD_E2E_PASSWORD");
    expect(config).toMatch(/retries:\s*0/);
    expect(config).toContain("server/target/debug/ocd");
  });

  it("ocd e2e fails on console.error and covers every 74.6 scenario", () => {
    const spec = readFileSync(join(runtime.process.cwd(), "e2e", "ocd.spec.ts"), "utf8");
    expect(spec).toContain("console.error");
    for (const title of [
      "manual",
      "autofill",
      "top-bar",
      "Chart Settings",
      "BTCUSD",
      "Trading is off",
      "Accounts",
      "Manage",
    ]) {
      expect(spec, `missing e2e coverage: ${title}`).toContain(title);
    }
  });

  it("PIPELINE records the e2e report line and no-rerun rule", () => {
    const pipeline = readFileSync(
      join(runtime.process.cwd(), "docs", "PIPELINE.md"),
      "utf8",
    );
    expect(pipeline).toContain("e2e: N сценариев passed");
    expect(pipeline).toMatch(/flaky/i);
    expect(pipeline).toMatch(/never rerun|never retried|without retries/i);
  });
});
