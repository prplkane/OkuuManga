import { invokeDesktop as invoke, isTauriRuntime } from "../../lib/ipc";

export type Source =
  | { kind: "manga_dex"; chapter: string }
  | { kind: "opds"; feed: string; entry: string }
  | { kind: "saved_catalog"; catalog: string; item: string }
  | { kind: "archive"; url: string };

export interface CatalogLink {
  id: string;
  kind: "archive" | "catalog";
  title: string;
  url: string;
}

export type CatalogProvider = "komga" | "kavita";
export interface SavedCatalog { id: string; name: string; provider: CatalogProvider; address: string }
export const catalogApi = {
  list: () => isTauriRuntime() ? invoke<SavedCatalog[]>("list_saved_catalogs") : Promise.resolve([]),
  save: (id: string | null, name: string, provider: CatalogProvider, address: string, key: string) =>
    invoke<SavedCatalog>("save_catalog", { id, name, provider, address, key }),
  remove: (id: string) => invoke<void>("remove_catalog", { id }),
  browse: (id: string, locator: string) => invoke<CatalogLink[]>("browse_saved_catalog", { id, locator }),
};

export interface Download {
  id: string;
  title: string;
  state:
    "queued" | "downloading" | "paused" | "interrupted" | "failed" | "complete";
  reason: string | null;
  retry_at: number | null;
  finished_parts: number;
  parts: number;
  saved_bytes: number;
  total_bytes: number | null;
  source_id: string | null;
  can_refresh_credits?: boolean;
  can_replace_link?: boolean;
  release_id?: string | null;
}

export interface Snapshot {
  jobs: Download[];
  worker_error: string | null;
}

export const downloads = {
  available: isTauriRuntime,
  snapshot: () => invoke<Snapshot>("download_snapshot"),
  catalog: (feed: string) =>
    invoke<CatalogLink[]>("download_catalog", { feed }),
  add: (source: Source, title?: string) =>
    invoke<Download>("enqueue_download", { source, title: title ?? null }),
  retry: (id: string) => invoke<void>("retry_download", { id }),
  replaceLink: (id: string, url: string) => invoke<void>("replace_download_link", { id, url }),
  refreshCredits: (id: string) => invoke<Download>("refresh_chapter_credits", { id }),
  onImport: async (handler: () => void) => {
    if (!isTauriRuntime()) return () => {};
    const { listen } = await import("@tauri-apps/api/event");
    return listen("download-imported", handler);
  },
};

export interface SeriesCard {
  id: string;
  title: string;
  cover_url: string | null;
  authors: string[];
  languages: string[];
}

export interface Edition {
  id: string;
  chapter: string | null;
  volume: string | null;
  title: string | null;
  edition: string;
  group_key: string;
  external: boolean;
  state: Download["state"] | null;
  on_reader: boolean;
  possible_local: boolean;
  is_new: boolean;
  preferred: boolean;
}
export interface SavedSeries { series: SeriesCard; language: string }
export interface SeriesFeed extends SavedSeries {
  saved: boolean;
  checked_at: number;
  last_reader: string | null;
  releases: Edition[];
}
export const seriesApi = {
  cover: (id: string, url:string) => invoke<string>("discover_cover", {id,url}),
  search: (query: string) => invoke<SeriesCard[]>("search_discover_series", {query}),
  feed: (id: string, language: string, refresh: boolean) => invoke<SeriesFeed>("discover_series_feed", {id, language, refresh}),
  saved: () => isTauriRuntime() ? invoke<SavedSeries[]>("saved_discover_series") : Promise.resolve([]),
  save: (id: string, language: string, saved: boolean) => invoke<SeriesFeed>("save_discover_series", {id, language, saved}),
  queueMissing: (id: string, language: string, selected: string[]) => invoke<number>("download_missing", {id, language, selected}),
};
