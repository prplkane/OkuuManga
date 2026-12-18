import {useState, type ReactNode} from "react";
import {isTauriRuntime} from "../../lib/ipc";
import {batchApi, type ReviewedSource} from "./batch";

interface Row extends ReviewedSource {selected: boolean; imported?: boolean}
const initialRow = (row: ReviewedSource): Row => ({...row, selected: row.status === "new"});

export function BatchImport({onImported, children}: {onImported: () => Promise<void>; children: ReactNode}) {
  const [rows,setRows] = useState<Row[] | null>(null);
  const [busy,setBusy] = useState(false);
  const [error,setError] = useState("");
  const chosen = rows?.filter(row => row.selected && row.status === "new" && !row.imported) ?? [];

  async function run(task: () => Promise<void>) {
    setBusy(true);
    setError("");
    try { await task(); } catch (err) { setError(String(err)); } finally { setBusy(false); }
  }
  function choose(folder: boolean, asBook = false) {
    void run(async () => {
      const found = await batchApi.choose(folder, asBook);
      if (found) setRows(found.map(initialRow));
    });
  }
  function retry(row: Row) {
    void run(async () => {
      const [fresh] = await batchApi.review(row.path);
      if (fresh) setRows(current => current?.map(old => old.path === row.path ? initialRow(fresh) : old) ?? null);
    });
  }
  function approve(approved: Row[]) {
    void run(async () => {
      const outcomes = new Map((await batchApi.approve(approved)).map(result => [result.path,result]));
      setRows(current => current?.map(old => {
        const result = outcomes.get(old.path);
        if (!result) return old;
        return result.item_id
          ? {...old, imported: true, selected: false}
          : {...old, status: "damaged", selected: false, detail: result.error};
      }) ?? null);
      await onImported();
    });
  }
  return <div className="batch-controls">
    <div className="action-row library-import-actions" role="group" aria-label="Import books">
      {children}
      <button type="button" className="button" disabled={busy || !isTauriRuntime()} onClick={() => choose(false)}>Import multiple files…</button>
      <button type="button" className="button" disabled={busy || !isTauriRuntime()} onClick={() => choose(true)}>Import folder…</button>
      <button type="button" className="button" disabled={busy || !isTauriRuntime()} onClick={() => choose(true, true)}>Import folder as one book…</button>
    </div>
    {error && <p role="alert">{error}</p>}
    {busy && <p role="status">Checking sources…</p>}
    {rows && <section aria-label="Batch import review" className="import-review">
      <div className="panel-header"><h3 className="section-heading">Import review</h3>
        <button type="button" className="button" disabled={busy} onClick={() => setRows(null)}>Close review</button></div>
      <p role="status" className="readout">{rows.filter(r=>r.status==="new"&&!r.imported).length} new · {rows.filter(r=>r.status==="existing").length} existing · {rows.filter(r=>r.status==="damaged" || (r.status==="reconnect" && !r.imported)).length} need attention · {rows.filter(r=>r.imported).length} imported</p>
      {rows.length === 0 && <p>No supported books in this folder.</p>}
      <ul className="batch-review-list">{rows.map(row => <li key={row.path}>
        <label><input type="checkbox" checked={row.selected} disabled={busy || row.imported || row.status!=="new"}
          onChange={e=>{
            const selected = e.target.checked;
            setRows(current=>current?.map(r=>r.path===row.path ? {...r, selected} : r) ?? null);
          }}/>
          <span>{row.label}</span></label>
        <span className="item-sub">{row.imported ? "Imported" : row.detail ?? "New"}{row.pages !== null && " · "+row.pages+(row.pages===1?" page":" pages")}</span>
        {row.status==="reconnect" && !row.imported && <button type="button" className="button" disabled={busy} onClick={()=>approve([row])}>Reconnect</button>}
        {row.status==="damaged" && <button type="button" className="button" disabled={busy} onClick={()=>retry(row)}>Review again</button>}
      </li>)}</ul>
      <button type="button" className="button button--primary" disabled={busy || !chosen.length} onClick={() => approve(chosen)}>Import selected ({chosen.length})</button>
    </section>}
  </div>;
}
