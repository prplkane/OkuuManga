import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as ipc from "./lib/ipc";
import { App } from "./App";

afterEach(() => vi.restoreAllMocks());

describe("Library workspace", () => {
  it("sends a chapter's edited credits on conversion and leaves automatic credits available for other chapters", async () => {
    const user = userEvent.setup();
    const [first, second] = await ipc.listLibraryItems();
    vi.spyOn(ipc, "listLibraryItems").mockResolvedValue([{ ...first, authors: ["First Writer"] }, second]);
    const convert = vi.spyOn(ipc, "convertQueuedItem");
    render(<App />);
    const field = await screen.findByRole("textbox", { name: /chapter authors/i });
    expect(field).toHaveValue("First Writer");
    await user.clear(field);
    await user.type(field, "Writer, First{Enter}Artist");
    const [firstRow, secondRow] = (await screen.findAllByRole("row")).slice(1);
    await user.click(within(firstRow).getByRole("button", { name: "Convert" }));
    expect(convert).toHaveBeenCalledWith(expect.objectContaining({ authors: ["Writer, First", "Artist"] }));
    await user.click(within(secondRow).getByRole("button", { name: "Edit" }));
    expect(field).toHaveValue("");
    await user.click(within(secondRow).getByRole("button", { name: "Convert" }));
    expect(convert).toHaveBeenLastCalledWith(expect.objectContaining({ authors: undefined }));
  });
  it("keeps a newer byline draft when an earlier save finishes", async () => {
    const user = userEvent.setup();
    const [base] = await ipc.listLibraryItems();
    const old: ipc.QueuedImportItem = {...base, authors: ["Cover Writer"], status: "converted", pages_label: "1", output_path: "book.kepub.epub"};
    vi.spyOn(ipc, "listLibraryItems").mockResolvedValue([old]);
    let finish!: (rows: ipc.QueuedImportItem[]) => void;
    const save = vi.spyOn(ipc, "saveItemPreferences").mockReturnValueOnce(new Promise((resolve) => {finish = resolve;}));
    render(<App />);
    const field = await screen.findByRole("textbox", { name: /chapter authors/i });
    await user.clear(field);
    await user.type(field, "Writer");
    expect(screen.queryByText(/Converted — ready/)).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save volume settings" }));
    await user.type(field, "{Enter}Artist");
    await act(async () => { finish([{...old, authors: ["Writer"], status: "imported", output_path: null}]); });
    expect(field).toHaveValue("Writer\nArtist");
    expect(screen.queryByText("Saved", {exact: true})).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save volume settings" }));
    expect(save).toHaveBeenLastCalledWith(expect.objectContaining({author_draft:"Writer\nArtist"}), expect.anything());
  });

  it("restores stored rows and reimports a source only once", async () => {
    const user = userEvent.setup();
    const [sample] = await ipc.listLibraryItems();
    const row = {
      ...sample,
      id: "stored-7",
      title: "Stored volume 7",
      series_index: 7,
      user_locked: true,
    };
    vi.spyOn(ipc, "listLibraryItems").mockResolvedValue([row]);
    vi.spyOn(ipc, "pickAndRegisterArchive").mockResolvedValue(row);
    render(<App />);
    await screen.findByText("Stored volume 7");
    await user.click(screen.getByRole("button", { name: /Import CBZ/ }));
    expect(screen.getAllByRole("button", { name: "Edit" })).toHaveLength(1);
    expect(screen.getByLabelText("Volume #")).toHaveValue(7);
    expect(screen.getByLabelText(/Lock volume assignment/)).toBeChecked();
  });

  it("discards visible and late proposals on selection changes, including a return to the original row", async () => {
    const user = userEvent.setup();
    const proposal = await ipc.lookupSeriesMetadataOnline("First series");
    let finish!: (value: ipc.MatchProposalDto) => void;
    const delayed = new Promise<ipc.MatchProposalDto>((resolve) => {
      finish = resolve;
    });
    vi.spyOn(ipc, "lookupSeriesMetadataOnline")
      .mockResolvedValueOnce(proposal)
      .mockReturnValueOnce(delayed);
    const confirm = vi.spyOn(ipc, "confirmSeriesMatch");
    render(<App />);
    const edits = await screen.findAllByRole("button", { name: "Edit" });
    const lookup = () => screen.getByRole("button", { name: /Lookup AniList/ });
    const offered = () =>
      screen.queryByRole("button", { name: /Confirm & apply match/ });
    await user.click(lookup());
    expect(offered()).toBeInTheDocument();
    await user.click(edits[1]);
    expect(offered()).toBeNull();
    await user.click(edits[0]);
    await user.click(lookup());
    await user.click(edits[1]);
    await user.click(edits[0]);
    await act(async () => {
      finish(proposal);
      await delayed;
    });
    expect(offered()).toBeNull();
    expect(confirm).not.toHaveBeenCalled();
  });
  it("renders untrusted <img onerror=...> metadata strictly as plain text without injecting DOM nodes", async () => {
    const { container } = render(<App />);

    expect(
      await screen.findByText(/Lanterns <img onerror=alert\(1\)> Vol\. 01/),
    ).toBeInTheDocument();

    const images = container.querySelectorAll("img");
    expect(images).toHaveLength(1);
    expect(images[0]).toHaveClass("app-mark");
  });

  it("supports keyboard theme switching, explicit metadata confirmation, and conversion", async () => {
    const user = userEvent.setup();
    const convert = vi.spyOn(ipc, "convertQueuedItem");
    vi.spyOn(ipc, "getAppVersion").mockResolvedValue("0.2.1-beta.3");
    render(<App />);

    await user.tab();
    expect(screen.getByRole("tab", { name: "Library" })).toHaveFocus();
    await user.keyboard("{End}");
    await screen.findByRole("option", { name: /Kobo Clara BW/ });

    const lightBtn = screen.getByRole("button", { name: "Light" });
    lightBtn.focus();
    await user.keyboard("{Enter}");
    expect(document.documentElement.dataset.theme).toBe("paper");

    const darkBtn = screen.getByRole("button", { name: "Dark" });
    darkBtn.focus();
    await user.keyboard(" ");
    expect(document.documentElement.dataset.theme).toBe("night");

    const about = within(screen.getByRole("region", { name: "About OkuuManga" }));
    expect(await about.findByText("Version 0.2.1-beta.3")).toBeVisible();
    const report = about.getByRole("link", { name: "Report a problem" });
    await user.tab();
    expect(report).toHaveFocus();
    expect(report).toHaveAttribute("href", "https://github.com/prplkane/OkuuManga/issues/new/choose");
    expect(report).toHaveAttribute("target", "_blank");

    await user.selectOptions(screen.getByRole("combobox", { name: "Double-page spreads" }), "keep");
    screen.getByRole("tab", { name: "Settings" }).focus();
    await user.keyboard("{Home}");

    const lookupBtn = screen.getByRole("button", {
      name: /Lookup AniList \/ MangaDex/i,
    });
    lookupBtn.focus();
    await user.keyboard("{Enter}");

    const confirmBtn = await screen.findByRole("button", {
      name: /Confirm & apply match/i,
    });
    confirmBtn.focus();
    await user.keyboard("{Enter}");

    expect(
      screen.getByText(
        /The Moon Rabbit’s Bookshop \(Canonical Edition\) - Vol\. 01/,
      ),
    ).toBeInTheDocument();

    const rows = screen.getAllByRole("row");
    const firstDataRow = rows[1];
    const convertBtn = within(firstDataRow).getByRole("button", {
      name: "Convert",
    });
    convertBtn.focus();
    await user.keyboard("{Enter}");

    expect(convert).toHaveBeenCalledWith(expect.objectContaining({ spread_mode: "keep" }));
    expect(
      await within(firstDataRow).findByText("Converted — ready for Kobo"),
    ).toBeInTheDocument();
  });
});
