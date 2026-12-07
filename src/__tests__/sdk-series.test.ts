import { describe, expect, it } from "vitest";
import { Series } from "../sdk/series";
import { Var } from "../sdk/var";

describe("Series", () => {
  it("reads from the newest bar backwards and is NaN beyond history", () => {
    const series = new Series([10, 20, 30]);
    expect(series.length).toBe(3);
    expect(series.at()).toBe(30);
    expect(series.at(0)).toBe(30);
    expect(series.at(1)).toBe(20);
    expect(series.at(2)).toBe(10);
    expect(series.at(3)).toBeNaN();
    expect(series.at(-1)).toBeNaN();
  });

  it("min/max skip NaN and are NaN when the window has no value", () => {
    const series = new Series([1, Number.NaN, 5, 3]);
    expect(series.max()).toBe(5);
    expect(series.min()).toBe(1);
    expect(series.max(2)).toBe(5); // NaN, 5, 3 → last two
    expect(series.min(2)).toBe(3);
    expect(new Series([Number.NaN]).min()).toBeNaN();
  });

  it("pushes and truncates without exposing the backing array", () => {
    const input = [1, 2];
    const series = new Series(input);
    series.push(3);
    input.push(99);
    expect(series.length).toBe(3);
    expect(series.at()).toBe(3);
    series.truncate(2);
    expect(series.length).toBe(2);
    expect(series.at()).toBe(2);
  });
});

describe("Var", () => {
  it("rolls back to the last commit after N forming updates", () => {
    const cell = new Var(0);
    cell.commit();
    for (let update = 1; update <= 10; update++) {
      cell.value = update;
      expect(cell.value).toBe(update);
      cell.rollback();
      expect(cell.value).toBe(0);
    }
  });

  it("commit makes the current value the new rollback target", () => {
    const cell = new Var("a");
    cell.value = "b";
    cell.commit();
    cell.value = "c";
    cell.rollback();
    expect(cell.value).toBe("b");
  });
});
