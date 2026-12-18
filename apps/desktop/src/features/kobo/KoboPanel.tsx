import { useEffect, useState } from "react";
import type { ConversionSettings } from "../../lib/ipc";
import { LibraryCover } from "../library/LibraryCover";
import { TransferAction } from "./TransferAction";
import "./transfer.css";
import {
  kobo,
  type DeviceStatus,
  type Preview,
  type Reader,
  type Selection,
} from "./api";

const mb = (bytes: number) =>
  (bytes / 1_000_000).toLocaleString(undefined, { maximumFractionDigits: 3 }) +
  " MB";

function BookList({
  label,
  books,
}: {
  label: string;
  books: Preview["incoming"];
}) {
  if (!books.length) return null;
  return (
    <div>
      <h4>{label}</h4>
      <ul>
        {books.map((book) => (
          <li key={book.volume_id}>
            {book.title} · {mb(book.bytes)}
            <span className="item-sub">{book.path}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

export function KoboSync({
  reader,
  profile_id,
  catalogBusy,
  setReaderBusy,
  onChanged,
  ...pageSettings
}: ConversionSettings & { reader: Reader; catalogBusy: boolean; setReaderBusy: (busy: boolean) => void; onChanged: () => void }) {
  const [status, setStatus] = useState<DeviceStatus | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [finished, setFinished] = useState(false);
  const [allowNewer, setAllowNewer] = useState(false);
  const [freeFirst, setFreeFirst] = useState(false);
  const [preview, setPreview] = useState<Preview | null>(null);
  const [busy, setBusy] = useState(true);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    setReaderBusy(busy);
    return () => setReaderBusy(false);
  }, [busy, setReaderBusy]);

  useEffect(() => {
    let active = true;
    setBusy(true);
    setError("");
    void kobo
      .status(reader.id, allowNewer)
      .then((s) => {
        if (active) setStatus(s);
      })
      .catch((e) => {
        if (active) {
          setError(String(e));
          setStatus(null);
        }
      })
      .finally(() => {
        if (active) setBusy(false);
      });
    return () => {
      active = false;
    };
  }, [reader.id, allowNewer]);

  useEffect(() => {
    const pending = status?.pending_verification;
    if (busy || status?.device.id !== reader.id || !pending?.length) return;
    let active = true;
    async function checkBooks(ids: string[]) {
      for (const id of ids) {
        await kobo.verifyBook(reader.id, id);
        if (!active) return;
      }
      // Also finish any coarse-timestamp files that were too new to cache.
      const verified = await kobo.status(reader.id, allowNewer, true);
      if (active) setStatus(verified);
    }
    void checkBooks(pending).catch((e) => {
      if (active) setError("Could not verify the books on this Kobo. " + String(e));
    });
    return () => { active = false; };
  }, [status, reader.id, allowNewer, busy]);

  function invalidate() {
    setPreview(null);
    setFreeFirst(false);
    setMessage("");
    setError("");
  }
  const checked = new Set(selected);
  const selectedBooks = status?.library.filter(book => checked.has(book.id)) ?? [];
  const sentIds = new Set(status?.books.map(book => book.volume_id));
  const selection: Selection = {
    volumes: selectedBooks.map(book => book.id),
    remove_finished: finished,
    allow_newer_schema: allowNewer,
    fallback_profile: profile_id,
    ...pageSettings,
  };
  const hasChanges = preview && (
    preview.incoming.length > 0 ||
    preview.removals.length > 0 ||
    preview.discarded_partials.length > 0
  );

  async function perform(action: "preview" | "apply" | "repair" | "restore") {
    if (busy || catalogBusy) return;
    setBusy(true);
    setError("");
    setMessage("");
    try {
      if (action === "preview") {
        setFreeFirst(false);
        setPreview(await kobo.preview(reader.id, selection));
        return;
      }
      if (action === "apply" && preview) {
        const applied = await kobo.apply(
          reader.id,
          selection,
          preview.token,
          freeFirst,
        );
        setMessage(
          applied.incoming.length
            ? "Transfer complete. Eject the Kobo to import new books, then reconnect to check indexing."
            : applied.removals.length
              ? "Finished-book cleanup complete."
              : "Interrupted update cleared. The installed book is current.",
        );
      }
      if (action === "repair") {
        const result = await kobo.repair(reader.id, allowNewer);
        setMessage(
          result.updated
            ? `Repaired ${result.updated} indexed books. Backup saved to ${result.backup}.`
            : "Indexed metadata is up to date.",
        );
      }
      if (action === "restore")
        setMessage(`Restored ${await kobo.restore(reader.id)} finished books.`);
      setPreview(null);
      setFreeFirst(false);
      setStatus(await kobo.status(reader.id, allowNewer));
      onChanged();
    } catch (e) {
      setPreview(null);
      setFreeFirst(false);
      setError(String(e));
      try {
        setStatus(await kobo.status(reader.id, allowNewer));
      } catch {
        setStatus(null);
      }
    } finally {
      setBusy(false);
    }
  }
  return (
    <div aria-busy={busy} className="kobo-details">
      {busy && <p role="status">Checking the Kobo…</p>}
      {error && <p role="alert">{error}</p>}
      {message && <p role="status">{message}</p>}
      {status && (
        <fieldset disabled={busy} className="kobo-controls">
          <legend className="sr-only">Sync options for {reader.model}</legend>
          <p className="section-note">
            Firmware {reader.firmware} · {mb(status.available_bytes)} free ·{" "}
            {status.database.message}
          </p>
          {status.database.newer && (
            <label>
              <input
                type="checkbox"
                checked={allowNewer}
                disabled={catalogBusy}
                onChange={(e) => {
                  invalidate();
                  setFinished(false);
                  setAllowNewer(e.target.checked);
                }}
              />{" "}
              Allow indexed operations on this newer schema
            </label>
          )}
          {status.recoverable.length > 0 && (
            <div>
              <BookList label="Saved for recovery" books={status.recoverable} />
              <TransferAction label="Restore finished books" helpLabel="About restoring books" disabled={catalogBusy}
                description="Copy the saved recovery books listed above back to this reader."
                onClick={() => void perform("restore")}/>
            </div>
          )}
          {status.library.length > 0 && (
            <fieldset className="kobo-volumes">
              <legend>Library volumes to send</legend>
              <div className="transfer-volumes">{status.library.map((book) => (
                <label key={book.id} className="transfer-volume">
                  <input
                    type="checkbox"
                    aria-label={book.title}
                    checked={checked.has(book.id)}
                    onChange={(e) => {
                      invalidate();
                      const include = e.target.checked;
                      setSelected(ids => include ? [...ids, book.id] : ids.filter(id => id !== book.id));
                    }}
                  />
                  <LibraryCover sourceId={book.cover?.id} version={book.cover?.version} alt=""/>
                  <span className="transfer-book-text"><strong>{book.title}</strong>
                    <span>{book.series} · #{book.number}</span>
                    {sentIds.has(book.id) && <small>Previously sent</small>}
                  </span>
                </label>
              ))}</div>
            </fieldset>
          )}
          {!status.library.length && (
            <p>Import a volume into the library to send it to this Kobo.</p>
          )}
          {status.library.length > 0 && <div className="transfer-selection">
            <strong role="status">{selectedBooks.length ? selectedBooks.length + (selectedBooks.length === 1 ? " volume selected" : " volumes selected") : "No volumes selected"}</strong>
            {selectedBooks.length > 0 && <ul aria-label="Selected volumes">{selectedBooks.map(book =>
              <li key={book.id}>{book.title}</li>)}</ul>}
          </div>}
          <label>
            <input
              type="checkbox"
              disabled={!status.database.writable}
              checked={finished}
              onChange={(e) => {
                invalidate();
                setFinished(e.target.checked);
              }}
            />{" "}
            Remove finished OkuuManga books
          </label>
          <div className="action-row">
            <TransferAction label="Preview sync" helpLabel="About the transfer preview" disabled={catalogBusy || (!selectedBooks.length && !finished)}
              description="Review which books would be copied or removed and how much space they need. Your reader changes only when you apply the preview."
              onClick={() => void perform("preview")}/>
            <TransferAction label="Repair indexed metadata" helpLabel="About metadata repair" disabled={catalogBusy || !status.database.writable || !status.books.length}
              description="Update titles, series and series numbers for previously sent books indexed by this Kobo. OkuuManga backs up the reader database before changing it."
              onClick={() => void perform("repair")}/>
          </div>
          {preview && (
            <section className="device-card-meta" aria-label="Sync preview">
              <h3>Sync preview</h3>
              <BookList label="Send to Kobo" books={preview.incoming} />
              <BookList label="Remove from Kobo" books={preview.removals} />
              <BookList
                label="Reset interrupted transfers"
                books={preview.discarded_partials}
              />
              {!hasChanges && (
                <p>These books are up to date.</p>
              )}
              <p>
                Staging requires {mb(preview.staging_bytes)}. Free space after
                sync changes by {mb(preview.net_free_bytes)}.
              </p>
              {preview.shortfall_bytes > 0 && (
                <p>
                  Staging is short by {mb(preview.shortfall_bytes)} (
                  {preview.shortfall_bytes.toLocaleString()} bytes).
                </p>
              )}
              {preview.remaining_shortfall_bytes > 0 ? (
                <p>
                  Another {mb(preview.remaining_shortfall_bytes)} is needed
                  after removing the listed books.
                </p>
              ) : (
                preview.shortfall_bytes > 0 && (
                  <label>
                    <input
                      type="checkbox"
                      checked={freeFirst}
                      onChange={(e) => setFreeFirst(e.target.checked)}
                    />
                    Save recovery copies and free finished space first
                  </label>
                )
              )}
              <TransferAction label="Apply reviewed sync" helpLabel="About sending reviewed changes" primary
                description="Make the changes listed in this preview on the connected reader."
                disabled={
                  catalogBusy ||
                  !hasChanges ||
                  preview.remaining_shortfall_bytes > 0 ||
                  (preview.shortfall_bytes > 0 && !freeFirst)
                }
                onClick={() => void perform("apply")}/>
            </section>
          )}
          {status.books.length > 0 && (
            <section className="sent-history" aria-label="Books previously sent">
              <h3>Previously sent from this Library</h3>
              <p className="section-note">Status comes from this reader. Select a previously sent volume above to check for an update.</p>
              <ul>
                {status.books.map((book) => (
                  <li key={book.volume_id}>
                    {book.title} · {book.state === "Indexed" ? "In reader library" : book.state}
                    {book.percent !== null && ` · ${book.percent}% read`}
                  </li>
                ))}
              </ul>
            </section>
          )}
        </fieldset>
      )}
    </div>
  );
}
