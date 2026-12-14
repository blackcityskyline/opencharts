import { defineConfig, loadEnv, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import { visualizer } from "rollup-plugin-visualizer";
import fs from "fs";
import path from "path";
import {
  buildCsp,
  buildHeadersFile,
  extraConnectFromEnv,
  SANDBOX_CSP,
} from "./src/hyperliquid/compliance/csp.ts";

/**
 * Production-only security headers. The strict CSP is injected as a <meta> tag
 * (so it also applies on hosts that cannot set headers) and a matching
 * dist/_headers is written. Dev is untouched: the dev server needs inline
 * scripts and a websocket for HMR, which a strict CSP would break.
 */
function securityHeaders(): Plugin {
  let csp = "";
  let headersFile = "";
  let outDir = "";
  return {
    name: "openbroker-security-headers",
    apply: "build",
    configResolved(config) {
      const env = loadEnv(config.mode, config.root, ["VITE_"]);
      const opts = {
        extraConnect: extraConnectFromEnv(env),
        allowOanda: env.VITE_OCD !== "1",
        allowTradingView: env.VITE_CSP_ALLOW_TRADINGVIEW === "1",
      };
      csp = buildCsp(opts);
      headersFile = buildHeadersFile(opts);
      outDir = path.resolve(config.root, config.build.outDir);
    },
    transformIndexHtml() {
      return [
        { tag: "meta", attrs: { "http-equiv": "Content-Security-Policy", content: csp }, injectTo: "head-prepend" },
      ];
    },
    closeBundle() {
      // Same policy plus header-only directives; replaces the static public/_headers copy.
      if (fs.existsSync(outDir)) fs.writeFileSync(path.join(outDir, "_headers"), headersFile);
    },
  };
}

/**
 * The sandbox page needs its own CSP, and nginx sets it in production. Serving
 * the same header from `vite` keeps the e2e run honest and lets `npm run dev`
 * reproduce a CSP failure instead of hiding it until deploy.
 */
function sandboxHeaders(): Plugin {
  type Middleware = (
    req: { url?: string },
    res: { setHeader(name: string, value: string): void },
    next: () => void,
  ) => void;
  const middleware: Middleware = (req, res, next) => {
    // Test-only route (30.12): the sandbox page as a host that never has the CSP
    // header would serve it, so the fail-closed self-test can be exercised. Dev
    // only — `dist/` never contains it.
    if (req.url?.startsWith("/__nocsp/host.html")) {
      const body = fs.readFileSync(path.resolve(__dirname, "public/sandbox/host.html"));
      (res as unknown as { setHeader(name: string, value: string): void; end(body: Buffer): void })
        .setHeader("Content-Type", "text/html; charset=utf-8");
      (res as unknown as { end(body: Buffer): void }).end(body);
      return;
    }
    if (req.url?.startsWith("/sandbox/")) {
      res.setHeader("Content-Security-Policy", SANDBOX_CSP);
      res.setHeader("Cache-Control", "no-store");
      res.setHeader("X-Content-Type-Options", "nosniff");
    }
    next();
  };
  return {
    name: "opencharts-sandbox-headers",
    configureServer(server) {
      server.middlewares.use(middleware as Parameters<typeof server.middlewares.use>[0]);
    },
    configurePreviewServer(server) {
      server.middlewares.use(middleware as Parameters<typeof server.middlewares.use>[0]);
    },
  };
}

export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, __dirname, ["VITE_"]);
  // `VITE_*` lands in the public bundle. In an ocd build the browser must not
  // hold an OANDA token at all: the server proxies the feed.
  if (env.VITE_OCD === "1" && env.VITE_OANDA_TOKEN) {
    throw new Error(
      "VITE_OCD=1 build with VITE_OANDA_TOKEN set: the token would be inlined into public JavaScript. " +
        "Remove it from .env.local (the OANDA token belongs in deploy/.env.api, server-side only).",
    );
  }
  return {
  // GitHub Pages serves a project site from /<repo>/, so the demo workflow sets
  // BASE_PATH. Local builds and self-hosting stay at the domain root.
  base: process.env.BASE_PATH ?? "/",
  plugins: [
    react(),
    securityHeaders(),
    sandboxHeaders(),
    // `npm run analyze` writes dist/bundle-stats.html: every module with its
    // raw and gzip size and the chunks that import it (docs/diagnostics/2026-12-bundle.md).
    ...(process.env.ANALYZE === "1"
      ? [visualizer({ filename: "dist/bundle-stats.html", template: "raw-data", gzipSize: true })]
      : []),
  ],
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
      "@propsim/types": path.resolve(__dirname, "./src/vendor/types.ts"),
    },
  },
  build: {
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes("node_modules")) {
            if (
              id.includes("/react/") ||
              id.includes("/react-dom/") ||
              id.includes("/react-router") ||
              id.includes("/@radix-ui/") ||
              id.includes("/@tanstack/") ||
              id.includes("/zustand/") ||
              id.includes("/scheduler/")
            ) {
              return "vendor-react";
            }
            if (id.includes("/lucide-react/")) {
              return "vendor-icons";
            }
          }
        },
      },
    },
  },
  server: {
    port: 5173,
    // 54.2: the browser run points both at the real `ocd` the same way the
    // deploy's nginx does, so cookies and `/ws` stay same-origin.
    proxy: {
      "/api": {
        target: env.VITE_OCD_PROXY ?? "http://localhost:3000",
        // Keep the browser's Host: `ocd` rejects a state-changing request whose
        // Origin names another host (29.2).
        changeOrigin: false,
      },
      "/ws": {
        target: (env.VITE_OCD_PROXY ?? "http://localhost:3000").replace("http", "ws"),
        ws: true,
      },
    },
  },
  };
});
