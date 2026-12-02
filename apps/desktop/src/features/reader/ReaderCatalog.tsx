import { useEffect, useRef, useState } from "react";
import { ReaderBrowse, type Layout } from "./ReaderBrowse";
import { useReaderCollections } from "./ReaderManagement";
import { ReaderSuggestions } from "./ReaderSuggestions";
import { readers, type Catalog, type ReaderInfo } from "./api";
import "./reader-shelves.css";

const layoutKey = "okuu.reader.layout.v1";
function initialLayout(): Layout {
  try {
    return localStorage.getItem(layoutKey) === "list" ? "list" : "grid";
  } catch {
    return "grid";
  }
}

export function ReaderCatalog({
  device,
  revision,
  syncBusy,
  ejecting,
  setBusy,
  onApplied,
}: {
  device: ReaderInfo;
  revision: number;
  syncBusy: boolean;
  ejecting: boolean;
  setBusy: (value: boolean) => void;
  onApplied: () => void;
}) {
  const [data, setData] = useState<Catalog | null>(null);
  const [readVersion, setReadVersion] = useState(0);
  const [loading, setLoading] = useState(true);
  const [working, setWorking] = useState(false);
  const [scanning, setScanning] = useState(false);
  const [layout, setLayout] = useState<Layout>(initialLayout);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const generation = useRef(0);
  const operation = useRef(false);
  const isKobo = device.kind === "kobo";
  const collections = useReaderCollections(
    device.id,
    isKobo,
    revision + readVersion,
  );
  useEffect(() => {
    setBusy(loading || working || scanning || collections.loading);
    return () => setBusy(false);
  }, [loading, working, scanning, collections.loading, setBusy]);
  useEffect(() => {
    const request = ++generation.current;
    setLoading(true);
    setScanning(false);
    setError("");
    void readers
      .catalog(device.id)
      .then((result) => {
        if (request === generation.current) setData(result);
      })
      .catch((e) => {
        if (request === generation.current) {
          setError(String(e));
          setData(null);
        }
      })
      .finally(() => {
        if (request === generation.current) setLoading(false);
      });
    return () => {
      generation.current++;
    };
  }, [device.id, revision, readVersion]);
  const blocked = syncBusy || ejecting || loading;
  async function run(task: () => Promise<void>) {
    if (operation.current || blocked || scanning) return;
    operation.current = true;
    setWorking(true);
    setError("");
    try {
      await task();
    } catch (e) {
      setError(String(e));
    } finally {
      operation.current = false;
      setWorking(false);
    }
  }
  function applied() {
    setLoading(true);
    setReadVersion((v) => v + 1);
    onApplied();
  }
  async function checkPages() {
    if (operation.current || blocked || scanning) return;
    const request = generation.current;
    operation.current = true;
    setScanning(true);
    setError("");
    setMessage("");
    try {
      const result = await readers.checkPages(device.id);
      if (request === generation.current) setData(result);
    } catch (e) {
      if (request === generation.current) setError(String(e));
    } finally {
      operation.current = false;
      if (request === generation.current) setScanning(false);
    }
  }
  async function copyBook() {
    const copied = await readers.copy(device.id);
    if (copied === null) return;
    setMessage(
      copied
        ? "Book copied and verified."
        : "An identical copy is already in this folder.",
    );
    setReadVersion((v) => v + 1);
  }
  function updateAuthors(ids: string[], name: string) {
    const changed = new Set(ids);
    setData(
      (previous) =>
        previous && {
          ...previous,
          books: previous.books.map((b) =>
            changed.has(b.id) ? { ...b, author: name } : b,
          ),
          author_issues: previous.author_issues?.filter(
            (id) => !changed.has(id),
          ),
        },
    );
    void collections.reload().catch(() => {});
  }
  return (
    <section className="reader-catalog" aria-labelledby="catalog-heading">
      <div className="toolbar-row">
        <h2 id="catalog-heading">Books on this reader</h2>
        {!isKobo && (
          <button
            className="button"
            disabled={working || blocked || scanning}
            onClick={() => void run(copyBook)}
          >
            Copy a book here
          </button>
        )}
      </div>
      {message && <p role="status">{message}</p>}
      {error && <p role="alert">{error}</p>}
      {!data && loading && <p role="status">Reading book catalog…</p>}
      {data && (
        <>
          {data.notice && <p className="section-note">{data.notice}</p>}
          {!data.progress_available && (
            <p className="section-note">
              Reading progress is unavailable from this reader.
            </p>
          )}
          <fieldset className="reader-fields" disabled={working || blocked}>
            <legend className="sr-only">Manage reader books</legend>
            <ReaderSuggestions
              device={device}
              data={data}
              layout={layout}
              collections={collections}
              busy={working || blocked}
              syncBusy={syncBusy}
              scanning={scanning}
              checkPages={checkPages}
              run={run}
              applied={applied}
              onAuthor={updateAuthors}
              report={setMessage}
              failed={!!error}
            />
            <ReaderBrowse
              device={device}
              catalog={data}
              collections={collections}
              layout={layout}
              setLayout={(mode) => {
                setLayout(mode);
                try {
                  localStorage.setItem(layoutKey, mode);
                } catch {
                  /* Session preference still works. */
                }
              }}
              busy={working || blocked || scanning}
              run={run}
              report={setMessage}
              saved={(text) => {
                setMessage(text);
                applied();
              }}
            />
          </fieldset>
        </>
      )}
    </section>
  );
}
