import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ConversionSettings } from "../../lib/ipc";
import { KoboSync } from "../kobo/KoboPanel";
import { readers, type ReaderInfo } from "./api";
import { ReaderCatalog } from "./ReaderCatalog";

function readerLabel(reader: ReaderInfo) {
  return reader.nickname && reader.nickname !== reader.model
    ? reader.nickname + " · " + reader.model : reader.model;
}

function ReaderName({reader, disabled, saving, onBusy, onSaved}: {
  reader: ReaderInfo; disabled: boolean; saving: boolean;
  onBusy: (value: boolean) => void;
  onSaved: (id: string, name: string | null) => void;
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const [error, setError] = useState("");
  const field = useRef<HTMLInputElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const restoreFocus = useRef(false);
  useLayoutEffect(() => {
    if (editing) field.current?.focus();
    else if (restoreFocus.current) {
      trigger.current?.focus();
      restoreFocus.current = false;
    }
  }, [editing]);
  function close() {
    restoreFocus.current = true;
    setEditing(false);
  }
  async function save() {
    if (saving || disabled) return;
    onBusy(true);
    setError("");
    try {
      const name = await readers.setName(reader.id, draft);
      onSaved(reader.id, name);
      close();
    } catch (e) { setError(String(e)); }
    finally { onBusy(false); }
  }
  return editing ? (
    <form className="reader-name-form" onSubmit={e => { e.preventDefault(); void save(); }}
      onKeyDown={e => { if (e.key === "Escape" && !saving) { e.preventDefault(); close(); } }}>
      <label className="field">Reader name
        <input ref={field} type="text" maxLength={64} value={draft} disabled={saving}
          aria-describedby="reader-name-help" onChange={e => setDraft(e.target.value)} />
      </label>
      <div className="action-row">
        <button className="button button--primary" disabled={disabled || saving}>Save name</button>
        <button type="button" className="button" disabled={saving} onClick={close}>Cancel</button>
      </div>
      <small id="reader-name-help">Saved on this computer. Leave blank to use the model name.</small>
      {error && <p role="alert">{error}</p>}
    </form>
  ) : <button ref={trigger} className="button" disabled={disabled} onClick={() => {
    setDraft(reader.nickname ?? ""); setError(""); setEditing(true);
  }}>Rename reader</button>;
}

export function ReaderPanel(settings: ConversionSettings) {
  const [devices, setDevices] = useState<ReaderInfo[]>([]);
  const [id, setId] = useState("");
  const [epoch, setEpoch] = useState(0);
  const [catalogRevision, setCatalogRevision] = useState(0);
  const [syncRevision, setSyncRevision] = useState(0);
  const [loading, setLoading] = useState(true);
  const [syncBusy, setSyncBusy] = useState(false);
  const [catalogBusy, setCatalogBusy] = useState(false);
  const [error, setError] = useState("");
  const [ejecting, setEjecting] = useState(false);
  const [released, setReleased] = useState("");
  const [savingName, setSavingName] = useState(false);
  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    void readers
      .devices()
      .then((result) => {
        if (!active) return;
        setDevices(result);
        setId((old) =>
          result.some((r) => r.id === old) ? old : (result[0]?.id ?? ""),
        );
      })
      .catch((e) => {
        if (active) {
          setError(String(e));
          setDevices([]);
        }
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [epoch]);

  async function choose() {
    setReleased("");
    setError("");
    setLoading(true);
    try {
      const reader = await readers.choose();
      if (reader) {
        setDevices((old) => [...old.filter((r) => r.id !== reader.id), reader]);
        setId(reader.id);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }
  const selected = devices.find((r) => r.id === id);
  const busy = loading || syncBusy || catalogBusy || ejecting || savingName;
  async function eject() {
    if (!selected || busy) return;
    setEjecting(true);
    setError("");
    setReleased("");
    try {
      await readers.eject(selected.id);
      setReleased((selected.nickname || selected.model) + " · Safe to unplug");
      setDevices((old) => old.filter((r) => r.id !== selected.id));
      setEpoch((n) => n + 1);
    } catch (e) {
      setError(String(e));
    } finally {
      setEjecting(false);
    }
  }
  return (
    <section className="panel panel-padded" aria-labelledby="heading-reader">
      <div className="toolbar-row">
        <h1 id="heading-reader" className="workspace-heading">
          My Reader
        </h1>
        <div className="action-row">
          <button
            className="button"
            disabled={busy}
            onClick={() => {
              setReleased("");
              setEpoch((n) => n + 1);
            }}
          >
            Refresh readers
          </button>
          <button
            className="button"
            disabled={busy}
            onClick={() => void choose()}
          >
            Open reader folder
          </button>
          {selected?.can_eject && (
            <button
              className="button"
              disabled={busy}
              onClick={() => void eject()}
            >
              {ejecting ? "Ejecting…" : "Eject reader"}
            </button>
          )}
        </div>
      </div>
      {error && <p role="alert">{error}</p>}
      {released && <p role="status">{released}</p>}
      {loading ? (
        <p role="status">Looking for readers…</p>
      ) : !selected ? (
        <p className="section-note">
          Connect your Kobo by USB and choose Connect, or open the books folder
          on a mounted reader.
        </p>
      ) : (
        <>
          <div className="reader-identity">
          <label className="field reader-device">
            <span>Connected reader</span>
            <select
              disabled={busy}
              value={id}
              onChange={(e) => setId(e.target.value)}
            >
              {devices.map((r) => (
                <option key={r.id} value={r.id}>
                  {readerLabel(r)}{devices.some(other => other.id !== r.id && readerLabel(other) === readerLabel(r)) && " · " + r.id.slice(-8)}
                </option>
              ))}
            </select>
          </label>
          <ReaderName key={id} reader={selected} disabled={loading || ejecting}
            saving={savingName} onBusy={setSavingName}
            onSaved={(readerId, nickname) => setDevices(list => list.map(r => r.id === readerId ? {...r, nickname} : r))} />
          </div>
          <ReaderCatalog
            key={id}
            device={selected}
            revision={catalogRevision}
            syncBusy={syncBusy}
            ejecting={ejecting}
            setBusy={setCatalogBusy}
            onApplied={() => setSyncRevision((r) => r + 1)}
          />
          {selected.kind === "kobo" && (
            <fieldset className="reader-sync" disabled={ejecting}>
              <legend>Send from Library</legend>
              <p className="section-note">Choose volumes to copy from this computer to {selected.nickname || selected.model}. Preview the changes before sending.</p>
              <KoboSync
                key={[
                  id,
                  syncRevision,
                  settings.profile_id,
                  settings.extension,
                  settings.spread_mode,
                  settings.auto_crop,
                  settings.slice_long_strips,
                  settings.neutral_contrast,
                ].join("/")}
                reader={selected}
                catalogBusy={catalogBusy}
                setReaderBusy={setSyncBusy}
                onChanged={() => setCatalogRevision((r) => r + 1)}
                {...settings}
              />
            </fieldset>
          )}
        </>
      )}
    </section>
  );
}
