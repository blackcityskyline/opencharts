/// <reference types="vitest" />
import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import path from "path";

export default defineConfig({
  plugins: [react()],
  test: {
    globals: true,
    environment: "jsdom",
    setupFiles: ["./src/__tests__/setup.ts"],
    include: ["src/**/*.test.{ts,tsx}"],
    css: false,
    // The composition tests dynamically import the whole terminal (panels, query
    // cache, chart). On a cold 2-core CI runner that takes over 5s — the default
    // timeout — and the killed render leaves React work pending, which surfaces as
    // "window is not defined" after teardown.
    testTimeout: 15_000,
  },
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },
});
