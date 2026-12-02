import { act, render, screen, within, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { App } from "../../App";
import { kobo } from "../kobo/api";
import { readers, type Catalog, type ReaderInfo, type Suggestion } from "./api";

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.removeItem("okuu.reader.scope.v1");
});
const device: ReaderInfo = {
  id: "sample",
  kind: "kobo",
  model: "Clara BW",
  firmware: "4.45",
  profile_id: "clara-bw",
};
const first = {
  id: "item1",
  title: "001 - Moon Vol. 1",
  series: null,
  number: null,
  folder: "Moon",
  state: "Reading",
  percent: 37.5,
  editable: true,
};
const second = {
  ...first,
  id: "item2",
  title: "002 - Moon Vol. 2",
  state: "Unread",
  percent: 0,
};
const group: Suggestion = {
  token: "reviewed",
  series: "Moon",
  reason: "Matching volume numbers.",
  edits: [first, second].map((b, i) => ({
    id: b.id,
    old_title: b.title,
    old_series: null,
    old_number: null,
    title: "Moon · Vol. " + (i + 1),
    number: String(i + 1),
  })),
};
const catalog: Catalog = {
  books: [first, second],
  suggestions: [group],
  notice: null,
  progress_available: true,
};

it("approves only the missing books for the selected author", async () => {
  const aya = { id: "aya-1", title: "Stone Path" };
  const early = { id: "bea-1", title: "Winter" };
  const late = { id: "bea-2", title: "Spring" };
  const other = {
    name: "Aya Stone",
    identity: null,
    missing: [aya, { id: "aya-2", title: "Road" }],
    collected: [],
  };
  const chosen = {
    name: "Bea Day",
    identity: "shelf-bea",
    missing: [late],
    collected: [early],
  };
  vi.spyOn(readers, "devices").mockResolvedValue([device]);
  vi.spyOn(readers, "catalog").mockResolvedValue(catalog);
  vi.spyOn(kobo, "status").mockResolvedValue({
    device,
    database: { version: 176, writable: true, newer: false, message: "Ready" },
    available_bytes: 100,
    library: [],
    books: [],
    recoverable: [],
  });
  const data = { shelves: [], undo: null, author_suggestions: [other, chosen] };
  vi.spyOn(readers, "collections")
    .mockResolvedValueOnce(data)
    .mockResolvedValue({ ...data, author_suggestions: [other] });
  vi.spyOn(readers, "previewCollection").mockResolvedValue({
    name: chosen.name,
    token: "bea-additions",
    creates: false,
    add: [late],
    remove: [],
  });
  const apply = vi
    .spyOn(readers, "applyCollection")
    .mockResolvedValue({ updated: 1, backup: "snapshot.sqlite" });
  const user = userEvent.setup();
  render(<App />);
  await user.click(screen.getByRole("tab", { name: "My Reader" }));
  const suggestions = await screen.findByRole("button", { name: "Suggestions" });
  // The list stays disabled until the sync panel has loaded.
  await waitFor(() => expect(suggestions).toBeEnabled());
  await user.click(suggestions);
  const toggle = await screen.findByRole("button", {
    name: "Author collection suggestions",
  });
  await waitFor(() => expect(toggle).toBeEnabled());
  await user.click(toggle);
  await user.selectOptions(
    await screen.findByLabelText("Suggested author"),
    chosen.name,
  );
  const group = within(screen.getByRole("region", { name: chosen.name }));
  expect(
    group.getByRole("list", { name: "Missing from collection" }),
  ).toHaveTextContent(late.title);
  expect(
    group.getByRole("list", { name: "Already collected" }),
  ).toHaveTextContent(early.title);
  expect(group.queryByText(aya.title)).toBeNull();
  group.getByRole("button", { name: "Review additions" }).focus();
  await user.keyboard("{Enter}");
  expect(apply).not.toHaveBeenCalled();
  const approve = await screen.findByRole("button", {
    name: "Approve additions",
  });
  approve.focus();
  await user.keyboard("{Enter}");
  expect(apply).toHaveBeenCalledWith(
    device.id,
    {
      name: chosen.name,
      identity: chosen.identity,
      add: [late.id],
      remove: [],
      author_suggestion: true,
    },
    "bea-additions",
  );
  expect(
    await screen.findByText("Added 1 book to “Bea Day” on the Kobo."),
  ).toBeVisible();
  expect(await screen.findByRole("region", { name: other.name })).toBeVisible();
});

it.each(["Light", "Dark"])(
  "waits for sync and for Windows to release the reader before reporting safe removal in %s",
  async (theme) => {
    let connected = true;
    const removable = { ...device, can_eject: true };
    vi.spyOn(readers, "devices").mockImplementation(async () =>
      connected ? [removable] : [],
    );
    vi.spyOn(readers, "catalog").mockResolvedValue(catalog);
    const book = {
      id: "moon",
      title: "Moon volume",
      series: "Moon",
      number: 1,
        cover: null,
    };
    vi.spyOn(kobo, "status").mockResolvedValue({
      device,
      database: {
        version: 176,
        writable: true,
        newer: false,
        message: "Ready",
      },
      available_bytes: 100,
      library: [book],
      books: [],
      recoverable: [],
    });
    const plan = {
      token: "send",
      incoming: [
        {
          volume_id: book.id,
          title: book.title,
          bytes: 8,
          path: "books/moon.epub",
        },
      ],
      removals: [],
      discarded_partials: [],
      available_bytes: 100,
      staging_bytes: 8,
      reclaim_bytes: 0,
      net_free_bytes: -8,
      shortfall_bytes: 0,
      remaining_shortfall_bytes: 0,
    };
    vi.spyOn(kobo, "preview").mockResolvedValue(plan);
    let finishSync!: () => void;
    vi.spyOn(kobo, "apply").mockImplementation(
      () =>
        new Promise((resolve) => {
          finishSync = () => resolve(plan);
        }),
    );
    let release!: () => void;
    const eject = vi
      .spyOn(readers, "eject")
      .mockRejectedValueOnce(new Error("Windows is still using this reader."))
      .mockImplementationOnce(
        () =>
          new Promise<void>((resolve) => {
            release = () => {
              connected = false;
              resolve();
            };
          }),
      );
    const user = userEvent.setup();
    const press = async (control: HTMLElement, keys = "{Enter}") => {
      control.focus();
      await user.keyboard(keys);
    };
    render(<App />);
    await press(screen.getByRole("tab", { name: "Library" }), "{End}");
    await press(screen.getByRole("button", { name: theme }));
    await press(screen.getByRole("tab", { name: "Settings" }), "{ArrowLeft}");
    const checkbox = await screen.findByRole("checkbox", { name: book.title });
    await waitFor(() => expect(checkbox).toBeEnabled());
    await press(checkbox, " ");
    await press(screen.getByRole("button", { name: "Preview sync" }));
    await press(
      await screen.findByRole("button", { name: "Apply reviewed sync" }),
    );
    const button = screen.getByRole("button", { name: "Eject reader" });
    await waitFor(() => expect(button).toBeDisabled());
    await user.tab();
    expect(button).not.toHaveFocus();
    expect(eject).not.toHaveBeenCalled();
    await act(async () => finishSync());
    await waitFor(() => expect(button).toBeEnabled());
    await press(button);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Windows is still using",
    );
    expect(screen.queryByText(/Safe to unplug/)).toBeNull();
    await press(button);
    expect(
      await screen.findByRole("button", { name: "Ejecting…" }),
    ).toBeDisabled();
    expect(screen.queryByText(/Safe to unplug/)).toBeNull();
    await act(async () => release());
    expect(await screen.findByText("Clara BW · Safe to unplug")).toBeVisible();
    expect(await screen.findByText(/Connect your Kobo by USB/)).toBeVisible();
    expect(eject).toHaveBeenCalledTimes(2);
  },
);

it.each(["Light", "Dark"])(
  "reviews an existing reader collection with the keyboard in %s",
  async (theme) => {
    vi.spyOn(readers, "devices").mockResolvedValue([device]);
    vi.spyOn(kobo, "status").mockResolvedValue({
      device,
      database: {
        version: 176,
        writable: true,
        newer: false,
        message: "Index ready.",
      },
      available_bytes: 100,
      library: [],
      books: [],
      recoverable: [],
    });
    vi.spyOn(readers, "catalog").mockResolvedValue(catalog);
    const apply = vi
      .spyOn(readers, "apply")
      .mockResolvedValue({ updated: 2, backup: "reader-backup.sqlite" });
    const user = userEvent.setup();
    const press = async (el: HTMLElement, keys = "{Enter}") => {
      el.focus();
      await user.keyboard(keys);
    };
    render(<App />);
    await press(screen.getByRole("tab", { name: "Library" }), "{End}");
    await press(screen.getByRole("button", { name: theme }));
    await press(screen.getByRole("tab", { name: "Settings" }), "{ArrowLeft}");
    const region = within(
      await screen.findByRole("region", { name: "Books on this reader" }),
    );
    expect(await region.findByText("Reading · 37.5%")).toBeVisible();
    const filter = region.getByRole("combobox", { name: "Reading status" });
    // The list stays disabled until the sync panel has loaded.
    await waitFor(() => expect(filter).toBeEnabled());
    await user.selectOptions(filter, "Reading");
    expect(
      region.queryByRole("button", { name: "Edit " + second.title }),
    ).toBeNull();
    await user.selectOptions(filter, "");
    await press(region.getByRole("button", { name: "Suggestions" }));
    await press(region.getByText("Organization suggestions (1)"));
    const reviewButton = region.getByRole("button", {
      name: "Review group Moon",
    });
    await press(reviewButton);
    const review = within(
      await region.findByRole("region", { name: "Review changes" }),
    );
    expect(review.getByText("Moon · Vol. 1")).toBeVisible();
    // A keyboard user can reopen the review before the next screen repaint.
    const nextFrame = vi.spyOn(window, "requestAnimationFrame").mockImplementation(() => 1);
    await press(review.getByRole("button", { name: "Cancel review" }));
    expect(apply).not.toHaveBeenCalled();
    expect(reviewButton).toHaveFocus();
    nextFrame.mockRestore();
    await user.keyboard("{Enter}");
    expect(region.getByRole("heading", { name: "Review changes" })).toHaveFocus();
    await press(region.getByRole("button", { name: "Apply on Kobo" }));
    expect(apply).toHaveBeenCalledWith("sample", "reviewed", null);
    expect(
      await region.findByText(/2 books updated on the Kobo/),
    ).toBeVisible();
  },
);

it("opens a mounted reader, reviews a manual edit and copies a book through its adapter", async () => {
  vi.spyOn(readers, "devices").mockResolvedValue([]);
  vi.spyOn(readers, "choose").mockResolvedValue({
    ...device,
    kind: "folder",
    model: "Books",
  });
  const original = { ...first, state: null, percent: null };
  const snapshot = {
    ...catalog,
    books: [original],
    progress_available: false,
    suggestions: [],
  };
  vi.spyOn(readers, "catalog").mockResolvedValue(snapshot);
  const preview = vi
    .spyOn(readers, "preview")
    .mockResolvedValue({ ...group, token: "manual" });
  const apply = vi
    .spyOn(readers, "apply")
    .mockResolvedValue({ updated: 1, backup: null });
  const copy = vi.spyOn(readers, "copy").mockResolvedValue(true);
  const status = vi.spyOn(kobo, "status");
  const user = userEvent.setup();
  render(<App />);
  await user.click(screen.getByRole("tab", { name: "My Reader" }));
  await user.click(
    await screen.findByRole("button", { name: "Open reader folder" }),
  );
  expect(
    await screen.findByText(
      "Reading progress is unavailable from this reader.",
    ),
  ).toBeVisible();
  expect(
    screen.queryByRole("button", { name: "Repair indexed metadata" }),
  ).toBeNull();
  await user.click(screen.getByRole("button", { name: "Edit " + first.title }));
  const input = screen.getByRole("textbox", { name: "Book title" });
  await user.clear(input);
  await user.type(input, "First volume");
  await user.click(screen.getByRole("button", { name: "Preview changes" }));
  const draft = {
    id: first.id,
    title: "First volume",
    series: null,
    number: null,
  };
  expect(preview).toHaveBeenCalledWith("sample", draft);
  expect(apply).not.toHaveBeenCalled();
  await user.click(
    await screen.findByRole("button", { name: "Save in OkuuManga" }),
  );
  expect(apply).toHaveBeenCalledWith("sample", "manual", draft);
  expect(await screen.findByText("1 book updated in OkuuManga.")).toBeVisible();
  const send = await screen.findByRole("button", { name: "Copy a book here" });
  await waitFor(() => expect(send).toBeEnabled());
  await user.click(send);
  expect(await screen.findByText("Book copied and verified.")).toBeVisible();
  expect(copy).toHaveBeenCalledWith("sample");
  expect(status).not.toHaveBeenCalled();
});

it("uses the saved series numbers in list and grid and restores the full catalog order", async () => {
  const titles = [
    ["Afterword", null],
    ["Bonus", "special"],
    ["Ch. 323", "323"],
    ["Notes", " "],
    ["Vol. 1 · Prologue", "0"],
    ["Vol. 2", "2"],
    ["Vol. 2 (alternate)", "2.0"],
    ["Vol. 2 (extra)", "2.5"],
    ["Vol. 10", "10"],
  ] as const;
  const books = titles.map(([title, number]) => ({
    ...first,
    id: title,
    title,
    number,
    series: "Moon",
  }));
  vi.spyOn(readers, "devices").mockResolvedValue([
    { ...device, kind: "folder" },
  ]);
  vi.spyOn(readers, "catalog").mockResolvedValue({
    ...catalog,
    books,
    suggestions: [],
  });
  const user = userEvent.setup();
  render(<App />);
  await user.click(screen.getByRole("tab", { name: "My Reader" }));
  await user.click(await screen.findByRole("button", { name: "All books" }));
  const list = within(
    await screen.findByRole("list", { name: "Reader books" }),
  );
  const visibleTitles = () =>
    list.getAllByRole("strong").map((el) => el.textContent);
  const series = screen.getByRole("combobox", { name: "Series" });
  await user.selectOptions(series, within(series).getByRole("option", { name: "Moon" }));
  for (const mode of ["List", "Grid"]) {
    screen.getByRole("button", { name: mode }).focus();
    await user.keyboard("{Enter}");
    expect(visibleTitles()).toEqual([
      "Vol. 1 · Prologue",
      "Vol. 2",
      "Vol. 2 (alternate)",
      "Vol. 2 (extra)",
      "Vol. 10",
      "Ch. 323",
      "Afterword",
      "Bonus",
      "Notes",
    ]);
  }
  await user.selectOptions(series, "");
  expect(visibleTitles()).toEqual(titles.map(([title]) => title));
});

it.each(["Light", "Dark"])(
  "checks opening pages and keeps the same covers and review in both layouts in %s",
  async (theme) => {
    localStorage.removeItem("okuu.reader.layout.v1");
    const folder = { ...device, kind: "folder" as const };
    vi.spyOn(readers, "devices").mockResolvedValue([folder]);
    vi.spyOn(readers, "catalog").mockResolvedValue({
      ...catalog,
      suggestions: [],
    });
    const jpg = "data:image/jpeg;base64,dGVzdA==";
    const fetchCovers = vi
      .spyOn(readers, "covers")
      .mockResolvedValue({ item2: jpg });
    const proof = "Opening page 2 · image text (OCR) · Moon";
    const assisted = {
      ...group,
      token: "pages-review",
      evidence: { item2: proof },
      cover_ids: ["item1", "item2"],
    };
    const check = vi.spyOn(readers, "checkPages").mockResolvedValue({
      ...catalog,
      suggestions: [assisted],
      page_scan: { checked: 2, unavailable: 1, ocr_available: true },
    });
    const apply = vi.spyOn(readers, "apply");
    const user = userEvent.setup();
    const press = async (el: HTMLElement) => {
      el.focus();
      await user.keyboard("{Enter}");
    };
    render(<App />);
    await press(screen.getByRole("tab", { name: "Settings" }));
    await press(screen.getByRole("button", { name: theme }));
    await press(screen.getByRole("tab", { name: "My Reader" }));
    const books = await screen.findByRole("list", { name: "Reader books" });
    expect(books).toHaveClass("reader-items--grid");
    expect(screen.getByRole("button", { name: "Grid" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    const initial = within(books).getAllByRole("listitem");
    await waitFor(() =>
      expect(initial[1].querySelector("img")).toHaveAttribute("src", jpg),
    );
    expect(initial[0].querySelector(".reader-cover")).toHaveAttribute(
      "data-placeholder",
      "true",
    );
    expect(fetchCovers).toHaveBeenCalledWith("sample", ["item1", "item2"]);
    expect(check).not.toHaveBeenCalled();
    await press(screen.getByRole("button", { name: "Suggestions" }));
    await press(screen.getByText("Organization suggestions (0)"));
    const scanButton = screen.getByRole("button", {
      name: "Check opening pages",
    });
    await press(scanButton);
    expect(
      await screen.findByText(/Checked 2 books. 1 could not be opened/),
    ).toBeVisible();
    expect(check).toHaveBeenCalledWith("sample");
    expect(scanButton).toHaveFocus();
    const groups = screen.getByRole("list", { name: "Suggested groups" });
    for (const mode of ["List", "Grid"]) {
      const choice = screen.getByRole("button", { name: mode });
      await press(choice);
      expect(choice).toHaveAttribute("aria-pressed", "true");
      expect(choice).toHaveFocus();
      expect(books).toHaveClass("reader-items--" + mode.toLowerCase());
      expect(groups).toHaveClass("reader-items--" + mode.toLowerCase());
      expect(groups.querySelector("img")).toHaveAttribute("src", jpg);
      const trigger = within(groups).getByRole("button", {
        name: "Review group Moon",
      });
      await press(trigger);
      expect(screen.getByText(proof)).toBeVisible();
      await press(screen.getByRole("button", { name: "Cancel review" }));
      await waitFor(() => expect(trigger).toHaveFocus());
    }
    expect(apply).not.toHaveBeenCalled();
  },
);

it("browses saved shelves, unfiled books and native collections independently of suggestions", async () => {
  const books = [
    { ...first, series: "Moon", number: "12" },
    { ...second, series: "Moon", number: "2" },
    { ...first, id: "loose", title: "Loose chapter" },
  ];
  vi.spyOn(readers, "devices").mockResolvedValue([device]);
  vi.spyOn(readers, "catalog").mockResolvedValue({ ...catalog, books });
  vi.spyOn(readers, "covers").mockResolvedValue({});
  vi.spyOn(readers, "collections").mockResolvedValue({
    shelves: [{ name: "Weekend", identity: "shelf-id", members: ["loose", second.id] }],
    undo: null, author_suggestions: [],
  });
  const user = userEvent.setup();
  render(<App />);
  await user.click(screen.getByRole("tab", { name: "My Reader" }));
  const moon = await screen.findByRole("button", { name: "Open Moon, 2 books" });
  expect(screen.getByRole("button", { name: "Series" })).toHaveAttribute("aria-pressed", "true");
  expect(screen.getByRole("button", { name: "Suggestions" })).toHaveAttribute("aria-expanded", "false");
  await user.click(moon);
  const titles = () => within(screen.getByRole("list", { name: "Reader books" })).getAllByRole("strong").map(e => e.textContent);
  expect(titles()).toEqual([second.title, first.title]);
  await user.click(screen.getByRole("button", { name: "Back to Series" }));
  expect(screen.getByRole("button", { name: "Open Moon, 2 books" })).toHaveFocus();
  await user.click(screen.getByRole("button", { name: "Open No series, 1 book" }));
  expect(titles()).toEqual(["Loose chapter"]);
  await user.click(screen.getByRole("button", { name: "Collections" }));
  await user.click(screen.getByRole("button", { name: "Open Weekend, 2 books" }));
  expect(titles()).toEqual([second.title, "Loose chapter"]);
  await user.click(screen.getByRole("button", { name: "All books" }));
  expect(titles()).toEqual([first.title, second.title, "Loose chapter"]);
  expect(localStorage.getItem("okuu.reader.scope.v1")).toBe("all");
});

it("keeps a saved list choice and the first visible book when the page size changes", async () => {
  localStorage.setItem("okuu.reader.layout.v1", "list");
  const books = Array.from({ length: 150 }, (_, i) => ({
    ...first,
    id: "book" + i,
    title: "Book " + (i + 1),
  }));
  vi.spyOn(readers, "devices").mockResolvedValue([
    { ...device, kind: "folder" },
  ]);
  vi.spyOn(readers, "catalog").mockResolvedValue({
    ...catalog,
    books,
    suggestions: [],
  });
  const user = userEvent.setup();
  const press = async (el: HTMLElement) => {
    el.focus();
    await user.keyboard("{Enter}");
  };
  render(<App />);
  await press(screen.getByRole("tab", { name: "My Reader" }));
  const list = await screen.findByRole("list", { name: "Reader books" });
  expect(list).toHaveClass("reader-items--list");
  expect(screen.getByText("1–20 of 150 books")).toBeInTheDocument();
  for (let page = 0; page < 3; page++)
    await press(screen.getByRole("button", { name: "Next books" }));
  expect(screen.getByText("61–80 of 150 books")).toBeInTheDocument();
  await press(screen.getByRole("button", { name: "Grid" }));
  expect(list).toHaveClass("reader-items--grid");
  expect(screen.getByText("1–72 of 150 books")).toBeInTheDocument();
  expect(within(list).getByText("Book 61")).toBeInTheDocument();
  await press(screen.getByRole("button", { name: "Next books" }));
  expect(screen.getByText("73–144 of 150 books")).toBeInTheDocument();
  await press(screen.getByRole("button", { name: "List" }));
  expect(screen.getByText("61–80 of 150 books")).toBeInTheDocument();
  expect(localStorage.getItem("okuu.reader.layout.v1")).toBe("list");
  localStorage.removeItem("okuu.reader.layout.v1");
});
