import { useEffect, useMemo, useRef, useState } from "react";
import { seriesApi, type Download, type Edition, type SavedSeries, type SeriesCard, type SeriesFeed } from "./api";
import pixelBook from "../../styles/pixel-book.png";

const coverRequests = new Map<string, Promise<string>>();
function Cover({series}: {series: SeriesCard}) {
  const [image,setImage]=useState<{url:string;data:string} | null>(null);
  const {id,cover_url:url}=series;
  useEffect(()=>{
    let live=true;
    if(!url) return;
    let request=coverRequests.get(url);
    if(!request) {
      request=seriesApi.cover(id,url);
      if(coverRequests.size>=48)coverRequests.delete(coverRequests.keys().next().value!);
      coverRequests.set(url,request);
    }
    void request.then(data=>{if(live)setImage({url,data});}).catch(()=>{if(coverRequests.get(url)===request)coverRequests.delete(url);});
    return ()=>{live=false;};
  },[id,url]);
  const src=image && image.url===url ? image.data : null;
  return <img className={src ? "series-cover" : "series-cover cover-placeholder"} alt={src ? series.title + " cover" : ""}
    width={56} height={76} loading="lazy" src={src || pixelBook} />;
}

const states: Record<Download["state"],string> = {
  complete: "In Library", queued: "Queued", downloading: "Downloading", failed: "Download failed", paused: "Paused", interrupted: "Interrupted",
};
function chapterLabel(e: Edition) {
  if (!e.chapter) return e.title || "Unnumbered release " + e.id.slice(0,8);
  return (e.volume ? "Vol. " + e.volume + " · " : "") + "Chapter " + e.chapter;
}
const languageNames = new Intl.DisplayNames(["en"], {type:"language"});
function languageName(value: string) {try {return languageNames.of(value) || value;} catch {return value;}}
function defaultLanguage(series: SeriesCard) {return series.languages.includes("en") ? "en" : series.languages[0] || "en";}
function missing(e: Edition) {return !e.state && !e.on_reader && !e.external;}

export function SeriesBrowser({active,available,jobs,onQueued}: {active:boolean;available:boolean;jobs:Download[];onQueued:()=>void}) {
  const [query,setQuery]=useState("");
  const [results,setResults]=useState<SeriesCard[] | null>(null);
  const [followed,setFollowed]=useState<SavedSeries[]>([]);
  const [feed,setFeed]=useState<SeriesFeed | null>(null);
  const [picks,setPicks]=useState<Record<string,string>>({});
  const [checked,setChecked]=useState<Set<string>>(new Set());
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState("");
  const [notice,setNotice]=useState("");
  const request=useRef(0);
  const currentFeed=useRef<SeriesFeed | null>(null);
  function remember(fresh:SeriesFeed) {currentFeed.current=fresh;setFeed(fresh);}
  useEffect(() => {
    if (!active || !available) return;
    let live=true;
    const version=request.current;
    void seriesApi.saved().then(s=>{if(live && version===request.current)setFollowed(s);}).catch(e=>{if(live)setError(String(e));});
    const old=currentFeed.current;
    if(old) void seriesApi.feed(old.series.id,old.language,false).then(fresh=>{
      if(live && version===request.current && currentFeed.current===old) remember(fresh);
    }).catch(e=>{if(live)setError(String(e));});
    return ()=>{live=false;};
  },[active,available]);
  useEffect(()=>()=>{++request.current;},[]);

  async function run<T>(work:()=>Promise<T>,apply:(value:T)=>void) {
    const token=++request.current;
    setBusy(true);setError("");setNotice("");
    try {const value=await work();if(request.current===token)apply(value);}
    catch(e){if(request.current===token)setError(String(e));}
    finally{if(request.current===token)setBusy(false);}
  }
  function open(series:SeriesCard,language=defaultLanguage(series),refresh=false) {
    void run(()=>seriesApi.feed(series.id,language,refresh),fresh=>{
      if(fresh.series.id!==currentFeed.current?.series.id || fresh.language!==currentFeed.current?.language) {
        setChecked(new Set());setPicks({});
      }
      remember(fresh);
      if(refresh){const n=fresh.releases.filter(e=>e.is_new).length;setNotice(n ? n+" new "+(n===1?"release":"releases") : "No new releases.");}
    });
  }
  function save() {
    if(!feed)return;
    void run(async()=>{const fresh=await seriesApi.save(feed.series.id,feed.language,!feed.saved);return {fresh,followed:await seriesApi.saved()};},
      ({fresh,followed})=>{remember(fresh);setFollowed(followed);setNotice(fresh.saved?"Series saved.":"Series removed from saved series.");});
  }
  const groups=useMemo(()=>{
    const jobsByRelease=new Map(jobs.filter(j=>j.release_id).map(j=>[j.release_id,j.state]));
    const buckets=new Map<string,Edition[]>();
    for(const edition of feed?.releases ?? []) {
      const e={...edition,state:jobsByRelease.get(edition.id) ?? edition.state};
      const list=buckets.get(e.group_key);
      if(list)list.push(e);else buckets.set(e.group_key,[e]);
    }
    return Array.from(buckets,([key,editions])=>{
      const selected=editions.find(e=>e.id===picks[key]) || editions.find(e=>e.preferred) ||
        editions.find(e=>e.state==="complete" || e.on_reader) || editions.find(e=>e.state) ||
        editions.find(e=>!e.external) || editions[0];
      return {key,editions,selected,label:chapterLabel(selected)};
    });
  },[feed,jobs,picks]);
  const selected=groups.filter(g=>checked.has(g.key) && !g.selected.external);
  const count=selected.filter(g=>missing(g.selected)).length;
  function download() {
    if(!feed)return;
    void run(async()=>{
      const added=await seriesApi.queueMissing(feed.series.id,feed.language,selected.map(g=>g.selected.id));
      onQueued();
      return {added,fresh:await seriesApi.feed(feed.series.id,feed.language,false)};
    },({added,fresh})=>{remember(fresh);setNotice(added ? "Added "+added+(added===1?" release":" releases")+" to the queue." : "0 additional downloads. Your selection is already in Library or the queue.");});
  }
  return <section className="panel panel-padded series-browser" aria-labelledby="discover-series-title">
    <h2 className="section-heading" id="discover-series-title">Find a series</h2>
    <p className="section-note">Search MangaDex, choose a language and edition, then download the chapters missing from your Library.</p>
    <form className="series-search" onSubmit={e=>{
      e.preventDefault();void run(()=>seriesApi.search(query.trim()),cards=>{
        setResults(cards);
        if(cards.length===1 && /^(https?:|[a-f0-9]{8}-)/i.test(query.trim())) open(cards[0]);
      });
    }}>
      <label className="field"><span>MangaDex title or series link</span>
        <input type="search" value={query} onChange={e=>setQuery(e.target.value)} placeholder="Search a title or paste a series link" />
      </label>
      <button type="submit" className="button button--primary" disabled={!available || busy || !query.trim()}>Search series</button>
    </form>
    {followed.length>0 && <div className="saved-series"><h3>Saved series</h3>
      {followed.map(s=><button key={s.series.id+s.language} type="button" className="button" disabled={busy}
        onClick={()=>open(s.series,s.language)}>{s.series.title} · {languageName(s.language)}</button>)}</div>}
    {results && <ul className="series-results" aria-label="Series search results">
      {results.length===0 && <li>No matching series.</li>}
      {results.map(s=><li key={s.id}><button type="button" className="series-choice" aria-label={"Open "+s.title} disabled={busy} onClick={()=>open(s)}>
        <Cover series={s}/><span><strong>{s.title}</strong><small>{s.authors.join(", ")}</small></span>
      </button></li>)}
    </ul>}
    {busy && <p role="status">Loading series…</p>}
    {error && <p role="alert" className="download-error">{error}</p>}
    {notice && <p role="status">{notice}</p>}
    {feed && <div className="series-feed" aria-label="Series chapters" role="region">
      <div className="series-summary"><Cover series={feed.series}/><div><h3>{feed.series.title}</h3><span className="item-sub">{feed.series.authors.join(", ")}</span></div></div>
      <div className="action-row">
        <label className="field"><span>Chapter language</span><select value={feed.language} disabled={busy} onChange={e=>open(feed.series,e.target.value)}>
          {Array.from(new Set([...feed.series.languages,feed.language])).map(l=><option value={l} key={l}>{languageName(l)}</option>)}
        </select></label>
        <button type="button" className="button" disabled={busy} onClick={save}>{feed.saved?"Unsave series":"Save series"}</button>
        <button type="button" className="button" disabled={busy} onClick={()=>open(feed.series,feed.language,true)}>{feed.saved?"Check for new chapters":"Refresh chapters"}</button>
      </div>
      <div className="action-row series-actions">
        <button type="button" className="button" disabled={busy || !groups.some(g=>missing(g.selected))} onClick={()=>setChecked(new Set(groups.filter(g=>missing(g.selected)).map(g=>g.key)))}>Select missing</button>
        <button type="button" className="button" disabled={busy || !checked.size} onClick={()=>setChecked(new Set())}>Clear selection</button>
        <button type="button" className="button button--primary" disabled={busy || !selected.length} onClick={download}>Download missing ({count})</button>
      </div>
      {groups.length===0 && <p>No chapters in this language.</p>}
      <ul className="release-list" aria-label="Chapters">{groups.map(({key,editions,selected:e,label})=><li key={key}>
        <label className="release-check"><input type="checkbox" aria-label={"Select "+label} checked={checked.has(key) && !e.external} disabled={busy || e.external}
          onChange={event=>{const enabled=event.target.checked;setChecked(before=>{const next=new Set(before);if(enabled)next.add(key);else next.delete(key);return next;});}}/>
          <strong>{label}</strong></label>
        {e.title && e.title!==label && <span>{e.title}</span>}
        {editions.length>1 ? <label className="field"><span>Edition</span><select aria-label={"Edition for "+label} disabled={busy} value={e.id} onChange={ev=>setPicks({...picks,[key]:ev.target.value})}>
          {editions.map(choice=><option key={choice.id} value={choice.id}>{choice.edition}{choice.external?" · Publisher only":""}</option>)}
        </select></label> : <small>{e.edition}</small>}
        <span className="item-sub">{e.external?"Publisher only":e.state?states[e.state]:e.possible_local?"Similar chapter in Library · edition unconfirmed":"Missing from Library"}
          {e.is_new && !e.state && " · New release"}{feed.last_reader && (" · "+(e.on_reader?"On ":"No recorded copy on ")+feed.last_reader)}</span>
      </li>)}</ul>
    </div>}
  </section>;
}
