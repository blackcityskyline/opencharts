/**
 * The server's strategy host entry (ROADMAP 56.7), bundled by
 * `scripts/bundle-strategy-host.mjs` into `server/assets/strategy-host.js`.
 *
 * It is the browser's own `runStrategy`, not a rewrite: the bundle exists so
 * `ocd` runs the same arithmetic the chart does, and the JS↔Rust seam is two
 * strings, a progress callback and a cancel poll. The bundle is committed
 * because `ocd`'s Rust build cannot invoke npm; regenerate it after any change
 * under `src/sdk/strategy/` and check the diff in.
 */
import { runStrategy } from "../src/sdk/strategy/run.ts";
import { stripTypeScript } from "../src/sdk/typescript.ts";
import type { StrategyRunConfig } from "../src/sdk/strategy/types.ts";

// QuickJS has no `TextEncoder`, and the host measures its state cap in UTF-8
// bytes through it. The host only reads `.length`, so a correctly sized buffer
// is the whole implementation.
if (typeof (globalThis as { TextEncoder?: unknown }).TextEncoder === "undefined") {
  (globalThis as { TextEncoder?: unknown }).TextEncoder = class {
    encode(text: string): Uint8Array {
      let bytes = 0;
      for (let i = 0; i < text.length; i += 1) {
        const code = text.charCodeAt(i);
        if (code < 0x80) bytes += 1;
        else if (code < 0x800) bytes += 2;
        else if (code >= 0xd800 && code <= 0xdbff) {
          bytes += 4;
          i += 1;
        } else bytes += 3;
      }
      return new Uint8Array(bytes);
    }
  };
}

type Host = {
  run(
    source: string,
    configJson: string,
    onStep?: (done: number, total: number) => void,
    cancelled?: () => boolean,
  ): string;
  strip(source: string): string;
};

(globalThis as unknown as { __strategyHost: Host }).__strategyHost = {
  run(source, configJson, onStep, cancelled) {
    const config = JSON.parse(configJson) as StrategyRunConfig;
    if (onStep || cancelled) {
      config.progress = {
        ...(config.progress ?? {}),
        ...(onStep ? { onStep } : {}),
        ...(cancelled ? { cancelled } : {}),
      };
    }
    return JSON.stringify(runStrategy(source, config));
  },
  strip(source) {
    return stripTypeScript(source);
  },
};
