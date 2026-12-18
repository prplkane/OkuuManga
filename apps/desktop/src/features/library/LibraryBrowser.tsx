import {useMemo, useRef, useState, type ReactNode} from "react";
import type {QueuedImportItem} from "../../lib/ipc";
import {LibraryCover} from "./LibraryCover";

export const volumeKey = (item: QueuedImportItem) => JSON.stringify([item.series_id,item.volume_key]);

interface Props {
  items: QueuedImportItem[];
  convert: (item: QueuedImportItem) => Promise<boolean>;
  edit: (id: string) => void;
  children: (visible: QueuedImportItem[], selectVolume: (item: QueuedImportItem) => ReactNode, blocked: Set<string>) => ReactNode;
}
export function LibraryBrowser({items,convert,edit,children}: Props) {
  const [query,setQuery] = useState("");
  const [view,setView] = useState<"list"|"grid">("list");
  const [series,setSeries] = useState<string | null>(null);
  const [selected,setSelected] = useState<Set<string>>(new Set());
  const [failures,setFailures] = useState<string[]>([]);
  const [progress,setProgress] = useState("");
  const [busy,setBusy] = useState(false);
  const all = useMemo(() => {
    const volumes = new Map<string,QueuedImportItem>();
    for (const row of items) if (!volumes.has(volumeKey(row))) volumes.set(volumeKey(row),row);
    return volumes;
  }, [items]);
  const current = useRef(all);
  current.current = all;
  const needle = query.trim().toLocaleLowerCase();
  const visible = items.filter(row => [row.series,row.title,row.source_label,...row.authors].some(text => text.toLocaleLowerCase().includes(needle)));
  const visibleVolumes = new Map<string,string>();
  const visibleSeries = new Map<string,QueuedImportItem[]>();
  for (const row of visible) {
    const key = volumeKey(row);
    if (!visibleVolumes.has(key)) visibleVolumes.set(key,row.id);
    const group = visibleSeries.get(row.series_id);
    if (group) group.push(row); else visibleSeries.set(row.series_id,[row]);
  }
  for (const rows of visibleSeries.values()) rows.sort((a,b) => a.series_index-b.series_index || a.title.localeCompare(b.title, undefined, {numeric:true}));
  const replacements = new Map(items.filter(row => row.status === "replaced").map(row => [volumeKey(row), row.id]));
  const blocked = new Set(replacements.keys());
  function reviewReplacement(row: QueuedImportItem) {
    const id = replacements.get(volumeKey(row));
    if (id) {
      setQuery("");
      setView("list");
      edit(id);
    }
  }
  const selectedKeys = Array.from(selected).filter(key=>all.has(key) && !blocked.has(key));
  const retryKeys = failures.filter(key=>all.has(key) && !blocked.has(key));
  async function run(keys:string[]) {
    setBusy(true);
    const failed:string[] = [];
    let completed = 0;
    try {
      for (const key of keys) {
        const row = current.current.get(key);
        setProgress("Converting "+(completed+failed.length+1)+" of "+keys.length+(row ? " · "+row.title : ""));
        if (row && await convert(row)) completed++; else failed.push(key);
      }
      setFailures(failed);
      setProgress(completed+" converted · "+failed.length+" failed");
      setSelected(previous => new Set([...previous].filter(key => !keys.includes(key) || failed.includes(key))));
    } finally { setBusy(false); }
  }
  function selectVolume(row:QueuedImportItem) {
    const key = volumeKey(row);
    if (visibleVolumes.get(key) !== row.id) return null;
    return <input type="checkbox" aria-label={"Select volume "+row.title} disabled={busy || row.status==="converting" || blocked.has(key)} checked={selected.has(key) && !blocked.has(key)}
      onClick={e=>e.stopPropagation()} onChange={e=>{
        const checked = e.target.checked;
        setSelected(old=>{
          const next = new Set(old);
          if (checked) next.add(key); else next.delete(key);
          return next;
        });
      }}/>;
  }
  const group = series ? visibleSeries.get(series) : undefined;
  return <div className="library-browser">
    {items.length > 0 && <div className="library-filters">
      <label className="field"><span>Search Library</span><input type="search" placeholder="Title, series, author or file" value={query} onChange={e=>setQuery(e.target.value)}/></label>
      <div className="reader-layout library-view" role="group" aria-label="Library layout">{(["list","grid"] as const).map(option =>
        <button key={option} type="button" className={option==="grid"?"series-accent":undefined} aria-pressed={view===option} onClick={()=>setView(option)}>{option==="grid"?"Series grid":"List"}</button>)}</div>
      <button className="button library-convert" type="button" disabled={busy || !selectedKeys.length} onClick={()=>void run(selectedKeys)}>
        Convert selected volumes <span style={{minInlineSize: (String(all.size).length + 2)+"ch"}}>({selectedKeys.length})</span>
      </button>
    </div>}
    {(failures.length > 0 || progress) && <div className="action-row">
      {retryKeys.length>0 && <button className="button" type="button" disabled={busy} onClick={()=>void run(retryKeys)}>Retry failed volumes ({retryKeys.length})</button>}
      {progress && <span role="status" className="readout">{progress}</span>}</div>}
    {needle && visible.some(row => blocked.has(volumeKey(row))) && !visible.some(row => row.status === "replaced") &&
      <button type="button" className="button" onClick={()=>setQuery("")}>Show hidden replaced archives</button>}
    {needle && !visible.length && <p role="status">No matching books.</p>}
    <div className="library-results">{view==="list" || !items.length ? children(visible,selectVolume,blocked) : <>
      <div className="library-covers">{Array.from(visibleSeries,([id,rows])=>{
        const count = new Set(rows.map(volumeKey)).size;
        return <button key={id} type="button" className="library-cover-card" aria-pressed={id===series}
          aria-label={"Browse "+rows[0].series} onClick={()=>setSeries(id)}>
          <LibraryCover sourceId={rows[0].id} version={rows[0].source_version} alt={rows[0].series+" cover"}/><strong>{rows[0].series}</strong><span>{count} {count===1?"volume":"volumes"}</span>
        </button>;
      })}</div>
      {group && <section className="grid-volumes" aria-label={"Volumes in "+group[0].series}>
        <h3 className="section-heading">{group[0].series}</h3>
        {group.filter(row=>visibleVolumes.get(volumeKey(row))===row.id).map(row=><div key={row.id} className="action-row">
          {selectVolume(row)}<button className="button" type="button" aria-label={"Edit "+row.title} onClick={()=>edit(row.id)}>{row.title}</button>
          {blocked.has(volumeKey(row)) && <button type="button" className="button" onClick={()=>reviewReplacement(row)}>Review replaced archive</button>}
          <span className="readout">{row.status==="converted"?row.pages_label+" pages":row.status}</span>
        </div>)}
      </section>}
    </>}</div>
  </div>;
}
