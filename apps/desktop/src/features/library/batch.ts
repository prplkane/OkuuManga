import {invokeDesktop} from "../../lib/ipc";

export interface ReviewedSource {
  path: string;
  label: string;
  status: "new" | "reconnect" | "existing" | "damaged";
  pages: number | null;
  fingerprint: string | null;
  detail: string | null;
}
export interface ImportResult {path: string; item_id: string | null; error: string | null}

export const batchApi = {
  async choose(folder: boolean, asBook = false): Promise<ReviewedSource[] | null> {
    const {open} = await import("@tauri-apps/plugin-dialog");
    const selected = folder
      ? await open({directory: true, title: "Review a manga folder"})
      : await open({multiple: true, title: "Review manga files", filters: [{name: "Manga archives", extensions: ["cbz","zip","7z","cb7"]}]});
    if (!selected) return null;
    return invokeDesktop<ReviewedSource[]>("review_library_import", {
      paths: Array.isArray(selected) ? selected : [selected], folder: folder && !asBook ? selected : null,
    });
  },
  review: (path: string) => invokeDesktop<ReviewedSource[]>("review_library_import", {paths: [path]}),
  approve: (rows: ReviewedSource[]) => invokeDesktop<ImportResult[]>("import_reviewed_sources", {
    sources: rows.map(({path,fingerprint}) => ({path,fingerprint})),
  }),
};
