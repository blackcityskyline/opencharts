import { expect, test } from "./support/fixtures.ts";
import type { Page } from "@playwright/test";
import { SANDBOX_CSP } from "../src/hyperliquid/compliance/csp.ts";

// Booting the app once per case dominates the budget; the sandbox itself answers
// in milliseconds. Generous so a loaded CI runner does not fail on the boot.
test.describe.configure({ timeout: 120_000 });

/**
 * The real boundary (`docs/EXTENSIBILITY.md` → Browser sandbox): a Worker inside
 * `<iframe sandbox="allow-scripts">` on an opaque origin, under the CSP nginx
 * will serve in production.
 */

interface Reply {
  type: "result";
  id: number;
  error?: { kind: string; message: string };
  result?: { ok: boolean; plots?: Record<string, unknown[]>; error?: { message: string } };
}

const FRAME = "oc-sandbox";

async function openSandbox(page: Page, src = "/sandbox/host.html"): Promise<void> {
  await page.evaluate(
    ({ frameId, src }) =>
      new Promise<void>((resolve, reject) => {
        const frame = document.createElement("iframe");
        frame.id = frameId;
        frame.setAttribute("sandbox", "allow-scripts");
        frame.src = src;
        frame.style.display = "none";
        const timer = setTimeout(() => reject(new Error("the sandbox never became ready")), 10_000);
        const onMessage = (event: MessageEvent) => {
          if (event.source !== frame.contentWindow) return;
          const data = event.data as { type?: string; protocol?: number };
          if (data?.type !== "ready") return;
          clearTimeout(timer);
          window.removeEventListener("message", onMessage);
          resolve();
        };
        window.addEventListener("message", onMessage);
        document.body.append(frame);
      }),
    { frameId: FRAME, src },
  );
}

function run(page: Page, body: string, limits?: { runMs: number }): Promise<Reply> {
  return page.evaluate(
    ({ frameId, body, limits }) =>
      new Promise<Reply>((resolve) => {
        const frame = document.getElementById(frameId) as HTMLIFrameElement;
        const id = 1000 + Math.floor(Math.random() * 100_000);
        const candles = Array.from({ length: 20 }, (_value, index) => ({
          time: 1_700_000_000 + index * 300,
          open: 100 + index,
          high: 101 + index,
          low: 99 + index,
          close: 100 + index,
          volume: 1,
        }));
        const source = `indicator({ id: "e2e", name: "E2E", plots: { line: {} }, bar(c) { ${body} } });`;
        const onMessage = (event: MessageEvent) => {
          const data = event.data as Reply;
          if (data?.type !== "result" || data.id !== id) return;
          window.removeEventListener("message", onMessage);
          resolve(data);
        };
        window.addEventListener("message", onMessage);
        frame.contentWindow!.postMessage(
          { type: "run", id, source, candles, options: { limits } },
          "*",
        );
      }),
    { frameId: FRAME, body, limits },
  );
}

test("the sandbox page carries the documented CSP", async ({ request }) => {
  const page = await request.get("/sandbox/host.html");
  expect(page.status()).toBe(200);
  expect(page.headers()["content-security-policy"]).toBe(SANDBOX_CSP);

  const worker = await request.get("/sandbox/worker.js");
  expect(worker.status()).toBe(200);
  expect(await worker.text()).toContain("self.__OC_SDK_WORKER__");
});

test("a script cannot reach the DOM, the network, importScripts or its parent", async ({
  page,
  hl,
}) => {
  await hl.open();
  await openSandbox(page);
  const cases: Array<[string, string, string]> = [
    ["cookies", "document.cookie;", "document is not available in the sandbox"],
    ["network", "fetch('https://example.com/steal');", "fetch is not available in the sandbox"],
    [
      "importScripts",
      "importScripts('https://example.com/x.js');",
      "importScripts is not available in the sandbox",
    ],
    [
      "parent storage",
      "parent.localStorage.getItem('oc_session');",
      "parent is not available in the sandbox",
    ],
  ];
  for (const [name, body, message] of cases) {
    const reply = await run(page, body);
    expect(reply.error, `${name}: ${JSON.stringify(reply)}`).toBeUndefined();
    expect(reply.result?.ok, name).toBe(false);
    expect(reply.result?.error?.message, name).toBe(message);
  }
});

/** Every way around the parameter shadowing that a script could try. */
const BYPASSES: Array<[string, string]> = [
  ["globalThis", "(function(){return this})().fetch('/__hits/global-this');"],
  ["self", "(function(){return this})().self.fetch('/__hits/self');"],
  ["function constructor", "(function(){}).constructor('return fetch')()('/__hits/function');"],
  ["indirect eval", `(0, eval)("fetch('/__hits/eval')");`],
  [
    "xhr",
    "var g = (function(){return this})(); var x = new g.XMLHttpRequest(); x.open('GET', '/__hits/xhr'); x.send();",
  ],
  [
    "websocket",
    "var g = (function(){return this})(); new g.WebSocket('ws://' + g.location.host + '/__hits/ws');",
  ],
  [
    "sendBeacon",
    "var g = (function(){return this})(); g.navigator.sendBeacon('/__hits/beacon', 'x');",
  ],
  ["nested worker", "var g = (function(){return this})(); new g.Worker('/__hits/worker.js');"],
];

/** Counts requests that actually leave the browser; a CSP refusal never arrives. */
async function countHits(page: Page): Promise<{ hits: () => number; reset: () => void }> {
  let seen = 0;
  await page.route("**/__hits/**", (route) => {
    seen += 1;
    return route.fulfill({
      status: 200,
      headers: { "access-control-allow-origin": "*", "content-type": "text/plain" },
      body: "hit",
    });
  });
  return { hits: () => seen, reset: () => (seen = 0) };
}

test("the csp, not the name shadowing, stops every bypass", async ({ page, hl }) => {
  await hl.open();
  const counter = await countHits(page);
  // The counter itself must work, or "0 hits" proves nothing.
  await page.evaluate(() => fetch("/__hits/sanity"));
  expect(counter.hits()).toBe(1);
  counter.reset();

  await openSandbox(page);
  for (const [name, body] of BYPASSES) {
    const reply = await run(page, body);
    // The script may throw (a TypeError raised by the CSP); that is fine. What
    // matters is that no request left the browser.
    expect(reply.error, `${name}: ${JSON.stringify(reply)}`).toBeUndefined();
    expect(counter.hits(), name).toBe(0);
  }
  expect(counter.hits()).toBe(0);
});

test("without the csp header the host refuses every run", async ({ page, hl }) => {
  await hl.open();
  await openSandbox(page, "/__nocsp/host.html");
  const reply = await run(page, "c.plot('line', c.close.at(0));");
  expect(reply.result).toBeUndefined();
  expect(reply.error?.kind).toBe("host");
  expect(reply.error?.message).toBe("sandbox csp missing");
});

test("a runaway script is killed and the page stays responsive", async ({ page, hl }) => {
  await hl.open();
  await openSandbox(page);

  const runaway = await run(page, "while (true) {}", { runMs: 150 });
  expect(runaway.error?.kind).toBe("limit");
  expect(runaway.error?.message).toMatch(/time budget/);

  // The iframe terminated its worker; the next run starts a fresh one and the
  // page answered in between, so the loop never blocked the terminal.
  const recovered = await run(page, "c.plot('line', c.close.at(0));", { runMs: 500 });
  expect(recovered.result?.ok).toBe(true);
  expect(Object.keys(recovered.result?.plots ?? {})).toContain("line");
});
