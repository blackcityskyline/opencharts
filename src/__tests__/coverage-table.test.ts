// 54.5 — the coverage table the planner reads. lcov repeats a function once per
// crate build, so the parse has to pair each FNDA with its own FN record and the
// uncovered list has to sum by source line.
import { describe, expect, it } from "vitest";

import { parseLcov, uncoveredPublic } from "../../scripts/coverage-table.mjs";

const LCOV = [
  "SF:/repo/server/crates/oc-core/src/demo.rs",
  "FN:5,size_position",
  "FN:5,size_position",
  "FN:9,never_called",
  "FN:9,never_called",
  "FN:12,round6",
  "FN:20,internal_helper",
  "FNDA:7,size_position",
  "FNDA:0,size_position",
  "FNDA:0,never_called",
  "FNDA:0,never_called",
  "FNDA:2,round6",
  "FNDA:0,internal_helper",
  "LF:40",
  "LH:31",
  "end_of_record",
].join("\n");

describe("coverage table (54.5)", () => {
  it("pairs each hit count with its own function record", () => {
    const file = parseLcov(LCOV)[0]!;
    expect(file.functions.map((fn) => [fn.line, fn.hits])).toEqual([
      [5, 7],
      [5, 0],
      [9, 0],
      [9, 0],
      [12, 2],
      [20, 0],
    ]);
    expect(file.linesFound).toBe(40);
    expect(file.linesHit).toBe(31);
  });

  it("lists a public function only when every copy of its line is unhit", () => {
    const file = parseLcov(LCOV)[0]!;
    const source = [
      "",
      "",
      "",
      "",
      "pub fn size_position(input: &Input) -> Result {",
      "",
      "",
      "",
      "pub fn never_called() {",
      "",
      "",
      "pub fn round6(value: f64) -> f64 {",
      "",
      "",
      "",
      "",
      "",
      "",
      "pub(crate) fn internal_helper() {",
    ].join("\n");
    expect(uncoveredPublic(file, () => source)).toEqual(["never_called"]);
  });
});
