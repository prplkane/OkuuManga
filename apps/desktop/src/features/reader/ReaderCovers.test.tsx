import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { readers, type Catalog } from "./api";
import { useReaderCovers } from "./ReaderCovers";

afterEach(() => vi.restoreAllMocks());
const catalog = (): Catalog => ({
  books: [],
  suggestions: [],
  progress_available: false,
  notice: null,
});

it("asks once for two views and keeps a cover on screen while a new catalog rechecks it", async () => {
  const fetchCovers = vi
    .spyOn(readers, "covers")
    .mockResolvedValue({ a: "data:first" });
  const loaded = catalog();
  const list = renderHook(
    ({ current }) => useReaderCovers("store-test", current, ["a", "b"]),
    { initialProps: { current: loaded } },
  );
  let draws = 0;
  const shelf = renderHook(() => {
    draws++;
    return useReaderCovers("store-test", loaded, ["b", "a"]);
  });
  await waitFor(() => expect(shelf.result.current.get("a")).toBe("data:first"));
  expect(list.result.current.get("b")).toBeNull();
  expect(fetchCovers).toHaveBeenCalledTimes(1);
  expect(fetchCovers).toHaveBeenCalledWith("store-test", ["a", "b"]);

  let finish!: (covers: Record<string, string>) => void;
  fetchCovers.mockReturnValue(new Promise((resolve) => (finish = resolve)));
  list.rerender({ current: catalog() });
  await waitFor(() => expect(fetchCovers).toHaveBeenCalledTimes(2));
  expect(list.result.current.get("a")).toBe("data:first");
  const before = draws;
  await act(async () => finish({ a: "data:second" }));
  expect(shelf.result.current.get("a")).toBe("data:second");
  expect(draws).toBeGreaterThan(before);
});

it("asks again for covers that a disconnected reader could not return", async () => {
  const fetchCovers = vi
    .spyOn(readers, "covers")
    .mockRejectedValueOnce("The selected reader disconnected.")
    .mockResolvedValue({ a: "data:back" });
  const loaded = catalog();
  const view = renderHook(
    ({ ids }) => useReaderCovers("retry-test", loaded, ids),
    { initialProps: { ids: ["a"] } },
  );
  await waitFor(() => expect(fetchCovers).toHaveBeenCalledTimes(1));
  expect(view.result.current.get("a")).toBeUndefined();
  view.rerender({ ids: ["a", "b"] });
  await waitFor(() => expect(view.result.current.get("a")).toBe("data:back"));
  expect(fetchCovers).toHaveBeenLastCalledWith("retry-test", ["a", "b"]);
});

it("keeps the refreshed covers when an earlier catalog's request finishes last", async () => {
  let finishEarlier!: (covers: Record<string, string>) => void;
  const fetchCovers = vi.spyOn(readers, "covers")
    .mockImplementationOnce(() => new Promise((resolve) => (finishEarlier = resolve)))
    .mockResolvedValue({ a: "data:new", b: "data:restored" });
  const earlier = catalog();
  const view = renderHook(
    ({ snapshot }) => useReaderCovers("refresh-test", snapshot, ["a", "b"]),
    { initialProps: { snapshot: earlier } },
  );
  const olderView = renderHook(
    ({ ids }) => useReaderCovers("refresh-test", earlier, ids),
    { initialProps: { ids: ["a"] } },
  );
  await waitFor(() => expect(fetchCovers).toHaveBeenCalledTimes(1));
  view.rerender({ snapshot: catalog() });
  await waitFor(() => expect(view.result.current.get("b")).toBe("data:restored"));

  olderView.rerender({ ids: ["a", "c"] });
  await act(async () => finishEarlier({ a: "data:old" }));
  expect(view.result.current.get("a")).toBe("data:new");
  expect(view.result.current.get("b")).toBe("data:restored");
  expect(fetchCovers).toHaveBeenCalledTimes(2);
});

it("finishes a shared cover request when the first view unmounts", async () => {
  let finish!: (covers: Record<string, string>) => void;
  const fetchCovers = vi.spyOn(readers, "covers")
    .mockImplementation(() => new Promise((resolve) => (finish = resolve)));
  const snapshot = catalog();
  const first = renderHook(() => useReaderCovers("shared-test", snapshot, ["a"]));
  const second = renderHook(() => useReaderCovers("shared-test", snapshot, ["a"]));
  first.unmount();

  await act(async () => finish({ a: "data:cover" }));
  expect(second.result.current.get("a")).toBe("data:cover");
  expect(fetchCovers).toHaveBeenCalledTimes(1);
});
