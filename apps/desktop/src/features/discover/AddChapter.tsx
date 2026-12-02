import { useRef, useState, type FormEvent } from "react";
import { downloads, type CatalogLink, type Download, type Source } from "./api";
import { CatalogEntries } from "./CatalogEntries";

type Provider = Exclude<Source["kind"], "saved_catalog">;
const fields: Record<Provider, { label: string; example: string; hint: string }> = {
  manga_dex: {
    label: "Chapter link or ID",
    example: "https://mangadex.org/chapter/…",
    hint: "Paste a chapter link or ID to download that edition. To choose a language or edition first, use Find a series above.",
  },
  opds: { label: "Catalog URL", example: "https://your-server.example/opds",
    hint: "Browse an OPDS 1 catalog from Suwayomi or another server. Open a catalog entry and choose a CBZ or ZIP download." },
  archive: {
    label: "CBZ archive URL",
    example: "https://your-server.example/chapter.cbz",
    hint: "Paste a direct link to a downloadable comic archive. When it finishes, open it in Library to preview or convert it.",
  },
};

function mangaDexChapter(value: string) {
  const id = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;
  if (id.test(value)) return value;
  const link =
    /^https?:\/\/(?:www\.)?mangadex\.org\/chapter\/([^/?#]+)(?:[/?#].*)?$/i.exec(
      value,
    );
  if (link && id.test(link[1])) return link[1];
  throw new Error("Enter a MangaDex chapter link or chapter UUID.");
}

export function AddChapter({ onAdded }: { onAdded: () => void }) {
  const [provider, setProvider] = useState<Provider>("manga_dex");
  const [value, setValue] = useState("");
  const [title, setTitle] = useState("");
  const [feed, setFeed] = useState<{
    url: string;
    links: CatalogLink[];
  } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const version = useRef(0);

  function changeInput(input: string) {
    version.current++;
    setValue(input);
    setFeed(null);
    setBusy(false);
    setNotice("");
    setError("");
  }

  async function request(action: (current: () => boolean) => Promise<void>) {
    const token = ++version.current;
    const current = () => version.current === token;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await action(current);
    } catch (err) {
      if (current()) setError(err instanceof Error ? err.message : String(err));
    } finally {
      if (current()) setBusy(false);
    }
  }

  async function browse(url: string) {
    setValue(url);
    setFeed(null);
    await request(async (current) => {
      const links = await downloads.catalog(url);
      if (current()) setFeed({ url, links });
    });
  }

  function added(job: Download) {
    setNotice(
      job.state === "complete"
        ? `${job.title} is already in your library.`
        : `${job.title} is in the download queue.`,
    );
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    const input = value.trim();
    if (!input || busy) return;
    if (provider === "opds") return browse(input);
    await request(async (current) => {
      const source: Source =
        provider === "archive"
          ? { kind: "archive", url: input }
          : { kind: "manga_dex", chapter: mangaDexChapter(input) };
      const job = await downloads.add(
        source,
        provider === "archive" ? title.trim() || undefined : undefined,
      );
      onAdded();
      if (current()) {
        added(job);
        setValue("");
        setTitle("");
      }
    });
  }

  async function selectEntry(link: CatalogLink) {
    if (!feed || busy) return;
    if (link.kind === "catalog") return browse(link.url);
    await request(async (current) => {
      const job = await downloads.add(
        { kind: "opds", feed: feed.url, entry: link.id },
        link.title,
      );
      onAdded();
      if (current()) added(job);
    });
  }

  const available = downloads.available();
  return (
    <section
      className="panel panel-padded discover-add"
      aria-labelledby="add-chapter-heading"
    >
      <h2 id="add-chapter-heading" className="section-heading">
        Add a chapter
      </h2>
      <form onSubmit={(event) => void submit(event)}>
        <label className="field">
          <span id="discover-source-label">Source</span>
          <select
            aria-labelledby="discover-source-label"
            value={provider}
            onChange={(event) => {
              setProvider(event.target.value as Provider);
              changeInput("");
              setTitle("");
            }}
          >
            <option value="manga_dex">MangaDex</option>
            <option value="opds">Suwayomi / OPDS</option>
            <option value="archive">CBZ archive</option>
          </select>
        </label>
        <label className="field">
          <span>{fields[provider].label}</span>
          <input
            aria-describedby="chapter-source-help"
            type={provider === "manga_dex" ? "text" : "url"}
            required
            spellCheck={false}
            autoComplete="off"
            placeholder={fields[provider].example}
            value={value}
            onChange={(event) => changeInput(event.target.value)}
          />
        </label>
        <p id="chapter-source-help" className="section-note">{fields[provider].hint}</p>
        {provider === "archive" && (
          <label className="field">
            <span>
              Chapter title <span className="field-optional">(optional)</span>
            </span>
            <input
              type="text"
              value={title}
              onChange={(event) => setTitle(event.target.value)}
            />
          </label>
        )}
        <div>
          <button
            type="submit"
            className="button button--primary"
            disabled={!available || busy || !value.trim()}
          >
            {provider === "opds" ? "Browse catalog" : "Download chapter"}
          </button>
        </div>
      </form>
      {!available && (
        <p className="section-note">
          Open the desktop app to download chapters.
        </p>
      )}
      {busy && (
        <p role="status">
          {provider === "opds" ? "Contacting catalog…" : "Adding chapter…"}
        </p>
      )}
      {error && (
        <p role="alert" className="download-error">
          {error}
        </p>
      )}
      <p role="status" className="download-notice">
        {notice}
      </p>
      {feed && (
        <div className="catalog-results">
          <h3>Catalog entries</h3>
          <CatalogEntries links={feed.links} busy={busy} onSelect={link => void selectEntry(link)} />
        </div>
      )}
    </section>
  );
}
