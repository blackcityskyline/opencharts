/**
 * 55.1 — the build must carry the attribution, not just the source.
 *
 * TradingView's Apache-2.0 terms require the notice on the page users see, so
 * a refactor that quietly drops Settings → About must fail the gate rather
 * than ship a chart without it. Runs on `dist/` after `npm run build`.
 */

import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dist = join(root, "dist");

const NOTICE = ["TradingView Lightweight Charts", "Copyright (c) 2025 TradingView, Inc."];

function walk(dir) {
  return readdirSync(dir).flatMap((entry) => {
    const path = join(dir, entry);
    return statSync(path).isDirectory() ? walk(path) : [path];
  });
}

let files;
try {
  files = walk(dist).filter((path) => /\.(js|html)$/.test(path));
} catch {
  console.error("check:notice — no dist/; run `npm run build` first");
  process.exit(1);
}

const bundle = files.map((path) => readFileSync(path, "utf8")).join("\n");
const missing = NOTICE.filter((line) => !bundle.includes(line));

if (missing.length > 0) {
  console.error(
    `check:notice — the built bundle is missing the Lightweight Charts notice:\n${missing
      .map((line) => `  ${line}`)
      .join("\n")}\nRestore Settings → About (src/pages/trading/AboutTab.tsx).`,
  );
  process.exit(1);
}

console.log(`check:notice — attribution present in ${files.length} built files`);
