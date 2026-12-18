import {render, screen, waitFor, within} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {afterEach, expect, it, vi} from "vitest";
import {App} from "../../App";
import * as ipc from "../../lib/ipc";
import {batchApi} from "./batch";
import {BatchImport} from "./BatchImport";

afterEach(() => vi.restoreAllMocks());
it("converts a filtered volume once and saves reviewed credits from every member", async () => {
  const [sample] = await ipc.listLibraryItems();
  const first={...sample,id:"chapter-1",title:"Moon 1–2",source_label:"c001.cbz",authors:["Original"]};
  const second={...first,id:"chapter-2",source_label:"c002.cbz",authors:["Second"]};
  vi.spyOn(ipc,"listLibraryItems").mockResolvedValue([first,second]);
  const save=vi.spyOn(ipc,"saveItemPreferences");
  const convert=vi.spyOn(ipc,"convertQueuedItem");
  const user=userEvent.setup();
  render(<App/>);
  const list=await screen.findByRole("table");
  const rows=within(list).getAllByRole("row");
  await user.click(within(rows[2]).getByRole("button",{name:"Edit"}));
  const author=screen.getByRole("textbox",{name:/chapter authors/i});
  await user.clear(author);await user.type(author,"Reviewed Artist");
  await user.type(screen.getByRole("searchbox",{name:"Search Library"}),"c002");
  await user.click(screen.getByRole("checkbox",{name:/Select volume/}));
  await user.click(screen.getByRole("button",{name:"Convert selected volumes (1)"}));
  expect(await screen.findByText("1 converted · 0 failed")).toBeVisible();
  expect(save).not.toHaveBeenCalled();
  expect(convert).toHaveBeenCalledWith(expect.objectContaining({
    other_edits:[expect.objectContaining({item_id:"chapter-2", authors:["Reviewed Artist"]})]
  }));
  expect(convert).toHaveBeenCalledTimes(1);
});

it("asks whether a replaced archive updates its book or becomes a separate book", async () => {
  const [sample] = await ipc.listLibraryItems();
  const replaced={...sample,id:"lantern",title:"Lantern - Chapter 1",source_label:"Lantern.cbz",status:"replaced" as const,
    error_message:"Lantern.cbz now holds different pages from the book made from it."};
  const list=vi.spyOn(ipc,"listLibraryItems").mockResolvedValue([replaced]);
  const resolve=vi.spyOn(ipc,"resolveReplacedArchive").mockResolvedValue();
  const convert=vi.spyOn(ipc,"convertQueuedItem");
  const user=userEvent.setup();
  render(<App/>);
  const row=within(await screen.findByRole("table")).getAllByRole("row")[1];
  expect(within(row).getByText("Archive replaced — choose how to keep it")).toBeVisible();
  expect(within(row).queryByRole("button",{name:"Convert"})).toBeNull();
  within(row).getByRole("button",{name:"Update Lantern - Chapter 1 with the new pages"}).focus();
  await user.keyboard("{Enter}");
  expect(resolve).toHaveBeenLastCalledWith("lantern","update_book");
  await user.tab();
  expect(within(row).getByRole("button",{name:"Import Lantern.cbz as a separate book"})).toHaveFocus();
  await user.keyboard(" ");
  expect(resolve).toHaveBeenLastCalledWith("lantern","separate_book");
  expect(list.mock.calls.length).toBeGreaterThanOrEqual(3);
  expect(convert).not.toHaveBeenCalled();
});

async function libraryWithChapters(theme: string) {
  const [sample] = await ipc.listLibraryItems();
  const chapters = ["one", "two"].map(id => ({...sample, id, source_label: id+".cbz", title:"Moon", series:"Moon"}));
  vi.spyOn(ipc,"listLibraryItems").mockResolvedValue(chapters);
  const user = userEvent.setup();
  render(<App/>);
  screen.getByRole("tab", {name:"Library"}).focus();
  await user.keyboard("{End}");
  screen.getByRole("button", {name:theme}).focus();
  await user.keyboard("{Enter}");
  screen.getByRole("tab", {name:"Settings"}).focus();
  await user.keyboard("{Home}");
  const rows = within(await screen.findByRole("table")).getAllByRole("row").slice(1);
  return {user, rows};
}

for (const theme of ["Light","Dark"]) {
  it.each(["one","two","selected"])("keeps the edited series when converting via %s in "+theme, async via => {
    const convert = vi.spyOn(ipc,"convertQueuedItem");
    const {user, rows} = await libraryWithChapters(theme);
    within(rows[1]).getByRole("button",{name:"Edit"}).focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(screen.getByLabelText("Volume display title")).toHaveFocus());
    screen.getByLabelText("Series name").focus();
    await user.keyboard("{Control>}a{/Control}River");
    const direction = screen.getByLabelText("Series reading direction");
    direction.focus();
    await user.keyboard("{End}");
    if ((direction as HTMLSelectElement).value !== "ltr") await user.selectOptions(direction, "ltr");
    expect(rows[0]).toHaveTextContent(/River .* LTR/);
    if (via === "selected") {
      screen.getByRole("checkbox",{name:/Select volume/}).focus();
      await user.keyboard(" ");
      screen.getByRole("button",{name:/Convert selected volumes/}).focus();
    } else {
      within(rows[via==="one" ? 0 : 1]).getByRole("button",{name:"Convert"}).focus();
    }
    await user.keyboard("{Enter}");
    expect(convert).toHaveBeenCalledTimes(1);
    expect(convert).toHaveBeenCalledWith(expect.objectContaining({
      item_id:via==="two" ? "two" : "one", series:"River", reading_direction:"ltr", other_edits:[],
    }));
  });

  it("keeps replacement choices on the affected sibling and excludes the volume from retries in "+theme, async () => {
    const convert = vi.spyOn(ipc,"convertQueuedItem").mockRejectedValue({
      replaced_source_id:"two", message:"two.cbz has different pages.",
    });
    const {user,rows} = await libraryWithChapters(theme);
    const select = screen.getByRole("checkbox",{name:/Select volume/});
    select.focus();
    await user.keyboard(" ");
    const batch = screen.getByRole("button",{name:/Convert selected volumes/});
    batch.focus();
    await user.keyboard("{Enter}");
    expect(await screen.findByText("0 converted · 1 failed")).toBeVisible();
    expect(select).toBeDisabled();
    expect(batch).toBeDisabled();
    expect(screen.queryByRole("button",{name:/Retry failed volumes/})).toBeNull();
    expect(within(rows[0]).getByRole("button",{name:"Convert"})).toBeDisabled();
    expect(within(rows[1]).getByRole("button",{name:/Update Moon/})).toBeVisible();
    expect(within(rows[1]).getByRole("button",{name:/Import two.cbz/})).toBeVisible();
    screen.getByRole("button",{name:"Series grid"}).focus();
    await user.keyboard("{Enter}");
    screen.getByRole("button",{name:"Browse Moon"}).focus();
    await user.keyboard("{Enter}");
    screen.getByRole("button",{name:"Review replaced archive"}).focus();
    await user.keyboard("{Enter}");
    expect(screen.getByRole("button",{name:/Import two.cbz/})).toBeVisible();
    expect(convert).toHaveBeenCalledTimes(1);
  });

  it("requires explicit keyboard approval to reconnect an archive in "+theme, async () => {
    const {user} = await libraryWithChapters(theme);
    vi.spyOn(ipc,"isTauriRuntime").mockReturnValue(true);
    const moved = {path:"moved.cbz", label:"Moved", status:"reconnect" as const, pages:2, fingerprint:"hash", detail:"Moved file"};
    const choose = vi.spyOn(batchApi,"choose").mockResolvedValueOnce([]).mockResolvedValue([moved]);
    const approve = vi.spyOn(batchApi,"approve").mockResolvedValue([{path:moved.path,item_id:"two",error:null}]);
    const imported = vi.fn().mockResolvedValue(undefined);
    const controls = render(<BatchImport onImported={imported}>{null}</BatchImport>);
    const review = within(controls.container);
    review.getByRole("button",{name:/Import folder as one book/}).focus();
    await user.keyboard("{Enter}");
    expect(choose).toHaveBeenCalledWith(true,true);
    review.getByRole("button",{name:/Import multiple files/}).focus();
    await user.keyboard("{Enter}");
    expect(review.getByRole("button",{name:/Import selected/})).toBeDisabled();
    expect(approve).not.toHaveBeenCalled();
    review.getByRole("button",{name:"Reconnect"}).focus();
    await user.keyboard("{Enter}");
    expect(approve).toHaveBeenCalledWith([expect.objectContaining(moved)]);
    expect(imported).toHaveBeenCalledTimes(1);
    expect(review.queryByRole("button",{name:"Reconnect"})).toBeNull();
  });
}
