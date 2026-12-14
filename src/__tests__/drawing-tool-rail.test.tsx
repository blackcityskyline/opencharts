import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { keyForId, listCommands } from "@/lib/commands";
import { DrawingToolRail } from "@/pages/trading/DrawingToolRail";

describe("drawing toolbar split buttons", () => {
  it("changes the button face when a tool is chosen from the arrow", () => {
    const onDrawingTool = vi.fn();
    render(<DrawingToolRail drawingTool="none" onDrawingTool={onDrawingTool} />);

    // The face starts on the group's first tool, and it arms it directly.
    fireEvent.click(screen.getByLabelText("Trend Line"));
    expect(onDrawingTool).toHaveBeenLastCalledWith("trendline");

    fireEvent.click(screen.getByLabelText("Lines tools"));
    expect(screen.getByLabelText("Lines tools")).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(screen.getByText("Ray"));
    expect(onDrawingTool).toHaveBeenLastCalledWith("ray");

    // The arrow changed the face; the face repeats it without opening a menu.
    const face = screen.getByLabelText("Ray");
    expect(screen.queryByText("Extend Line")).not.toBeInTheDocument();
    fireEvent.click(face);
    expect(onDrawingTool).toHaveBeenLastCalledWith("ray");
  });

  it("arms the same tool again only while it is not already active", () => {
    const onDrawingTool = vi.fn();
    render(<DrawingToolRail drawingTool="trendline" onDrawingTool={onDrawingTool} />);
    // Clicking the armed face leaves the tool instead of re-arming it.
    fireEvent.click(screen.getByLabelText("Trend Line"));
    expect(onDrawingTool).toHaveBeenLastCalledWith("none");
  });

  it("registers every tool as a command, with a key only where one exists", () => {
    const onDrawingTool = vi.fn();
    const view = render(
      <DrawingToolRail drawingTool="none" onDrawingTool={onDrawingTool} />,
    );
    const ids = listCommands().map((command) => command.id);
    expect(ids).toContain("draw.trendline");
    expect(ids).toContain("draw.ray");
    expect(keyForId("draw.trendline")).toBe("alt+t");
    expect(keyForId("draw.ray")).toBeUndefined();

    // The command carries the live props and runs the same click.
    act(() => {
      listCommands().find((command) => command.id === "draw.trendline")!.run();
    });
    expect(onDrawingTool).toHaveBeenCalledWith("trendline");

    // Unmounted, the ids are gone: no stale command can arm a dead rail.
    view.unmount();
    const after = listCommands().map((command) => command.id);
    expect(after).not.toContain("draw.trendline");
  });

  it("closes the menu on Escape", () => {
    render(<DrawingToolRail drawingTool="none" onDrawingTool={() => {}} />);
    fireEvent.click(screen.getByLabelText("Lines tools"));
    expect(screen.getByText("Ray")).toBeInTheDocument();
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByText("Ray")).not.toBeInTheDocument();
  });

  it("docks to the top and hides", () => {
    render(<DrawingToolRail drawingTool="none" onDrawingTool={() => {}} />);
    fireEvent.click(screen.getByLabelText("Dock toolbar to the top"));
    fireEvent.click(screen.getByLabelText("Dock toolbar to the left"));
    fireEvent.click(screen.getByLabelText("Hide toolbar"));
    expect(screen.getByLabelText("Show drawing tools")).toBeInTheDocument();
  });
});
