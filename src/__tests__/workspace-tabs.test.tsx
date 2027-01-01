import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  addLayoutTab,
  closeLayoutTab,
  nextLayoutName,
  reorderLayoutTabs,
  workspaceLayoutsKey,
} from "../pages/trading/workspace-tabs.ts";
import { WorkspaceTabs } from "../pages/trading/WorkspaceTabs.tsx";
import { TopBar } from "../pages/trading/TopBar.tsx";
import { ModeSwitcher } from "../pages/trading/WorkspaceMode.tsx";
import { makeLayout, parseLayouts, serializeLayouts, layoutsStorageKey } from "../pages/trading/chart-layouts.ts";

function store() {
  const one = makeLayout("Layout 1", 1, "EURUSD", "15m");
  const two = makeLayout("Layout 2", 1, "BTCUSD", "1h");
  return { active: one.name, layouts: [one, two] };
}

beforeEach(() => {
  localStorage.clear();
});

describe("80.3 workspace tabs store", () => {
  it("creates a uniquely named tab and makes it active", () => {
    const base = store();
    expect(nextLayoutName(base)).toBe("Layout 3");
    const next = addLayoutTab(base, "Layout 3", "GBPUSD", "5m");
    expect(next.active).toBe("Layout 3");
    expect(next.layouts.map((layout) => layout.name)).toEqual([
      "Layout 1",
      "Layout 2",
      "Layout 3",
    ]);
    expect(next.layouts[2]!.cells[0]).toMatchObject({ symbol: "GBPUSD", timeframe: "5m" });
  });

  it("closes a tab, falls back to a neighbour and never deletes the last one", () => {
    const base = store();
    const closedActive = closeLayoutTab({ ...base, active: "Layout 2" }, "Layout 2");
    expect(closedActive.layouts.map((layout) => layout.name)).toEqual(["Layout 1"]);
    expect(closedActive.active).toBe("Layout 1");
    const single = { active: "Layout 1", layouts: [base.layouts[0]!] };
    expect(closeLayoutTab(single, "Layout 1")).toBe(single);
  });

  it("reorders tabs without changing the active one", () => {
    const next = reorderLayoutTabs({ ...store(), active: "Layout 2" }, 0, 1);
    expect(next.layouts.map((layout) => layout.name)).toEqual(["Layout 2", "Layout 1"]);
    expect(next.active).toBe("Layout 2");
  });

  it("keeps Terminal and Lab layouts under separate storage keys", () => {
    expect(workspaceLayoutsKey("u1", "trading")).toBe(layoutsStorageKey("u1"));
    expect(workspaceLayoutsKey("u1", "lab")).not.toBe(workspaceLayoutsKey("u1", "trading"));
    const round = parseLayouts(serializeLayouts(store()));
    expect(round?.layouts.map((layout) => layout.name)).toEqual(["Layout 1", "Layout 2"]);
  });
});

describe("80.3 workspace tabs component", () => {
  it("shows tabs, renames on double click, closes and activates", async () => {
    const user = userEvent.setup();
    const base = store();
    const onActivate = vi.fn();
    const onRename = vi.fn();
    const onClose = vi.fn();
    const onReorder = vi.fn();
    render(
      <WorkspaceTabs
        layouts={base.layouts}
        active="Layout 1"
        onActivate={onActivate}
        onRename={onRename}
        onClose={onClose}
        onReorder={onReorder}
      />,
    );
    const tabs = screen.getAllByRole("tab");
    expect(tabs[0]).toHaveAttribute("aria-selected", "true");
    await user.click(tabs[1]!);
    expect(onActivate).toHaveBeenCalledWith("Layout 2");

    await user.dblClick(tabs[0]!);
    const input = screen.getByLabelText("Rename workspace tab");
    await user.clear(input);
    await user.type(input, "Scalping{Enter}");
    expect(onRename).toHaveBeenCalledWith("Layout 1", "Scalping");

    await user.click(screen.getByRole("button", { name: "Close Layout 2" }));
    expect(onClose).toHaveBeenCalledWith("Layout 2");

    const data = { setData: vi.fn(), getData: () => "0" };
    fireEvent.dragStart(tabs[0]!, { dataTransfer: data });
    fireEvent.drop(tabs[1]!, { dataTransfer: { ...data, getData: () => "0" } });
    expect(onReorder).toHaveBeenCalledWith(0, 1);
  });
});

describe("80.3 workspace dropdown", () => {
  it("lists open tabs, recent layouts, New layout and a searchable Open layout", async () => {
    const user = userEvent.setup();
    const onSelectLayout = vi.fn();
    const onNewLayout = vi.fn();
    render(
      <TopBar
        modeSwitcher={<ModeSwitcher mode="trading" onChange={() => undefined} />}
        workspaceLayouts={["Layout 1", "Layout 2"]}
        activeLayout="Layout 2"
        recentLayouts={["Layout 1"]}
        onSelectLayout={onSelectLayout}
        onNewLayout={onNewLayout}
        onOpenLayout={() => undefined}
      />,
    );
    await user.click(screen.getByRole("button", { name: "Workspace" }));
    const menu = screen.getByRole("menu", { name: "Workspace" });
    expect(within(menu).getByText("Open tabs")).toBeTruthy();
    expect(within(menu).getByText("Recent")).toBeTruthy();
    await user.click(within(menu).getByRole("menuitem", { name: "Layout 1" }));
    expect(onSelectLayout).toHaveBeenCalledWith("Layout 1");

    await user.click(screen.getByRole("button", { name: "Workspace" }));
    const again = screen.getByRole("menu", { name: "Workspace" });
    await user.click(within(again).getByRole("menuitem", { name: "New layout" }));
    expect(onNewLayout).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole("button", { name: "Workspace" }));
    const third = screen.getByRole("menu", { name: "Workspace" });
    await user.click(within(third).getByRole("menuitem", { name: "Open layout" }));
    const search = screen.getByLabelText("Search layouts");
    await user.type(search, "2");
    await user.click(screen.getByRole("menuitem", { name: "Layout 2" }));
    expect(onSelectLayout).toHaveBeenCalledWith("Layout 2");
  });
});
