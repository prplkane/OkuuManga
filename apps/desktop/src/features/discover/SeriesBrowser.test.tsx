import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {afterEach, expect, it, vi} from "vitest";
import {SeriesBrowser} from "./SeriesBrowser";
import {seriesApi, type Edition, type SeriesFeed} from "./api";

afterEach(() => vi.restoreAllMocks());

it("queues just the selected translation, remembers it and clears the selection when the language changes", async () => {
  const series = {id:"manga",title:"Moon Garden",languages:["en","ja"],authors:["Comic Author"],cover_url:null};
  const edition: Edition = {id:"first",chapter:"6",volume:null,title:null,edition:"Uploaded by First",group_key:"6",
    external:false,state:null,on_reader:false,possible_local:true,is_new:false,preferred:false};
  const second: Edition = {...edition,id:"second",edition:"Uploaded by Second"};
  let acquired = false;
  const makeFeed = (language:string): SeriesFeed => ({series,language,saved:true,checked_at:1,last_reader:"Clara BW",
    releases:language==="ja" ? [{...edition,id:"japanese"}] : [edition,{...second,state:acquired?"queued":null,preferred:acquired}]});
  vi.spyOn(seriesApi,"saved").mockResolvedValue([{series,language:"en"}]);
  vi.spyOn(seriesApi,"search").mockResolvedValue([series]);
  vi.spyOn(seriesApi,"feed").mockImplementation(async (_,language) => makeFeed(language));
  const add=vi.spyOn(seriesApi,"queueMissing").mockImplementation(async () => {
    if (acquired) return 0;
    acquired=true; return 1;
  });
  const user=userEvent.setup();
  render(<SeriesBrowser available active jobs={[]} onQueued={()=>{}}/>);
  await user.type(screen.getByRole("searchbox"),"Moon Garden{Enter}");
  await user.click(await screen.findByRole("button",{name:"Open Moon Garden"}));
  const chapters=within(await screen.findByRole("region",{name:"Series chapters"}));
  expect(chapters.getByLabelText("Edition for Chapter 6")).toHaveValue("first");
  await user.selectOptions(chapters.getByLabelText("Edition for Chapter 6"),"second");
  await user.click(chapters.getByRole("checkbox",{name:"Select Chapter 6"}));
  await user.click(chapters.getByRole("button",{name:"Download missing (1)"}));
  await user.click(await chapters.findByRole("button",{name:"Download missing (0)"}));
  expect(await screen.findByText(/0 additional downloads/)).toBeVisible();
  expect(add.mock.calls).toEqual([["manga","en",["second"]],["manga","en",["second"]]]);
  await user.selectOptions(chapters.getByRole("combobox",{name:"Chapter language"}),"ja");
  expect(chapters.getByRole("checkbox",{name:"Select Chapter 6"})).not.toBeChecked();
  expect(chapters.getByRole("button",{name:"Download missing (0)"})).toBeDisabled();
});
