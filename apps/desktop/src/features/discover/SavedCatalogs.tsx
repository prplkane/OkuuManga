import { useEffect, useRef, useState, type FormEvent } from "react";
import { catalogApi, downloads, type CatalogLink, type CatalogProvider, type Download, type SavedCatalog } from "./api";
import { CatalogEntries } from "./CatalogEntries";

const providers = { komga: "Komga", kavita: "Kavita" };
type Step = { title: string; locator: string };
type Page = { catalog: SavedCatalog; trail: Step[]; links: CatalogLink[] };

function CatalogForm({ catalog, busy, onSave, onRemove, onCancel }: {
  catalog: SavedCatalog | null; busy: boolean;
  onSave: (name: string, provider: CatalogProvider, address: string, key: string) => void;
  onRemove: () => void; onCancel: () => void;
}) {
  const [name, setName] = useState(catalog?.name ?? "");
  const [provider, setProvider] = useState<CatalogProvider>(catalog?.provider ?? "komga");
  const [address, setAddress] = useState(catalog?.address ?? "");
  const [key, setKey] = useState("");
  const [confirm, setConfirm] = useState(false);
  const nameField = useRef<HTMLInputElement>(null);
  useEffect(() => nameField.current?.focus(), []);
  function submit(event: FormEvent) {
    event.preventDefault();
    if (!busy) onSave(name.trim(), provider, address.trim(), key);
  }
  return <form className="catalog-form" onSubmit={submit} onKeyDown={event => {
    if (event.key === "Escape" && !busy) { event.preventDefault(); onCancel(); }
  }}>
    <label className="field">Catalog name
      <input ref={nameField} required maxLength={80} value={name} onChange={e => setName(e.target.value)} />
    </label>
    <label className="field">Catalog service
      <select disabled={!!catalog} value={provider} onChange={e => {
        setProvider(e.target.value as CatalogProvider); setAddress(""); setKey("");
      }}><option value="komga">Komga</option><option value="kavita">Kavita</option></select>
    </label>
    <label className="field">Server or OPDS URL
      <input required readOnly={!!catalog} type={provider === "kavita" && !catalog ? "password" : "url"}
        autoComplete="off" spellCheck={false} value={address} onChange={e => setAddress(e.target.value)}
        aria-describedby="catalog-url-help" placeholder={provider === "komga" ? "https://komga.example" : "https://kavita.example/api/opds/…"} />
      <small id="catalog-url-help">{provider === "komga" ? "Use the server address or its OPDS 1.2 URL." :
        "Paste your personal OPDS URL from Kavita, or enter the server address and Auth Key."}</small>
    </label>
    <label className="field">{provider === "komga" ? "Komga API key" : "Kavita Auth Key"}
      <input type="password" autoComplete="off" spellCheck={false} value={key} onChange={e => setKey(e.target.value)} />
      <small>{catalog ? "Leave blank to keep the saved key." : provider === "komga" ? "For servers that require a key. Saved in your system credential store." : "The key in your OPDS URL is saved in your system credential store."}</small>
    </label>
    <div className="action-row catalog-form-actions">
      <button className="button button--primary" disabled={busy || !name.trim() || !address.trim()}>Save catalog</button>
      <button className="button" type="button" disabled={busy} onClick={onCancel}>Cancel</button>
      {catalog && <button type="button" className="button" disabled={busy} onClick={() => setConfirm(!confirm)}>Remove catalog</button>}
    </div>
    {confirm && <div className="catalog-remove" role="group" aria-label="Confirm removal">
      <p>Remove {catalog?.name} and its saved key? Downloaded books stay in Library.</p>
      <button className="button" type="button" disabled={busy} onClick={onRemove}>Remove connection</button>
    </div>}
  </form>;
}

export function SavedCatalogs({ active, available, jobs, onAdded, openLibrary }: {
  active: boolean; available: boolean; jobs: Download[]; onAdded: () => void; openLibrary: (id: string) => void;
}) {
  const [catalogs, setCatalogs] = useState<SavedCatalog[]>([]);
  const [editor, setEditor] = useState<SavedCatalog | "new" | null>(null);
  const [page, setPage] = useState<Page | null>(null);
  const [working, setWorking] = useState("");
  const busy = !!working;
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [selectedJob, setSelectedJob] = useState<Download | null>(null);
  const job = selectedJob && (jobs.find(row => row.id === selectedJob.id) ?? selectedJob);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const add = useRef<HTMLButtonElement>(null);
  const request = useRef(0);
  const listRevision = useRef(0);
  useEffect(() => {
    if (!active || !available) return;
    const rev = ++listRevision.current;
    let live = true;
    void catalogApi.list().then(rows => {
      if (live && rev === listRevision.current) setCatalogs(rows);
    }).catch(err => { if (live && rev === listRevision.current) setError(String(err)); });
    return () => { live = false; };
  }, [active, available]);

  async function run<T>(status: string, work: () => Promise<T>, done: (value: T) => void) {
    const token = ++request.current;
    setWorking(status); setError(""); setNotice(""); setSelectedJob(null);
    try { const value = await work(); if (token === request.current) done(value); }
    catch (err) { if (token === request.current) setError(String(err)); }
    finally { if (token === request.current) setWorking(""); }
  }
  function edit(catalog: SavedCatalog | "new", button: HTMLButtonElement) {
    trigger.current = button;
    setPage(null); setNotice(""); setError(""); setSelectedJob(null); setEditor(catalog);
  }
  function closeEditor() {
    setEditor(null);
    requestAnimationFrame(() => (trigger.current?.isConnected ? trigger.current : add.current)?.focus());
  }
  function browse(catalog: SavedCatalog, trail: Step[]) {
    if (catalog.id !== page?.catalog.id) setPage(null);
    void run("Opening catalog…", () => catalogApi.browse(catalog.id, trail[trail.length - 1].locator),
      links => setPage({ catalog, trail, links }));
  }
  function selectEntry(link: CatalogLink) {
    if (!page) return;
    if (link.kind === "catalog") {
      browse(page.catalog, [...page.trail, { title: link.title, locator: link.url }]);
    } else {
      void run("Adding chapter…", () => downloads.add({kind: "saved_catalog", catalog: page.catalog.id, item: link.url}, link.title), job => {
        onAdded();
        setSelectedJob(job);
      });
    }
  }
  return <section className="panel panel-padded saved-catalogs" aria-labelledby="saved-catalogs-heading">
    <div className="toolbar-row">
      <h2 id="saved-catalogs-heading" className="section-heading">Saved catalogs</h2>
      {!editor && <button ref={add} className="button" disabled={!available || busy}
        onClick={e => edit("new", e.currentTarget)}>Add catalog</button>}
    </div>
    {editor ? <CatalogForm key={editor === "new" ? "new" : editor.id} catalog={editor === "new" ? null : editor} busy={busy}
      onCancel={() => { setError(""); closeEditor(); }}
      onSave={(name, provider, address, key) => void run("Saving catalog…", async () => {
        await catalogApi.save(editor === "new" ? null : editor.id, name, provider, address, key);
        ++listRevision.current; return catalogApi.list();
      }, rows => { setCatalogs(rows); closeEditor(); setNotice(name + " saved."); })}
      onRemove={() => { if (editor !== "new") void run("Removing catalog…", () => catalogApi.remove(editor.id), () => {
        ++listRevision.current; setCatalogs(rows => rows.filter(row => row.id !== editor.id));
        closeEditor(); setNotice(editor.name + " removed.");
      }); }} /> : <>
      {!catalogs.length && <p className="section-note">Save a Komga or Kavita catalog to open it by name.</p>}
      <ul className="saved-catalog-list">{catalogs.map(catalog =>
        <li key={catalog.id}>
          <button className="button" disabled={busy} aria-label={"Open " + catalog.name} aria-pressed={catalog.id === page?.catalog.id}
            onClick={() => browse(catalog, [{title:catalog.name, locator:""}])}>{catalog.name}</button>
          <span className="readout">{providers[catalog.provider]}</span>
          <button className="button" disabled={busy} aria-label={"Edit " + catalog.name}
            onClick={e => edit(catalog, e.currentTarget)}>Edit</button>
        </li>)}</ul>
    </>}
    {busy && <p role="status">{working}</p>}
    {error && <p role="alert" className="download-error">{error}</p>}
    {notice && <p role="status">{notice}</p>}
    {job && <div className="action-row catalog-job">
      <p role="status">{job.title}{job.state === "complete" ? " is in Library." : " was added to the download queue."}</p>
      {job.state === "complete" && job.source_id && <button className="button"
        onClick={() => { if (job.source_id) openLibrary(job.source_id); }}>Open in Library</button>}
    </div>}
    {page && <section className="catalog-results" aria-label={"Browsing " + page.catalog.name}>
      <div className="toolbar-row"><h3>{page.trail.map(step => step.title).join(" › ")}</h3>
        {page.trail.length > 1 && <button className="button" disabled={busy}
          onClick={() => browse(page.catalog, page.trail.slice(0,-1))}>Back</button>}</div>
      <CatalogEntries links={page.links} busy={busy} onSelect={selectEntry} />
    </section>}
  </section>;
}
