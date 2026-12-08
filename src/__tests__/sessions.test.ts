import { describe, expect, it } from "vitest";

import cases from "../../server/fixtures/sessions/cases.json";
import {
  DEFAULT_SESSIONS,
  parseSessions,
  sessionContains,
  sessionHour,
  sessionWindow,
} from "../lib/sessions.ts";

/**
 * 38.1 — the same fixture the Rust implementation is tested against. The
 * client only has `Intl`, so this is what pins its DST handling to the server's.
 */

const sessions = cases.sessions.map((entry) => ({
  id: entry.id,
  label: entry.label ?? entry.id,
  start: Number(entry.start.slice(0, 2)) * 60 + Number(entry.start.slice(3)),
  end: Number(entry.end.slice(0, 2)) * 60 + Number(entry.end.slice(3)),
  tz: entry.tz,
}));

const byId = (id: string) => sessions.find((session) => session.id === id)!;
const epoch = (iso: string) => Date.parse(iso) / 1000;

describe("sessions", () => {
  it("computes the shared windows, DST included", () => {
    for (const one of cases.windows) {
      const window = sessionWindow(byId(one.session), one.date);
      expect(window.start, `${one.session} ${one.date} start`).toBe(epoch(one.start));
      expect(window.end, `${one.session} ${one.date} end`).toBe(epoch(one.end));
    }
  });

  it("answers contains and the hour index", () => {
    for (const one of cases.contains) {
      expect(sessionContains(byId(one.session), epoch(one.ts)), `${one.session} ${one.ts}`).toBe(
        one.inside,
      );
    }
    for (const one of cases.hours) {
      expect(sessionHour(byId(one.session), epoch(one.ts)), `${one.session} ${one.ts}`).toBe(
        one.hour,
      );
    }
  });

  it("parses the edited JSON shape and rejects bad config", () => {
    expect(parseSessions(JSON.stringify(cases.sessions))).toEqual(sessions);
    expect(DEFAULT_SESSIONS.map((session) => session.id)).toEqual(["asia", "london", "newyork"]);
    expect(() => parseSessions('[{"id":"x","start":"8","end":"09:00","tz":"UTC"}]')).toThrow();
    expect(() => parseSessions("{}")).toThrow();
  });
});
