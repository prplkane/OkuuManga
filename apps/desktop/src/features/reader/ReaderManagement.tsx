import { useCallback, useEffect, useRef, useState } from "react";
import { BookCover, useReaderCovers } from "./ReaderCovers";
import {
  readers,
  type Catalog,
  type CollectionDraft,
  type CollectionReview,
  type Collections,
  type AuthorReview,
  type SeriesAuthorReview,
} from "./api";

export type Run = (operation: () => Promise<void>) => Promise<void>;

export function useReaderCollections(device: string, isKobo: boolean, revision: number) {
  const [data, setData] = useState<Collections | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(isKobo);
  const generation = useRef(0);
  const reload = useCallback(async () => {
    const request = ++generation.current;
    setLoading(true);
    setError("");
    try {
      const result = await readers.collections(device);
      if (request === generation.current) setData(result);
      return result;
    } catch (e) {
      if (request === generation.current) {
        setData(null);
        setError(String(e));
      }
      throw e;
    } finally {
      if (request === generation.current) setLoading(false);
    }
  }, [device]);
  useEffect(() => {
    if (isKobo) void reload().catch(() => {});
    return () => { generation.current++; };
  }, [isKobo, reload, revision]);
  return { data, loading, error, reload };
}

export type CollectionAccess = ReturnType<typeof useReaderCollections>;

export function CollectionStatus({ access }: { access: CollectionAccess }) {
  if (access.error) return (
    <div className="reader-tool-body">
      <p role="alert">{access.error}</p>
      <button className="button" onClick={() => void access.reload().catch(() => {})}>Reload collections</button>
    </div>
  );
  return access.loading && !access.data ? <p role="status">Reading collections…</p> : null;
}

export function CollectionEditor({
  device,
  catalog,
  layout,
  data,
  reload,
  run,
  report,
  initialIdentity,
}: {
  device: string;
  catalog: Catalog;
  layout: "list" | "grid";
  data: Collections;
  reload: () => Promise<Collections>;
  run: Run;
  report: (message: string) => void;
  initialIdentity?: string;
}) {
  const [identity, setIdentity] = useState(initialIdentity ?? data.shelves[0]?.identity ?? "");
  const shelf = data.shelves.find((s) => s.identity === identity);
  const [name, setName] = useState("");
  const [picked, setPicked] = useState<Set<string>>(
    () => new Set(shelf?.members),
  );
  const [query, setQuery] = useState("");
  const [membersOnly, setMembersOnly] = useState(!!shelf);
  const [page, setPage] = useState(0);
  const [preview, setPreview] = useState<{
    draft: CollectionDraft;
    plan: CollectionReview;
  } | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const collectionSelect = useRef<HTMLSelectElement>(null);
  useEffect(() => {
    if (preview) heading.current?.focus();
  }, [preview]);
  function choose(next: Collections["shelves"][number] | undefined) {
    setIdentity(next?.identity ?? "");
    setPicked(new Set(next?.members));
    setName("");
    setQuery("");
    setPage(0);
    setMembersOnly(!!next);
    setPreview(null);
  }
  const term = query.trim().toLocaleLowerCase();
  const available = catalog.books.filter(
    (book) =>
      (!membersOnly || picked.has(book.id)) &&
      [book.title, book.folder, book.author, book.series].some((value) =>
        value?.toLocaleLowerCase().includes(term),
      ),
  );
  const pageSize = 12;
  const current = Math.min(
    page,
    Math.max(0, Math.ceil(available.length / pageSize) - 1),
  );
  const visible = available.slice(current * pageSize, (current + 1) * pageSize);
  const covers = useReaderCovers(
    device,
    catalog,
    preview ? [] : visible.map((b) => b.id),
  );
  const original = new Set(shelf?.members);
  const draft: CollectionDraft = {
    name: shelf?.name ?? name.trim(),
    identity: shelf?.identity ?? null,
    add: [...picked].filter((id) => !original.has(id)),
    remove: [...original].filter((id) => !picked.has(id)),
  };
  function review(target: CollectionDraft) {
    return run(async () => {
      setPreview({
        draft: target,
        plan: await readers.previewCollection(device, target),
      });
    });
  }
  function cancel() {
    setPreview(null);
    requestAnimationFrame(() => collectionSelect.current?.focus());
  }
  async function save() {
    if (!preview) return;
    const { draft: changes, plan } = preview;
    await run(async () => {
      try {
        await readers.applyCollection(device, changes, plan.token);
      } finally {
        setPreview(null);
      }
      report("Saved “" + plan.name + "” on the Kobo.");
      const latest = await reload();
      choose(latest.shelves.find((s) => s.name === plan.name));
      requestAnimationFrame(() => collectionSelect.current?.focus());
    });
  }
  return preview ? (
    <section className="reader-review" aria-labelledby="membership-heading">
      <h4 ref={heading} tabIndex={-1} id="membership-heading">
        Review collection membership
      </h4>
      <strong>
        {preview.plan.creates
          ? "Create “" + preview.plan.name + "”"
          : preview.plan.name}
      </strong>
      {(
        [
          ["Add", preview.plan.add],
          ["Remove", preview.plan.remove],
        ] as const
      ).map(
        ([label, books]) =>
          books.length > 0 && (
            <div key={label}>
              <h4>
                {label} ({books.length})
              </h4>
              <ul className="membership-changes">
                {books.map((b) => (
                  <li key={b.id}>{b.title}</li>
                ))}
              </ul>
            </div>
          ),
      )}
      <p className="section-note">
        A catalog backup is saved before updating membership.
      </p>
      <div className="action-row">
        <button className="button button--primary" onClick={() => void save()}>
          Save collection
        </button>
        <button className="button" onClick={cancel}>
          Cancel membership review
        </button>
      </div>
    </section>
  ) : (
    <div className="reader-tool-body">
      <div className="reader-filter">
        <label className="field">
          Collection
          <select
            ref={collectionSelect}
            value={identity}
            onChange={(e) =>
              choose(data.shelves.find((s) => s.identity === e.target.value))
            }
          >
            <option value="">New collection</option>
            {data.shelves.map((s) => (
              <option key={s.identity} value={s.identity}>
                {s.name} ({s.members.length})
              </option>
            ))}
          </select>
        </label>
        {!shelf && (
          <label className="field">
            Collection name
            <input
              maxLength={100}
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </label>
        )}
        <label className="field">
          Find books for collection
          <input
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setPage(0);
            }}
          />
        </label>
      </div>
      <label>
        <input
          type="checkbox"
          checked={membersOnly}
          onChange={(e) => {
            setMembersOnly(e.target.checked);
            setPage(0);
          }}
        />{" "}
        Show selected books only
      </label>
      <p className="section-note" aria-live="polite">
        {picked.size} selected · {available.length} matching books
      </p>
      <ul
        className={"reader-items collection-picks reader-items--" + layout}
        aria-label="Collection book selection"
      >
        {visible.map((book) => (
          <li key={book.id}>
            <label className="collection-pick">
              <BookCover src={covers.get(book.id)} />
              <span>
                <input
                  type="checkbox"
                  checked={picked.has(book.id)}
                  onChange={(e) => {
                    const next = new Set(picked);
                    if (e.target.checked) next.add(book.id);
                    else next.delete(book.id);
                    setPicked(next);
                  }}
                />{" "}
                {book.title}
              </span>
            </label>
          </li>
        ))}
      </ul>
      {available.length > pageSize && (
        <div className="action-row">
          <button
            className="button"
            disabled={!current}
            onClick={() => setPage(current - 1)}
          >
            Previous selection page
          </button>
          <button
            className="button"
            disabled={(current + 1) * pageSize >= available.length}
            onClick={() => setPage(current + 1)}
          >
            Next selection page
          </button>
        </div>
      )}
      <div className="action-row">
        <button
          className="button button--primary"
          disabled={!draft.name || !(draft.add.length + draft.remove.length)}
          onClick={() => void review(draft)}
        >
          Preview membership
        </button>
        {data.undo && (
          <button className="button" onClick={() => void review(data.undo!)}>
            Review undo for {data.undo.name}
          </button>
        )}
        <button className="button" onClick={() => void run(async () => {
          const latest = await reload();
          choose(latest.shelves.find(s => s.identity === identity));
        })}>Reload collections</button>
      </div>
    </div>
  );
}

export function AuthorEditor({
  device,
  catalog,
  run,
  saved,
}: {
  device: string;
  catalog: Catalog;
  run: Run;
  saved: (ids: string[], name: string) => void;
}) {
  const issues = new Set(catalog.author_issues);
  const books = catalog.books.filter((b) => issues.has(b.id));
  const [selection, setSelection] = useState("");
  const id = books.some((b) => b.id === selection)
    ? selection
    : (books[0]?.id ?? "");
  const book = books.find((b) => b.id === id);
  const [plan, setPlan] = useState<AuthorReview | null>(null);
  const [batch, setBatch] = useState<SeriesAuthorReview | null>(null);
  const [name, setName] = useState("");
  const heading = useRef<HTMLHeadingElement>(null);
  const inspectButton = useRef<HTMLButtonElement>(null);
  const batchHeading = useRef<HTMLHeadingElement>(null);
  const batchButton = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (batch) batchHeading.current?.focus();
    else if (plan) heading.current?.focus();
  }, [plan, batch]);
  function inspect(override: string | null) {
    return run(async () => {
      const result = await readers.reviewAuthor(device, id, override);
      setPlan(result);
      setName(result.proposed ?? "");
    });
  }
  function previewChapters() {
    if (!plan) return;
    return run(async () => {
      setBatch(await readers.reviewSeriesAuthor(device, id, name.trim(), plan.token));
    });
  }
  function saveChapters() {
    if (!plan || !batch) return;
    return run(async () => {
      try {
        await readers.applySeriesAuthor(device, id, batch.name, plan.token, batch.token);
      } finally {
        setBatch(null);
        setPlan(null);
      }
      saved(batch.edits.map((b) => b.id), batch.name);
    });
  }
  if (!book)
    return (
      <p className="section-note">No converter author credits to review.</p>
    );
  return (
    <div className="reader-tool-body">
      <label className="field">
        Book to review
        <select
          value={id}
          onChange={(e) => {
            setSelection(e.target.value);
            setPlan(null);
            setBatch(null);
            setName("");
          }}
        >
          {books.map((b) => (
            <option key={b.id} value={b.id}>
              {b.title}
            </option>
          ))}
        </select>
      </label>
      <p>
        The catalog lists <strong>{book.author}</strong> as the author.
      </p>
      {plan && batch ? (
        <section className="reader-review" aria-labelledby="series-author-heading">
          <h4 id="series-author-heading" ref={batchHeading} tabIndex={-1}>
            Matching chapters in {batch.series}
          </h4>
          <p>{batch.edits.length} {batch.edits.length === 1 ? "book" : "books"} with the reviewed credit <strong>{batch.name}</strong>.</p>
          <ul className="membership-changes">
            {batch.edits.map((edit) => (
              <li key={edit.id}>{edit.title} · {edit.current} → {batch.name}</li>
            ))}
          </ul>
          {batch.held.length > 0 && (
            <details>
              <summary>Review individually ({batch.held.length})</summary>
              <ul className="membership-changes">
                {batch.held.map((item) => (
                  <li key={item.id}>{item.title} · {item.reason}</li>
                ))}
              </ul>
            </details>
          )}
          {batch.edits.length === 1 && <p>No additional chapters have enough matching evidence.</p>}
          <div className="action-row">
            {batch.edits.length > 1 && (
              <button className="button button--primary" onClick={() => void saveChapters()}>
                Save {batch.edits.length} reviewed credits
              </button>
            )}
            <button className="button" onClick={() => {
              setBatch(null);
              requestAnimationFrame(() => batchButton.current?.focus());
            }}>Back to author evidence</button>
          </div>
        </section>
      ) : !plan ? (
        <button
          ref={inspectButton}
          className="button"
          onClick={() => void inspect(null)}
        >
          Inspect author evidence
        </button>
      ) : (
        <section
          className="reader-review"
          aria-labelledby="author-evidence-heading"
        >
          <h4 id="author-evidence-heading" ref={heading} tabIndex={-1}>
            Author evidence
          </h4>
          {plan.evidence.length ? (
            <ul className="membership-changes">
              {plan.evidence.map((source) => (
                <li key={source}>{source}</li>
              ))}
            </ul>
          ) : (
            <p>No author credit found in the opening pages.</p>
          )}
          <label className="field">
            Author name
            <input
              value={name}
              maxLength={120}
              onChange={(e) => setName(e.target.value)}
            />
          </label>
          {plan.proposed && plan.proposed === name.trim() && (
            <p>
              {plan.current} → <strong>{plan.proposed}</strong>
            </p>
          )}
          <div className="action-row">
            {plan.proposed && plan.proposed === name.trim() ? (
              <button
                className="button button--primary"
                onClick={() =>
                  void run(async () => {
                    const author = plan.proposed!;
                    try {
                      await readers.applyAuthor(device, id, author, plan.token);
                    } finally {
                      setPlan(null);
                    }
                    saved([id], author);
                  })
                }
              >
                Save reviewed author
              </button>
            ) : (
              <button
                className="button"
                disabled={!name.trim()}
                onClick={() => void inspect(name)}
              >
                Preview author correction
              </button>
            )}
            {book.series && plan.proposed && plan.proposed === name.trim() && (
              <button ref={batchButton} className="button" onClick={() => void previewChapters()}>
                Preview matching chapters
              </button>
            )}
            <button
              className="button"
              onClick={() => {
                setPlan(null);
                requestAnimationFrame(() => inspectButton.current?.focus());
              }}
            >
              Cancel author review
            </button>
          </div>
        </section>
      )}
    </div>
  );
}
