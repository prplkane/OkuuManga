import { invokeDesktop as invoke, isTauriRuntime } from "../../lib/ipc";

export interface ReaderInfo {
  id: string;
  kind: "kobo" | "folder";
  model: string;
  nickname?: string | null;
  firmware: string;
  profile_id: string | null;
  can_eject?: boolean;
}
export interface ReaderBook {
  id: string;
  title: string;
  author?: string | null;
  series: string | null;
  number: string | null;
  folder: string | null;
  state: string | null;
  percent: number | null;
  editable: boolean;
}
export type Draft = Pick<ReaderBook, "id" | "title" | "series" | "number">;
interface Change {
  id: string;
  old_title: string;
  old_series: string | null;
  old_number: string | null;
  title: string;
  number: string | null;
}
export interface Suggestion {
  token: string;
  series: string | null;
  reason: string;
  edits: Change[];
  evidence?: Record<string, string>;
  cover_ids?: string[];
  book_count?: number;
}
export interface Catalog {
  books: ReaderBook[];
  author_issues?: string[];
  suggestions: Suggestion[];
  progress_available: boolean;
  notice: string | null;
  page_scan?: {
    checked: number;
    unavailable: number;
    ocr_available: boolean;
  };
}

export interface CollectionDraft {
  name: string;
  identity: string | null;
  add: string[];
  remove: string[];
  author_suggestion?: boolean;
}
export type CollectionBook = Pick<ReaderBook, "id" | "title">;
export interface AuthorCollectionSuggestion {
  name: string;
  identity: string | null;
  missing: CollectionBook[];
  collected: CollectionBook[];
}
export interface Collections {
  shelves: { name: string; identity: string; members: string[] }[];
  undo: CollectionDraft | null;
  author_suggestions: AuthorCollectionSuggestion[];
}
export interface CollectionReview {
  name: string;
  creates: boolean;
  token: string;
  add: CollectionBook[];
  remove: CollectionBook[];
}
export interface AuthorReview {
  id: string;
  title: string;
  current: string;
  proposed: string | null;
  evidence: string[];
  token: string;
}
interface Saved {
  updated: number;
  backup: string | null;
}
export interface SeriesAuthorReview {
  series: string;
  name: string;
  edits: { id: string; title: string; current: string }[];
  held: { id: string; title: string; reason: string }[];
  token: string;
}

export const readers = {
  setName: (deviceId: string, name: string) =>
    invoke<string | null>("reader_set_name", { deviceId, name }),
  collections: (deviceId: string) =>
    invoke<Collections>("kobo_collections", { deviceId }),
  previewCollection: (deviceId: string, draft: CollectionDraft) =>
    invoke<CollectionReview>("kobo_collection_preview", { deviceId, draft }),
  applyCollection: (deviceId: string, draft: CollectionDraft, token: string) =>
    invoke<Saved>("kobo_collection_apply", { deviceId, draft, token }),
  reviewAuthor: (deviceId: string, id: string, replacement: string | null) =>
    invoke<AuthorReview>("reader_author_review", { deviceId, id, replacement }),
  applyAuthor: (deviceId: string, id: string, name: string, token: string) =>
    invoke<Saved>("reader_author_apply", { deviceId, id, name, token }),
  reviewSeriesAuthor: (deviceId: string, id: string, name: string, authorToken: string) =>
    invoke<SeriesAuthorReview>("reader_series_author_review", {deviceId, id, name, authorToken}),
  applySeriesAuthor: (deviceId: string, id: string, name: string, authorToken: string, token: string) =>
    invoke<Saved>("reader_series_author_apply", {deviceId, id, name, authorToken, token}),
  eject: (deviceId: string) => invoke<void>("reader_eject", { deviceId }),
  devices: () =>
    isTauriRuntime()
      ? invoke<ReaderInfo[]>("reader_devices")
      : Promise.resolve([]),
  choose: () => invoke<ReaderInfo | null>("reader_choose_folder"),
  catalog: (deviceId: string) =>
    isTauriRuntime()
      ? invoke<Catalog>("reader_catalog", { deviceId })
      : Promise.resolve<Catalog>({
          books: [],
          suggestions: [],
          progress_available: false,
          notice: null,
        }),
  preview: (deviceId: string, draft: Draft) =>
    invoke<Suggestion>("reader_preview_edit", { deviceId, draft }),
  checkPages: (deviceId: string) =>
    invoke<Catalog>("reader_check_pages", { deviceId }),
  covers: (deviceId: string, ids: string[]) =>
    isTauriRuntime()
      ? invoke<Record<string, string>>("reader_covers", { deviceId, ids })
      : Promise.resolve<Record<string, string>>({}),
  apply: (deviceId: string, token: string, draft: Draft | null) =>
    invoke<{ updated: number; backup: string | null }>("reader_apply", {
      deviceId,
      token,
      draft,
    }),
  copy: (deviceId: string) =>
    invoke<boolean | null>("reader_copy_file", { deviceId }),
};
