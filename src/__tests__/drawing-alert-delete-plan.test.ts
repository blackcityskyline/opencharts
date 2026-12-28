import { describe, expect, it } from "vitest";
import type { DrawingLine } from "@/pages/trading/constants";
import { planDrawingDelete } from "@/pages/trading/drawing-delete";

const armed: DrawingLine = {
  id: "a1",
  type: "horizontal",
  price: 1.2,
  color: "#fff",
  alertEnabled: true,
  hidden: true,
  detached: true,
};
const plain: DrawingLine = {
  id: "p1",
  type: "trendline",
  price: 1.1,
  price2: 1.3,
  color: "#fff",
};

describe("drawing delete planner", () => {
  it("keeps a hidden detached alert in the delete-or-detach choice", () => {
    const plan = planDrawingDelete([armed, plain], ["a1"]);
    expect(plan.armed.map((drawing) => drawing.id)).toEqual(["a1"]);
    expect(plan.rest).toEqual([]);
  });

  it("keeps the unarmed drawings when clearing a mixed set", () => {
    const plan = planDrawingDelete([armed, plain], null);
    expect(plan.armed.map((drawing) => drawing.id)).toEqual(["a1"]);
    expect(plan.rest).toEqual(["p1"]);
  });
});
