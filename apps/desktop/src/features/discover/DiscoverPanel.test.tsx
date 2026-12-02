import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { App } from "../../App";
import * as library from "../../lib/ipc";
import { downloads, type CatalogLink, type Download } from "./api";

afterEach(() => vi.restoreAllMocks());

const chapter: Download = {
  id: "ae140825-275d-4ab3-8ecd-c38ec679ccb9",
  title: "Lanterns · Chapter 2",
  state: "downloading",
  saved_bytes: 65_536,
  total_bytes: 131_072,
  parts: 1,
  finished_parts: 0,
  reason: null,
  retry_at: null,
  source_id: null,
};

async function openDiscover() {
  const user = userEvent.setup();
  vi.spyOn(downloads, "available").mockReturnValue(true);
  render(<App />);
  screen.getByRole("tab", { name: "Library" }).focus();
  await user.keyboard("{ArrowRight}");
  expect(screen.getByRole("tab", { name: "Discover" })).toHaveFocus();
  expect(screen.getByRole("tabpanel", { name: "Discover" })).toBeVisible();
  return user;
}

it("renders saved byte progress, then the provider's pause reason and automatic retry time", async () => {
  const due = Date.now() + 60_000;
  const read = vi
    .spyOn(downloads, "snapshot")
    .mockResolvedValueOnce({ jobs: [chapter], worker_error: null })
    .mockResolvedValue({
      jobs: [
        {
          ...chapter,
          state: "paused",
          reason: "Guest chapter quota reached.",
          retry_at: due,
        },
      ],
      worker_error: null,
    });
  const user = await openDiscover();
  expect(await screen.findByText("64 KiB of 128 KiB")).toBeVisible();
  expect(screen.getByRole("progressbar")).toHaveAttribute("value", "65536");
  expect(screen.getByText("50%")).toBeVisible();
  expect(
    await screen.findByText(
      "Guest chapter quota reached.",
      {},
      { timeout: 3000 },
    ),
  ).toBeVisible();
  expect(screen.getByText("Paused")).toBeVisible();
  expect(document.querySelector("time")).toHaveAttribute(
    "datetime",
    new Date(due).toISOString(),
  );
  expect(screen.queryByRole("button", { name: "Retry download" })).toBeNull();
  screen.getByRole("tab", { name: "Discover" }).focus();
  await user.keyboard("{Home}");
  expect(screen.getByRole("tabpanel", { name: "Library" })).toBeVisible();
  expect(read).toHaveBeenCalledTimes(2);
});

it("replaces an expired archive by job ID and retains its provider wait", async () => {
  const due = Date.now() + 60_000;
  const job: Download = {...chapter, state: "paused", retry_at: due, reason: "Provider cooldown", can_replace_link: true};
  vi.spyOn(downloads,"snapshot").mockResolvedValue({jobs:[job], worker_error:null});
  const replace = vi.spyOn(downloads,"replaceLink").mockResolvedValue();
  const user = await openDiscover();
  const button = await screen.findByRole("button",{name:"Replace expired link"});
  button.focus();
  await user.keyboard("{Enter}");
  await user.type(screen.getByRole("textbox",{name:"Replacement CBZ URL"}),"https://publisher.example/new.cbz");
  screen.getByRole("button",{name:"Save replacement link"}).focus();
  await user.keyboard("{Enter}");
  expect(replace).toHaveBeenCalledWith(job.id,"https://publisher.example/new.cbz");
  expect(screen.queryByRole("textbox",{name:"Replacement CBZ URL"})).not.toBeInTheDocument();
  expect(screen.getByText("Provider cooldown")).toBeVisible();
});

it("retries a manual pause by job ID and opens the imported chapter in Library", async () => {
  const [sample] = await library.listLibraryItems();
  const row = { ...sample, id: "imported-chapter", title: "Finished volume" };
  let done = false;
  vi.spyOn(library, "listLibraryItems").mockImplementation(async () =>
    done ? [sample, row] : [sample],
  );
  vi.spyOn(downloads, "snapshot").mockImplementation(async () => ({
    jobs: [
      done
        ? {
            ...chapter,
            state: "complete",
            source_id: row.id,
            finished_parts: 1,
            saved_bytes: 131_072,
          }
        : {
            ...chapter,
            state: "paused",
            total_bytes: null,
            reason: "Access denied <img onerror=alert(1)>",
          },
    ],
    worker_error: null,
  }));
  const retry = vi.spyOn(downloads, "retry").mockImplementation(async () => {
    done = true;
  });
  const user = await openDiscover();
  const button = await screen.findByRole("button", { name: "Retry download" });
  expect(
    screen.getByText("Access denied <img onerror=alert(1)>"),
  ).toBeVisible();
  expect(screen.getByRole("progressbar")).not.toHaveAttribute("value");
  expect(document.querySelectorAll("img")).toHaveLength(1);
  button.focus();
  await user.keyboard("{Enter}");
  expect(retry).toHaveBeenCalledWith(chapter.id);
  (await screen.findByRole("button", { name: "Open in Library" })).focus();
  await user.keyboard("{Enter}");
  expect(await screen.findByDisplayValue("Finished volume")).toBeVisible();
  expect(screen.getByRole("tab", { name: "Library" })).toHaveFocus();
});

it("recovers an older download's byline and opens the existing Library row with the keyboard", async () => {
  const [sample] = await library.listLibraryItems();
  let credited = false;
  const oldJob: Download = { ...chapter, state: "complete", source_id: sample.id, can_refresh_credits: true };
  vi.spyOn(library, "listLibraryItems").mockImplementation(async () => [
    { ...sample, authors: credited ? ["River Artist"] : [] },
  ]);
  vi.spyOn(downloads, "snapshot").mockResolvedValue({ jobs: [oldJob], worker_error: null });
  const lookup = vi.spyOn(downloads, "refreshCredits").mockImplementation(async () => {
    credited = true;
    return { ...oldJob, can_refresh_credits: false };
  });
  const user = await openDiscover();
  (await screen.findByRole("button", { name: "Look up chapter credits" })).focus();
  await user.keyboard("{Enter}");
  expect(lookup).toHaveBeenCalledWith(chapter.id);
  expect(await screen.findByDisplayValue("River Artist")).toBeVisible();
  expect(screen.getByRole("tab", { name: "Library" })).toHaveFocus();
});

it("browses a linked OPDS feed, drops a stale catalog response and enqueues the selected entry", async () => {
  vi.spyOn(downloads, "snapshot").mockResolvedValue({
    jobs: [],
    worker_error: null,
  });
  let finish!: (links: CatalogLink[]) => void;
  const old = new Promise<CatalogLink[]>((resolve) => {
    finish = resolve;
  });
  const feed = "http://catalog.example/chapters";
  const nav = {
    id: "series",
    kind: "catalog" as const,
    title: "Lanterns",
    url: feed,
  };
  const entry = {
    id: "chapter-2",
    kind: "archive" as const,
    title: "Chapter <2>",
    url: "http://catalog.example/two.cbz",
  };
  const browse = vi
    .spyOn(downloads, "catalog")
    .mockReturnValueOnce(old)
    .mockResolvedValueOnce([nav])
    .mockResolvedValueOnce([entry]);
  const add = vi.spyOn(downloads, "add").mockResolvedValue(chapter);
  const user = await openDiscover();
  await user.selectOptions(screen.getByLabelText("Source"), "opds");
  const url = screen.getByLabelText("Catalog URL");
  await user.type(url, "http://old.example/atom{Enter}");
  await user.clear(url);
  await user.type(url, "http://catalog.example/atom{Enter}");
  expect(
    await screen.findByRole("button", { name: "Open catalog Lanterns" }),
  ).toBeVisible();
  await act(async () => {
    finish([]);
    await old;
  });
  screen.getByRole("button", { name: "Open catalog Lanterns" }).focus();
  await user.keyboard("{Enter}");
  (await screen.findByRole("button", { name: "Download Chapter <2>" })).focus();
  await user.keyboard("{Enter}");
  expect(browse).toHaveBeenLastCalledWith(feed);
  expect(add).toHaveBeenCalledWith(
    { kind: "opds", feed, entry: "chapter-2" },
    "Chapter <2>",
  );
});

it("accepts MangaDex chapter links and IDs and keeps invalid input out of the queue", async () => {
  vi.spyOn(downloads, "snapshot").mockResolvedValue({
    jobs: [],
    worker_error: null,
  });
  const add = vi.spyOn(downloads, "add").mockResolvedValue(chapter);
  const user = await openDiscover();
  const input = screen.getByLabelText("Chapter link or ID");
  await user.type(input, "not-a-chapter{Enter}");
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Enter a MangaDex chapter link",
  );
  expect(add).not.toHaveBeenCalled();
  await user.clear(input);
  await user.type(input, `https://mangadex.org/chapter/${chapter.id}/1{Enter}`);
  await user.type(input, `${chapter.id}{Enter}`);
  expect(add).toHaveBeenCalledTimes(2);
  expect(add).toHaveBeenLastCalledWith(
    { kind: "manga_dex", chapter: chapter.id },
    undefined,
  );
});

it("adds a background import without overwriting unsaved volume edits", async () => {
  const [sample] = await library.listLibraryItems();
  let rows = [sample];
  let imported!: () => void;
  vi.spyOn(downloads, "onImport").mockImplementation(async (handler) => {
    imported = handler;
    return () => {};
  });
  vi.spyOn(library, "listLibraryItems").mockImplementation(async () => rows);
  const user = userEvent.setup();
  render(<App />);
  const input = await screen.findByLabelText("Volume display title");
  await user.clear(input);
  await user.type(input, "Unsaved title");
  rows = [sample, { ...sample, id: "downloaded", title: "Newly imported" }];
  await act(async () => {
    imported();
  });
  expect(await screen.findByText("Newly imported")).toBeVisible();
  expect(input).toHaveValue("Unsaved title");
  await waitFor(() =>
    expect(
      within(screen.getByRole("table")).getAllByRole("button", {
        name: "Edit",
      }),
    ).toHaveLength(2),
  );
});
