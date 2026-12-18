// @ts-expect-error node builtins are untyped in the app tsconfig
import { runInThisContext } from "node:vm";
import { describe, expect, it } from "vitest";
import parity from "../../server/fixtures/strategy-parity.json";
import bundle from "../../server/assets/strategy-host.js?raw";
import { runStrategy } from "../sdk/strategy/run.ts";
import type { StrategyRunConfig } from "../sdk/strategy/types.ts";

/**
 * 56.13 — `docs/design/STRATEGY_API.md` test 10. One fixture, two hosts: the
 * browser's own `runStrategy` and the committed bundle `ocd` evaluates in
 * QuickJS. The Rust side asserts the same fixture in
 * `server/crates/ocd/src/backtest.rs`, so either half drifting fails a test.
 */

type Host = {
  run(source: string, configJson: string): string;
};

/** The bundle is an IIFE that installs itself on `globalThis`, like in QuickJS. */
function serverHost(): Host {
  const scope = globalThis as unknown as { __strategyHost?: Host };
  if (!scope.__strategyHost) runInThisContext(bundle);
  const host = scope.__strategyHost;
  if (!host) throw new Error("the bundle did not install __strategyHost");
  return host;
}

type Report = ReturnType<typeof runStrategy>;
type HostReport = ReturnType<Host["run"]>;

function serverReport(): Report {
  const raw: HostReport = serverHost().run(
    parity.source,
    JSON.stringify(parity.config),
  );
  return JSON.parse(raw) as Report;
}

describe("browser/server parity (56.13, STRATEGY_API test 10)", () => {
  const config = parity.config as unknown as StrategyRunConfig;

  it("runs the fixture in the browser host", () => {
    const report = runStrategy(parity.source, config);
    expect(report.ok).toBe(true);
    expect(report.fills.map((fill) => [fill.time, fill.price, fill.lots])).toEqual(
      parity.expected.fills.map((fill) => [fill.time, fill.price, fill.lots]),
    );
    expect(report.refusals).toEqual(parity.expected.refusals);
    expect(report.account.positions).toEqual(parity.expected.positions);
  });

  it("runs the fixture in the committed server bundle", () => {
    const report = serverReport();
    expect(report.ok).toBe(true);
    expect(report.fills).toEqual(parity.expected.fills);
    expect(report.refusals).toEqual(parity.expected.refusals);
    expect(report.account.positions).toEqual(parity.expected.positions);
  });

  it("gives the same trades in both hosts", () => {
    const browser = runStrategy(parity.source, config);
    const server = serverReport();
    expect(server.fills).toEqual(browser.fills);
    expect(server.refusals).toEqual(browser.refusals);
    expect(server.account.positions).toEqual(browser.account.positions);
    expect(server.events.map((event) => event.kind)).toEqual(
      browser.events.map((event) => event.kind),
    );
  });
});
