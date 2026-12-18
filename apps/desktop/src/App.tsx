import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import pixelBookUrl from "./styles/pixel-book.png";
import { ReaderPanel } from "./features/reader/ReaderPanel";
import { BatchImport } from "./features/library/BatchImport";
import { LibraryBrowser, volumeKey } from "./features/library/LibraryBrowser";
import { PagePreview } from "./features/library/PagePreview";
import { SettingsPanel } from "./features/settings/SettingsPanel";
import { WorkspaceTabs } from "./WorkspaceTabs";
import { downloads } from "./features/discover/api";
import {
  type ConversionSettings,
  type MetadataCandidateDto,
  ONLINE_LOOKUP_NOTICE,
  type QueuedImportItem,
  type ReadingDirection,
  chapterEdits, convertQueuedItem,
  isTauriRuntime, openLibraryOutput, readConversionSettings, storeConversionSettings,
  confirmSeriesMatch,
  listLibraryItems,
  saveItemPreferences,
  lookupSeriesMetadataOnline,
  pickAndRegisterArchive,
  type ReplacedArchiveChoice,
  resolveReplacedArchive,
} from "./lib/ipc";

function mergeLibraryRows(
  current: QueuedImportItem[], incoming: QueuedImportItem[], saved?: QueuedImportItem, complete = false, siblings: QueuedImportItem[] = [],
) {
  const fresh = new Map(incoming.map((row) => [row.id, row]));
  const rows: QueuedImportItem[] = [];
  for (const previous of current) {
    const next = fresh.get(previous.id);
    if (!next) {
      if (!complete || !isTauriRuntime()) rows.push(previous);
      continue;
    }
    fresh.delete(previous.id);
    const submitted = previous.id === saved?.id ? saved : siblings.find(row => row.id === previous.id);
    let draft = submitted && previous.draft === submitted.draft ? undefined : previous.draft;
    // Shared fields are displayed on every chapter. Clear just the fields the server saved.
    if (draft && saved?.series_id === next.series_id && (draft.series === next.series || draft.reading_direction === next.reading_direction)) {
      const rest = {...draft};
      if (rest.series === next.series) delete rest.series;
      if (rest.reading_direction === next.reading_direction) delete rest.reading_direction;
      draft = Object.keys(rest).length ? rest : undefined;
    }
    const row = { ...next, ...draft, draft };
    if (previous.status === "converting" && previous.id !== saved?.id) row.status = "converting";
    if (!("output_path" in next) && previous.status === "converted" && previous.title === row.title) {
      Object.assign(row, {status: previous.status, pages_label: previous.pages_label, output_summary: previous.output_summary});
    }
    if (draft && row.status === "converted") {
      row.status = "imported";
      row.pages_label = "—";
      row.output_path = null;
    }
    rows.push(row);
  }
  return [...rows, ...fresh.values()];
}

function MetadataLookup({
  item,
  onConfirm,
}: {
  item: QueuedImportItem;
  onConfirm: (
    item: QueuedImportItem,
    candidate: MetadataCandidateDto,
  ) => Promise<void>;
}) {
  const [pendingMatches, setPendingMatches] = useState<MetadataCandidateDto[]>(
    [],
  );
  const [lookupBusy, setLookupBusy] = useState(false);
  const [error, setError] = useState("");

  async function handleLookupMetadata() {
    setLookupBusy(true);
    setPendingMatches([]);
    setError("");
    try {
      const proposal = await lookupSeriesMetadataOnline(item.series);
      if (proposal.kind === "high_confidence")
        setPendingMatches([proposal.data]);
      if (proposal.kind === "needs_confirmation")
        setPendingMatches(proposal.data);
    } catch (err) {
      setError(String(err));
    } finally {
      setLookupBusy(false);
    }
  }

  async function confirm(candidate: MetadataCandidateDto) {
    setLookupBusy(true);
    setError("");
    try {
      await onConfirm(item, candidate);
      setPendingMatches([]);
    } catch (err) {
      setError(String(err));
    } finally {
      setLookupBusy(false);
    }
  }

  return (
    <div className="device-card-meta">
      <p className="section-note" style={{ marginBottom: 0 }}>
        {ONLINE_LOOKUP_NOTICE}
      </p>
      <div className="action-row">
        <button
          type="button"
          className="button"
          disabled={lookupBusy}
          onClick={() => void handleLookupMetadata()}
        >
          {lookupBusy ? "Searching…" : "Lookup AniList / MangaDex"}
        </button>
      </div>

      {error && <p role="alert">{error}</p>}
      {pendingMatches.map((cand) => (
        <div
          key={`${cand.provider}-${cand.external_id}`}
          className="panel panel-padded"
        >
          <span className="item-title">{cand.display_title}</span>
          <span className="item-sub">
            {cand.provider.toUpperCase()} ·{" "}
            {Math.round(cand.confidence_score * 100)}% match ·{" "}
            {cand.suggested_direction.toUpperCase()}
            {cand.authors.length > 0 ? ` · ${cand.authors.join(", ")}` : ""}
          </span>
          <div className="action-row" style={{ marginTop: "var(--space-2)" }}>
            <button
              type="button"
              className="button button--primary"
              disabled={lookupBusy}
              onClick={() => void confirm(cand)}
            >
              Confirm &amp; apply match
            </button>
          </div>
        </div>
      ))}
    </div>
  );
}
export function App() {
  const [conversion, setConversion] = useState(readConversionSettings);
  const activeSettings = useRef(conversion);
  const reads = useRef(0);
  const [outputNotice, setOutputNotice] = useState("");
  const [items, setItems] = useState<QueuedImportItem[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [libraryError, setLibraryError] = useState("");
  const [saving, setSaving] = useState(false);
  const [savedItemId, setSavedItemId] = useState<string | null>(null);
  const titleField = useRef<HTMLInputElement>(null);
  function editBook(id: string) {
    setSelectedId(id);
    requestAnimationFrame(() => titleField.current?.focus());
  }

  const readLibrary = useCallback(async () => {
    const request = ++reads.current;
    try {
      const rows = await listLibraryItems(activeSettings.current);
      if (request === reads.current) {
        setItems((current) => mergeLibraryRows(current, rows, undefined, true));
        setLoading(false);
      }
    } catch (err) {
      if (request === reads.current) { setLibraryError(String(err)); setLoading(false); }
    }
  }, []);

  useEffect(() => {
    let live = true;
    let stop: (() => void) | undefined;
    void (async () => {
      try {
        stop = await downloads.onImport(() => { if (live) void readLibrary(); });
        if (!live) { stop(); return; }
      } catch (err) { if (live) setLibraryError(String(err)); }
      if (live) await readLibrary();
    })();
    return () => { live = false; ++reads.current; stop?.(); };
  }, [readLibrary]);

  function changeSettings(settings: ConversionSettings) {
    activeSettings.current = settings;
    storeConversionSettings(settings);
    setConversion(settings);
    setOutputNotice("");
    setItems((current) => current.map((row) => row.status === "converted"
      ? {...row, status: "imported", pages_label: "—", output_path: null, output_summary: undefined} : row));
    void readLibrary();
  }

  const selectedItem = useMemo(
    () => items.find((it) => it.id === selectedId) ?? items[0] ?? null,
    [items, selectedId],
  );

  function showLibrary(sourceId?: string) {
    if (sourceId) setSelectedId(sourceId);
    // Also pick up imports made by a CLI worker while Discover was open.
    void readLibrary();
  }

  async function handleImportArchive() {
    try {
      setLibraryError("");
      const added = await pickAndRegisterArchive(activeSettings.current);
      if (!added) return;
      setItems((prev) => [added, ...prev.filter((row) => row.id !== added.id)]);
      setSelectedId(added.id);
      setSavedItemId(null);
      await readLibrary();
    } catch (err) {
      setLibraryError(String(err));
    }
  }

  function updateSelectedField(
    patch: Partial<
      Pick<
        QueuedImportItem,
        | "title"
        | "author_draft"
        | "series"
        | "series_index"
        | "reading_direction"
        | "user_locked"
        | "uncertain_note"
      >
    >,
  ) {
    if (!selectedItem) return;
    setSavedItemId(null);
    setItems((prev) =>
      prev.map((it) => {
        const shared = patch.series !== undefined || patch.reading_direction !== undefined;
        if (it.id !== selectedItem.id && !(shared && it.series_id === selectedItem.series_id)) return it;
        const draft = {...it.draft, ...patch, ...(patch.title !== undefined && {title_edited: true})};
        const output = it.status === "converted"
          ? {status: "imported" as const, pages_label: "—", output_path: null, output_summary: undefined}
          : {};
        return {...it, ...draft, ...output, draft};
      }),
    );
  }

  async function applyConfirmedCandidate(
    item: QueuedImportItem,
    candidate: MetadataCandidateDto,
  ) {
    const settings = activeSettings.current;
    const saved = await confirmSeriesMatch(item, candidate, settings);
    if (settings !== activeSettings.current) { await readLibrary(); return; }
    ++reads.current;
    setItems((current) => {
      if (saved) return mergeLibraryRows(current, saved);
      return current.map((row) =>
        row.series_id === item.series_id
          ? {
              ...row,
              series: candidate.display_title,
              authors: candidate.authors,
              title: `${candidate.display_title} - Vol. ${String(row.series_index).padStart(2, "0")}`,
              reading_direction: candidate.suggested_direction,
              user_locked: row.id === item.id || row.user_locked,
              uncertain_note: null,
            }
          : row,
      );
    });
  }

  async function saveSelected(item: QueuedImportItem) {
    setSaving(true);
    setLibraryError("");
    try {
      const settings = activeSettings.current;
      const saved = await saveItemPreferences(item, settings);
      if (settings !== activeSettings.current) { await readLibrary(); return; }
      ++reads.current;
      setItems((current) => saved
        ? mergeLibraryRows(current, saved, item)
        : current.map((row) => row.id === item.id && row.draft === item.draft
          ? {...row, draft: undefined} : row));
      setSavedItemId(item.id);
    } catch (err) {
      setLibraryError(String(err));
    } finally {
      setSaving(false);
    }
  }
  async function resolveReplaced(item: QueuedImportItem, choice: ReplacedArchiveChoice) {
    setLibraryError("");
    try {
      await resolveReplacedArchive(item.id, choice);
    } catch (err) {
      setLibraryError(String(err));
    }
    await readLibrary();
  }

  async function convertSelectedVolume(item: QueuedImportItem): Promise<boolean> {
    // Keep the settings selected when the batch began, including for a later queued volume.
    const settings = conversion;
    const chapters = items.filter(row => row.series_id === item.series_id && row.volume_key === item.volume_key);
    if (chapters.some(row => row.status === "replaced")) return false;
    const siblings = chapters.filter(row => row.id !== item.id && row.draft &&
      Object.keys(row.draft).some(field => field !== "series" && field !== "reading_direction"));
    setOutputNotice("");
    setItems((prev) =>
      prev.map((it) =>
        it.id === item.id
          ? { ...it, status: "converting", error_message: undefined }
          : it,
      ),
    );

    try {
      const report = await convertQueuedItem({
        ...chapterEdits(item),
        other_edits: siblings.map(chapterEdits),
        ...settings,
      });

      if (activeSettings.current !== settings) {
        setItems((old) => old.map((row) => row.id === item.id ? {...row, status:"imported"} : row));
        await readLibrary();
        return true;
      }
      ++reads.current;
      const mib = (report.output_bytes / (1024 * 1024)).toFixed(1);
      const members = new Set(report.member_ids ?? [item.id]);
      setItems((prev) =>
        mergeLibraryRows(prev, report.library_items ?? [], item, false, siblings).map((it) =>
          members.has(it.id) && (!it.draft || it.draft === item.draft)
            ? {
                ...it,
                status: "converted",
                pages_label: String(report.output_pages),
                output_path: report.output_path,
                output_summary: `${report.output_path} (${mib} MiB · ${report.elapsed_ms} ms)`,
              }
            : members.has(it.id) && it.status === "converting"
              ? {...it, status: "imported", pages_label: "—", output_path: null}
              : it,
        ),
      );
      return true;
    } catch (err) {
      if (err && typeof err === "object" && "replaced_source_id" in err && "message" in err) {
        setItems(prev => prev.map(row => {
          if (row.id === err.replaced_source_id) return {...row, status: "replaced", error_message: String(err.message), output_path: null};
          return row.id === item.id ? {...row, status: "imported"} : row;
        }));
        setSelectedId(String(err.replaced_source_id));
        return false;
      }
      const message = err instanceof Error ? err.message : String(err);
      setItems((prev) =>
        prev.map((it) =>
          it.id === item.id
            ? { ...it, status: "error", error_message: message }
            : it,
        ),
      );
      return false;
    }
  }

  return (
    <>
      <header className="app-header">
        <div className="brand-group">
          <img
            className="app-mark"
            src={pixelBookUrl}
            width={16}
            height={16}
            alt=""
          />
          <span>OkuuManga</span>
          <span className="brand-subtitle">
            Library, Volume Packer &amp; KEPUB Engine
          </span>
        </div>
      </header>

      <WorkspaceTabs
        onLibrary={showLibrary}
        reader={<ReaderPanel {...conversion} />}
        settings={<SettingsPanel settings={conversion} onChange={changeSettings} />}
      >
        <h1 className="workspace-heading">Library</h1>
        {outputNotice && <p role="status" className="section-note">{outputNotice}</p>}
        <div className={items.length ? "library-layout" : "library-layout library-empty"}>
          <div className="library-main">
          <section className="panel panel-padded" aria-labelledby="heading-queue">
            <div className="library-heading">
              <h2 id="heading-queue" className="section-heading">
                Books on this computer
              </h2>
              {items.length > 0 && <span className="item-sub">{items.length} {items.length === 1 ? "source file" : "source files"}</span>}
            </div>
            <BatchImport onImported={readLibrary}>
                <button
                  type="button"
                  className="button button--primary"
                  disabled={loading}
                  onClick={() => void handleImportArchive()}
                >
                  Import CBZ / ZIP / 7z…
                </button>
            </BatchImport>
            <p className="library-workflow-note">Convert a volume to create a reader-ready book. Send it from My Reader.</p>

            {libraryError && <p role="alert">{libraryError}</p>}
            <LibraryBrowser items={items} edit={editBook} convert={convertSelectedVolume}>{(visible, selectVolume, blockedVolumes) =>
            <table className="queue-table">
              <thead>
                <tr>
                  <th scope="col">Series and volume</th>
                  <th scope="col" className="num-col">
                    Pages
                  </th>
                  <th scope="col">Status</th>
                  <th scope="col">Action</th>
                </tr>
              </thead>
              <tbody>
                {items.length === 0 && (
                  <tr>
                    <td colSpan={4}>
                      {loading
                        ? "Loading library…"
                        : "Import a manga archive to start your library."}
                    </td>
                  </tr>
                )}
                {visible.map((item) => {
                  const isSelected = item.id === selectedItem?.id;
                  const statusTone =
                    item.status === "error"
                      ? "danger"
                      : item.status === "converting" || item.status === "replaced" || item.uncertain_note
                        ? "warning"
                        : "success";

                  const statusLabel =
                    item.status === "converting"
                      ? "Converting…"
                      : item.status === "converted"
                        ? "Converted — ready for Kobo"
                        : item.status === "error"
                          ? "Failed"
                          : item.status === "replaced"
                            ? "Archive replaced — choose how to keep it"
                          : item.uncertain_note
                            ? item.uncertain_note
                            : item.user_locked
                              ? "Imported · Locked"
                              : "Imported";

                  return (
                    <tr
                      key={item.id}
                      className={isSelected ? "queue-row-selected" : undefined}
                      onClick={() => setSelectedId(item.id)}
                    >
                      <td>
                        <div className="volume-selection"><span>{selectVolume(item)}</span><div><span className="item-title">{item.title}</span>
                        <span className="item-sub">
                          {item.source_label} · {item.series} · Vol.{" "}
                          {item.series_index} ·{" "}
                          {item.reading_direction.toUpperCase()}
                          {item.scan_group ? ` · [${item.scan_group}]` : ""}
                          {item.output_summary ? ` — ${item.output_summary}` : ""}
                          {item.error_message ? ` — ${item.error_message}` : ""}
                        </span></div></div>
                      </td>
                      <td className="num-col readout">{item.pages_label}</td>
                      <td>
                        <span className="status" data-tone={statusTone}>
                          {statusLabel}
                        </span>
                      </td>
                      <td>
                        <div
                          className="action-row library-row-actions"
                        >
                          <button
                            type="button"
                            className="button"
                            aria-controls="library-book-details"
                            onClick={(e) => {
                              e.stopPropagation();
                              editBook(item.id);
                            }}
                          >
                            Edit
                          </button>
                          {item.status === "replaced" ? <>
                            <button type="button" className="button button--primary"
                              aria-label={"Update "+item.title+" with the new pages"}
                              onClick={(e) => { e.stopPropagation(); void resolveReplaced(item, "update_book"); }}>
                              Update this book
                            </button>
                            <button type="button" className="button"
                              aria-label={"Import "+item.source_label+" as a separate book"}
                              onClick={(e) => { e.stopPropagation(); void resolveReplaced(item, "separate_book"); }}>
                              Import as separate book
                            </button>
                          </> : <button
                            type="button"
                            className="button button--primary"
                            disabled={item.status === "converting" || blockedVolumes.has(volumeKey(item))}
                            onClick={(e) => {
                              e.stopPropagation();
                              void convertSelectedVolume(item);
                            }}
                          >
                            Convert
                          </button>}
                          {item.status === "converted" && item.output_path && isTauriRuntime() && (
                            <button type="button" className="button" onClick={(e) => {
                              e.stopPropagation();
                              void openLibraryOutput(item.id, activeSettings.current).then(setOutputNotice)
                                .catch((err) => {setLibraryError(String(err)); void readLibrary();});
                            }}>Open book</button>
                          )}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>}
            </LibraryBrowser>
          </section>
          {selectedItem && <PagePreview key={JSON.stringify([selectedItem.id,selectedItem.source_version])} item={selectedItem} settings={conversion} onChange={changeSettings} />}
          </div>

          {selectedItem && <section
            id="library-book-details" className="panel panel-padded library-details"
            aria-labelledby="heading-metadata"
          >
            <h2 id="heading-metadata" className="section-heading">
              Book details
            </h2>
                <p className="library-edit-source">{selectedItem.source_label}</p>
                <div className="form-grid">
                  <label className="field field-full">
                    <span>Volume display title</span>
                    <input
                      ref={titleField}
                      type="text"
                      value={selectedItem.title}
                      onChange={(e) =>
                        updateSelectedField({ title: e.target.value })
                      }
                    />
                  </label>

                  <label className="field">
                    <span>Series name</span>
                    <input
                      type="text"
                      value={selectedItem.series}
                      onChange={(e) =>
                        updateSelectedField({ series: e.target.value })
                      }
                    />
                  </label>

                  <label className="field">
                    <span>Volume #</span>
                    <input
                      type="number"
                      step="0.5"
                      min="0"
                      value={selectedItem.series_index}
                      onChange={(e) =>
                        updateSelectedField({
                          series_index:
                            e.target.value === "" ? 1 : e.target.valueAsNumber,
                        })
                      }
                    />
                  </label>

                  <label className="field field-full">
                    <span>Chapter authors (one per line)</span>
                    <textarea
                      rows={2}
                      value={selectedItem.author_draft ?? selectedItem.authors.join("\n")}
                      onChange={(e) => updateSelectedField({ author_draft: e.target.value })}
                    />
                  </label>

                  <label className="field field-full">
                    <span>Series reading direction</span>
                    <select
                      value={selectedItem.reading_direction}
                      onChange={(e) =>
                        updateSelectedField({
                          reading_direction: e.target.value as ReadingDirection,
                        })
                      }
                    >
                      <option value="rtl">Right-to-Left (Manga)</option>
                      <option value="ltr">
                        Left-to-Right (Manhwa / Comics)
                      </option>
                    </select>
                  </label>
                </div>

                <div className="toggle-list">
                  <label>
                    <input
                      type="checkbox"
                      checked={selectedItem.user_locked}
                      onChange={(e) =>
                        updateSelectedField({
                          user_locked: e.target.checked,
                          uncertain_note: e.target.checked
                            ? null
                            : selectedItem.uncertain_note,
                        })
                      }
                    />
                    <span>Lock volume assignment across re-imports</span>
                  </label>
                </div>

                <div className="action-row">
                  <button
                    type="button"
                    className="button"
                    disabled={saving}
                    onClick={() => void saveSelected(selectedItem)}
                  >
                    Save volume settings
                  </button>
                  {savedItemId === selectedItem.id && !selectedItem.draft && (
                    <span role="status">Saved</span>
                  )}
                </div>
                <MetadataLookup
                  key={JSON.stringify([
                    selectedItem.id,
                    selectedItem.series_id,
                    selectedItem.series,
                  ])}
                  item={selectedItem}
                  onConfirm={applyConfirmedCandidate}
                />
          </section>}
        </div>
      </WorkspaceTabs>
    </>
  );
}
