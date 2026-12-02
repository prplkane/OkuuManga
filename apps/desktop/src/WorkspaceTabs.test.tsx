import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { App } from "./App";
import { readers } from "./features/reader/api";

afterEach(() => vi.restoreAllMocks());

const workspaces = ["Library", "Discover", "My Reader", "Settings"] as const;
type Workspace = (typeof workspaces)[number];

function activePanel(name: Workspace) {
  const tab = screen.getByRole("tab", { name, selected: true });
  const panel = screen.getByRole("tabpanel");
  expect(tab).toHaveFocus();
  expect(tab).toHaveAttribute("aria-controls", panel.id);
  expect(screen.getAllByRole("tab").filter((el) => el.tabIndex === 0)).toEqual([tab]);
  expect(panel).toHaveAccessibleName(name);
  expect(panel).toHaveAttribute("aria-labelledby", tab.id);
  expect(within(panel).getByRole("heading", { name, level: 1 })).toBeVisible();
  return panel;
}

it.each([["Light", "paper"], ["Dark", "night"]])(
  "navigates four workspaces and enters only the selected panel in %s",
  async (theme, value) => {
    const user = userEvent.setup();
    const devices = vi.spyOn(readers, "devices").mockResolvedValue([]);
    render(<App />);
    await screen.findAllByRole("button", { name: "Edit" });
    const tabs = within(screen.getByRole("tablist", { name: "Workspace" })).getAllByRole("tab");
    expect(tabs.map((tab) => tab.textContent)).toEqual(workspaces);
    await user.tab();
    activePanel("Library");
    await user.keyboard("{End}{Tab}{Tab}{Tab}");
    if (theme === "Dark") await user.tab();
    expect(screen.getByRole("button", { name: theme })).toHaveFocus();
    await user.keyboard("{Enter}");
    expect(document.documentElement.dataset.theme).toBe(value);
    for (let i = 0; i < (theme === "Light" ? 3 : 4); i++) await user.tab({ shift: true });
    activePanel("Settings");
    expect(devices).not.toHaveBeenCalled();
    await user.keyboard("{ArrowRight}"); // Wrap to Library.

    const firstControls = [
      () => screen.getByRole("button", { name: /Import CBZ/ }),
      () => screen.getByRole("searchbox", { name: "MangaDex title or series link" }),
      () => screen.getByRole("button", { name: "Refresh readers" }),
      () => screen.getByRole("button", { name: "System" }),
    ];
    for (const [index, name] of workspaces.entries()) {
      const panel = activePanel(name);
      await user.tab();
      expect(panel).toHaveFocus();
      await user.tab();
      expect(firstControls[index]()).toHaveFocus();
      await user.tab({ shift: true });
      await user.tab({ shift: true });
      activePanel(name);
      await user.keyboard("{ArrowRight}");
    }
    activePanel("Library");
    for (const name of [...workspaces].reverse()) {
      await user.keyboard("{ArrowLeft}");
      activePanel(name);
    }
    await user.keyboard("{End}{ArrowLeft}{Home}");
    activePanel("Library");
    expect(devices).toHaveBeenCalledTimes(1);
  },
);
