import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { DrawingLine } from "@/pages/trading/constants";
import { DeleteAlertChoice } from "@/pages/trading/DrawingToolsOverlay";

const drawing: DrawingLine = {
  id: "h1",
  type: "horizontal",
  price: 1.2,
  color: "#fff",
  alertEnabled: true,
};

describe("deleting a drawing with an alert", () => {
  it("shows the delete-or-detach choice before anything happens", () => {
    const onDeleteAlert = vi.fn();
    const onDetachAlert = vi.fn();
    const onCancel = vi.fn();
    render(
      <DeleteAlertChoice
        drawing={drawing}
        onDeleteAlert={onDeleteAlert}
        onDetachAlert={onDetachAlert}
        onCancel={onCancel}
      />,
    );
    expect(screen.getByText(/delete.*alert/i)).toBeInTheDocument();
    expect(onDeleteAlert).not.toHaveBeenCalled();
    expect(onDetachAlert).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: /detach alert/i }));
    expect(onDetachAlert).toHaveBeenCalledTimes(1);
    expect(onDeleteAlert).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: /cancel/i }));
    expect(onCancel).toHaveBeenCalledTimes(1);
  });

  it("can delete both the alert and the drawing", () => {
    const onDeleteAlert = vi.fn();
    render(
      <DeleteAlertChoice
        drawing={drawing}
        onDeleteAlert={onDeleteAlert}
        onDetachAlert={() => {}}
        onCancel={() => {}}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /delete alert and drawing/i }));
    expect(onDeleteAlert).toHaveBeenCalledTimes(1);
  });
});
