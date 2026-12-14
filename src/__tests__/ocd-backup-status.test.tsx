import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { BackupStatus } from "@/pages/trading/BackupStatus";

/**
 * Settings → Data → Backup (docs/ROADMAP.md → 53.4): the line turns red when
 * the server says the newest snapshot is older than three days, and says how
 * long it has been.
 */

function server(status: unknown) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response(JSON.stringify(status), { status: 200 })),
  );
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("the last-backup line", () => {
  it("turns red and counts the days past the threshold", async () => {
    server({
      last: { name: "2026-12-06T08-00-00Z", createdAt: "2026-12-06T08-00-00Z", bytes: 1_048_576 },
      ageSeconds: 5 * 86_400,
      staleAfterSeconds: 3 * 86_400,
      stale: true,
    });
    render(<BackupStatus baseUrl="http://box" intervalMs={60_000} />);
    const line = await screen.findByText("No backup for 5 days · last 1.0 MB");
    expect(line.className).toContain("text-red-500");
  });

  it("stays quiet for a snapshot from this hour", async () => {
    server({
      last: { name: "2026-12-11T08-00-00Z", createdAt: "2026-12-11T08-00-00Z", bytes: 1_048_576 },
      ageSeconds: 3_600,
      staleAfterSeconds: 3 * 86_400,
      stale: false,
    });
    render(<BackupStatus baseUrl="http://box" intervalMs={60_000} />);
    const line = await screen.findByText("Last backup 1 h ago · 1.0 MB");
    expect(line.className).not.toContain("text-red-500");
  });

  it("is red when there has never been a backup", async () => {
    server({ last: null, ageSeconds: null, staleAfterSeconds: 3 * 86_400, stale: true });
    render(<BackupStatus baseUrl="http://box" intervalMs={60_000} />);
    const line = await screen.findByText("No backup yet");
    expect(line.className).toContain("text-red-500");
  });
});
