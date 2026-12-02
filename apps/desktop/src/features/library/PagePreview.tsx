import {useEffect, useState} from "react";
import {ArtworkSettings} from "../settings/ArtworkSettings";
import {previewApi, type ConversionSettings, type QueuedImportItem, type PageComparison} from "../../lib/ipc";

interface Props {
  item: QueuedImportItem;
  settings: ConversionSettings;
  onChange: (settings: ConversionSettings) => void;
}
interface Result {key: string; page?: PageComparison; error?: string}

export function PagePreview({item,settings,onChange}: Props) {
  const [open,setOpen] = useState(false);
  const [index,setIndex] = useState(0);
  const [position,setPosition] = useState({group:"",part:0});
  const [result,setResult] = useState<Result | null>(null);
  const [counts,setCounts] = useState({group:"",sources:0,outputs:0});
  const group = JSON.stringify([item.id,item.source_version,index,settings,item.reading_direction]);
  const part = position.group === group ? position.part : 0;
  const key = group + "/" + part;
  const visible = open && result?.key === key ? result : null;
  const page = visible?.page;
  const outputs = counts.group === group ? counts.outputs : 0;
  useEffect(() => {
    if (!open) return;
    let live = true;
    const timer = setTimeout(() => {
      void previewApi.page(item.id,index,part,settings,item.reading_direction).then(page => {
        if (live) {
          setResult({key,page});
          setCounts({group,sources:page.source_pages,outputs:page.output_parts});
        }
      }).catch(error => { if (live) setResult({key,error:String(error)}); });
    }, 60);
    return () => { live = false; clearTimeout(timer); };
  }, [open,key,group,item.id,item.reading_direction,index,part,settings]);
  return <section className="panel panel-padded conversion-preview" aria-labelledby="page-preview-title">
    <div className="panel-header"><div><h2 className="section-heading" id="page-preview-title">Page preview</h2>
      <p className="item-sub">{item.source_label}</p></div>
      <button type="button" className="button" aria-expanded={open} disabled={!previewApi.available()} onClick={() => setOpen(!open)}>
        {open ? "Close preview" : "Preview conversion"}</button></div>
    {open && <>
      <ArtworkSettings settings={settings} onChange={onChange}/>
      {visible?.error && <p role="alert">{visible.error}</p>}
      {!visible && <p role="status">Rendering page…</p>}
      <div className="page-comparison">
        <figure><figcaption><strong>Source</strong>{page && <span>{page.source_name} · {page.source_width} × {page.source_height}</span>}</figcaption>
          {page && <img src={page.source_image} alt={"Source page "+(index+1)} />}
          <div className="page-navigation"><button type="button" className="button" disabled={index===0} onClick={()=>setIndex(index-1)} aria-label="Previous source page">←</button>
            <span className="readout">{counts.sources>0 && "Page "+(index+1)+" of "+counts.sources}</span>
            <button type="button" className="button" disabled={index+1>=counts.sources} onClick={()=>setIndex(index+1)} aria-label="Next source page">→</button></div>
        </figure>
        <figure><figcaption><strong>{page?.profile_name || "Reader output"}</strong>{page && <span>{page.output_width} × {page.output_height}</span>}</figcaption>
          {page && <img src={page.output_image} alt={"Reader output page "+(part+1)} />}
          <div className="page-navigation"><button type="button" className="button" disabled={part===0} onClick={()=>setPosition({group,part:part-1})} aria-label="Previous output page">←</button>
            <span className="readout">{outputs>0 && "Output "+(part+1)+" of "+outputs}</span>
            <button type="button" className="button" disabled={part+1>=outputs} onClick={()=>setPosition({group,part:part+1})} aria-label="Next output page">→</button></div>
        </figure>
      </div>
    </>}
  </section>;
}
