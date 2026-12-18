import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { App } from "../../App";
import { readers } from "../reader/api";
import { kobo, type DeviceStatus, type Preview } from "./api";

afterEach(() => vi.restoreAllMocks());
const reader = {
  kind: "kobo" as const,
  id: "device-a",
  model: "Kobo Clara BW",
  firmware: "4.40",
  profile_id: "clara-bw",
};
const status: DeviceStatus = {
  device: reader,
  database: {
    version: 222,
    writable: true,
    newer: false,
    message: "Indexed book metadata is supported.",
  },
  available_bytes: 100,
  library: [{ id: "next", title: "Next volume", series: "Series", number: 2, cover: null }],
  books: [
    {
      volume_id: "old",
      title: "Finished volume",
      state: "Finished",
      percent: 100,
      path: "OkuuManga/series/old.kepub.epub",
    },
  ],
  recoverable: [],
};
const preview: Preview = {
  token: "reviewed",
  incoming: [
    {
      volume_id: "next",
      title: "Next volume",
      path: "OkuuManga/series/new.kepub.epub",
      bytes: 150,
    },
  ],
  discarded_partials: [],
  removals: [
    {
      volume_id: "old",
      title: "Finished volume",
      path: "OkuuManga/series/old.kepub.epub",
      bytes: 90,
    },
  ],
  available_bytes: 100,
  staging_bytes: 150,
  reclaim_bytes: 90,
  net_free_bytes: -60,
  shortfall_bytes: 50,
  remaining_shortfall_bytes: 0,
};

it.each(["Light", "Dark"])(
  "requires separate keyboard approval before freeing space in %s",
  async (theme) => {
    vi.spyOn(readers, "devices").mockResolvedValue([reader]);
    vi.spyOn(kobo, "status").mockResolvedValue(status);
    vi.spyOn(kobo, "preview").mockResolvedValue(preview);
    const apply = vi.spyOn(kobo, "apply").mockResolvedValue(preview);
    const user = userEvent.setup();
    render(<App />);
    const press = async (el: HTMLElement, key = "{Enter}") => {
      el.focus();
      await user.keyboard(key);
    };
    screen.getByRole("tab", { name: "Library" }).focus();
    await user.keyboard("{End}");
    await press(screen.getByRole("button", { name: theme }));
    screen.getByRole("tab", { name: "Settings" }).focus();
    await user.keyboard("{ArrowLeft}");
    const panel = within(screen.getByRole("region", { name: "My Reader" }));
    await press(await panel.findByLabelText("Next volume"), " ");
    await press(panel.getByLabelText("Remove finished OkuuManga books"), " ");
    await press(panel.getByRole("button", { name: "Preview sync" }));
    const details = within(
      await panel.findByRole("region", { name: "Sync preview" }),
    );
    expect(details.getByText(/50 bytes/)).toBeVisible();
    expect(details.getByText("Send to Kobo")).toBeVisible();
    expect(details.getByText("Remove from Kobo")).toBeVisible();
    const confirm = details.getByRole("button", {
      name: "Apply reviewed sync",
    });
    expect(confirm).toBeDisabled();
    await press(details.getByLabelText(/free finished space first/), " ");
    await press(confirm);
    expect(apply).toHaveBeenCalledWith(
      reader.id,
      expect.objectContaining({ volumes: ["next"], remove_finished: true }),
      "reviewed",
      true,
    );
    expect(await panel.findByText(/Transfer complete/)).toBeVisible();
  },
);

it("drops the preview when the selection changes and disables cleanup for a newer schema", async () => {
  const user = userEvent.setup();
  vi.spyOn(readers, "devices").mockResolvedValue([reader]);
  vi.spyOn(kobo, "status").mockResolvedValue({
    ...status,
    database: {
      version: 999,
      writable: false,
      newer: true,
      message: "File-only transfer.",
    },
  });
  vi.spyOn(kobo, "preview").mockResolvedValue({
    ...preview,
    shortfall_bytes: 0,
    removals: [],
  });
  render(<App />);
  await user.click(screen.getByRole("tab", { name: "My Reader" }));
  const panel = within(screen.getByRole("region", { name: "My Reader" }));
  const volume = await panel.findByLabelText("Next volume");
  expect(
    panel.getByLabelText("Remove finished OkuuManga books"),
  ).toBeDisabled();
  expect(
    panel.getByRole("button", { name: "Repair indexed metadata" }),
  ).toBeDisabled();
  await user.click(volume);
  await user.click(panel.getByRole("button", { name: "Preview sync" }));
  expect(
    await panel.findByRole("region", { name: "Sync preview" }),
  ).toBeVisible();
  await user.click(volume);
  expect(panel.queryByRole("region", { name: "Sync preview" })).toBeNull();
});

it("rebuilds the reviewed sync with the selected crop and strip settings", async () => {
  const user = userEvent.setup();
  vi.spyOn(readers, "devices").mockResolvedValue([reader]);
  vi.spyOn(kobo, "status").mockResolvedValue(status);
  const inspect = vi.spyOn(kobo, "preview").mockResolvedValue(preview);
  render(<App />);
  await user.click(screen.getByRole("tab", { name: "My Reader" }));
  const panel = within(screen.getByRole("region", { name: "My Reader" }));
  await user.click(await panel.findByLabelText("Next volume"));
  await user.click(panel.getByRole("button", { name: "Preview sync" }));
  expect(await panel.findByRole("region", { name: "Sync preview" })).toBeVisible();
  expect(inspect).toHaveBeenLastCalledWith(reader.id, expect.objectContaining({ auto_crop: true, slice_long_strips: true }));
  await user.click(screen.getByRole("tab", { name: "Library" }));
  await user.click(screen.getByRole("tab", { name: "My Reader" }));
  expect(panel.getByLabelText("Next volume")).toBeChecked();
  expect(panel.getByRole("region", { name: "Sync preview" })).toBeVisible();
  await user.click(screen.getByRole("tab", { name: "Settings" }));
  await user.click(screen.getByLabelText(/Guarded margin auto-crop/));
  await user.click(screen.getByLabelText(/Auto-slice vertical webtoon/));
  await user.click(screen.getByRole("tab", { name: "My Reader" }));
  expect(panel.queryByRole("region", { name: "Sync preview" })).toBeNull();
  await user.click(await panel.findByLabelText("Next volume"));
  await user.click(panel.getByRole("button", { name: "Preview sync" }));
  expect(inspect).toHaveBeenLastCalledWith(reader.id, expect.objectContaining({ auto_crop: false, slice_long_strips: false }));
});

it("can apply a reverted interruption when the installed book is already current", async () => {
  const user = userEvent.setup();
  vi.spyOn(readers, "devices").mockResolvedValue([reader]);
  vi.spyOn(kobo, "status").mockResolvedValue(status);
  const reset = { ...preview, incoming: [], removals: [], discarded_partials: preview.incoming, shortfall_bytes: 0 };
  vi.spyOn(kobo, "preview").mockResolvedValue(reset);
  vi.spyOn(kobo, "apply").mockResolvedValue(reset);
  render(<App />);
  await user.click(screen.getByRole("tab", { name: "My Reader" }));
  const panel = within(screen.getByRole("region", { name: "My Reader" }));
  await user.click(await panel.findByLabelText("Next volume"));
  await user.click(panel.getByRole("button", { name: "Preview sync" }));
  expect(await panel.findByText("Reset interrupted transfers")).toBeVisible();
  await user.click(panel.getByRole("button", { name: "Apply reviewed sync" }));
  expect(await panel.findByText(/Interrupted update cleared/)).toBeVisible();
});

it("refreshes the same reader with one status request after discovery", async () => {
  const user = userEvent.setup();
  vi.spyOn(readers, "devices").mockResolvedValue([reader]);
  const reads = vi
    .spyOn(kobo, "status")
    .mockResolvedValueOnce({ ...status, library: [] })
    .mockResolvedValue(status);
  render(<App />);
  await user.click(screen.getByRole("tab", { name: "My Reader" }));
  const panel = within(screen.getByRole("region", { name: "My Reader" }));
  await panel.findByText(/Import a volume/);
  await user.click(panel.getByRole("button", { name: "Refresh readers" }));
  await panel.findByLabelText("Next volume");
  expect(reads).toHaveBeenCalledTimes(2);
});

it.each(["Light", "Dark"])("allows keyboard selection while previously sent books are checked in %s", async theme => {
  vi.spyOn(readers, "devices").mockResolvedValue([reader]);
  vi.spyOn(kobo, "status").mockResolvedValueOnce({
    ...status, pending_verification: ["old"],
    books: [{ ...status.books[0], state: "Checking file…", percent: null }],
  }).mockResolvedValue(status);
  let finish!: () => void;
  const checking = new Promise<void>(resolve => { finish = resolve; });
  const verify = vi.spyOn(kobo, "verifyBook").mockReturnValue(checking);
  const user = userEvent.setup();
  render(<App />);
  screen.getByRole("tab", {name: "Library"}).focus();
  await user.keyboard("{End}");
  screen.getByRole("button", {name: theme}).focus();
  await user.keyboard("{Enter}");
  screen.getByRole("tab", {name: "Settings"}).focus();
  await user.keyboard("{ArrowLeft}");
  const panel = within(screen.getByRole("region", { name: "My Reader" }));
  expect(await panel.findByText(/Checking file/)).toBeVisible();
  expect(verify).toHaveBeenCalledWith(reader.id, "old");
  const volume = panel.getByLabelText("Next volume");
  volume.focus();
  await user.keyboard(" ");
  expect(volume).toBeChecked();
  expect(panel.getByRole("button", {name:"Preview sync"})).toBeEnabled();
  finish();
  expect(await panel.findByText(/100% read/)).toBeVisible();
  expect(volume).toBeChecked();
  expect(volume).toHaveFocus();
  expect(verify).toHaveBeenCalledTimes(1);
});
