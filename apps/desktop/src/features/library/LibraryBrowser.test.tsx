import {render, screen, within} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {afterEach, expect, it, vi} from "vitest";
import {App} from "../../App";
import * as ipc from "../../lib/ipc";

afterEach(() => vi.restoreAllMocks());
it("converts a filtered volume once and saves reviewed credits from every member", async () => {
  const [sample] = await ipc.listLibraryItems();
  const first={...sample,id:"chapter-1",title:"Moon 1–2",source_label:"c001.cbz",authors:["Original"]};
  const second={...first,id:"chapter-2",source_label:"c002.cbz",authors:["Second"]};
  vi.spyOn(ipc,"listLibraryItems").mockResolvedValue([first,second]);
  const save=vi.spyOn(ipc,"saveItemPreferences").mockResolvedValue(null);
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
  expect(save).toHaveBeenCalledWith(expect.objectContaining({id:"chapter-2",author_draft:"Reviewed Artist"}),expect.anything());
  expect(convert).toHaveBeenCalledTimes(1);
});
