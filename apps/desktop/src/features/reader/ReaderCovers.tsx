import { useEffect, useReducer } from "react";
import pixelBook from "../../styles/pixel-book.png";
import { readers, type Catalog } from "./api";

type Covers = Map<string, string | null>;
type DeviceCovers = {
  images: Covers;
  requestsByCatalog: WeakMap<Catalog, Set<string>>;
  currentRequests?: Set<string>;
};

// Every My Reader view shares these covers. They stay on screen while a new catalog rechecks them.
const shown = new Map<string, DeviceCovers>();
const views = new Set<() => void>();

function coversFor(device: string): DeviceCovers {
  let covers = shown.get(device);
  if (!covers) {
    if (shown.size >= 3) shown.delete(shown.keys().next().value!);
    covers = { images: new Map(), requestsByCatalog: new WeakMap() };
    shown.set(device, covers);
  }
  return covers;
}

export function useReaderCovers(
  device: string,
  catalog: Catalog | null,
  ids: string[],
) {
  const [, redraw] = useReducer((version: number) => version + 1, 0);
  const selection = JSON.stringify([...new Set(ids)]);
  useEffect(() => {
    views.add(redraw);
    return () => {
      views.delete(redraw);
    };
  }, []);
  useEffect(() => {
    if (!catalog) return;
    let active = true;
    const covers = coversFor(device);
    const previous = covers.requestsByCatalog.get(catalog);
    // A view of an older catalog can still change selection after another view refreshes.
    if (previous && previous !== covers.currentRequests) return;
    const sent = previous ?? new Set<string>();
    covers.requestsByCatalog.set(catalog, sent);
    covers.currentRequests = sent;
    async function load() {
      const requested: string[] = JSON.parse(selection);
      for (let start = 0; active && start < requested.length; start += 24) {
        // Another view may have asked for some of these while this one waited.
        const batch = requested
          .slice(start, start + 24)
          .filter((id) => !sent.has(id));
        if (!batch.length) continue;
        for (const id of batch) sent.add(id);
        try {
          const found = await readers.covers(device, batch);
          // Another view can still use this batch, provided it belongs to the current catalog.
          if (covers.currentRequests !== sent) return;
          for (const id of batch) covers.images.set(id, found[id] ?? null);
          for (const view of views) view();
        } catch {
          // A disconnected reader still has a usable text catalog. A refresh retries the covers.
          for (const id of batch) sent.delete(id);
          return;
        }
      }
    }
    void load();
    return () => {
      active = false;
    };
  }, [catalog, device, selection]);
  return coversFor(device).images;
}

export function BookCover({ src }: { src?: string | null }) {
  return (
    <span
      className="reader-cover"
      data-placeholder={src ? undefined : true}
      aria-hidden="true"
    >
      <img src={src || pixelBook} alt="" decoding="async" />
    </span>
  );
}
