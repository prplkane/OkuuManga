import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { ReaderBookDialog } from "./ReaderBookDialog";
import { BookCover, useReaderCovers } from "./ReaderCovers";
import {
  CollectionEditor,
  CollectionStatus,
  type CollectionAccess,
  type Run,
} from "./ReaderManagement";
import type { Catalog, ReaderBook, ReaderInfo } from "./api";

export type Layout = "list" | "grid";
type Scope = "all" | "series" | "collections";
type Shelf = {
  id: string | null;
  name: string;
  books: ReaderBook[];
  total: number;
};
const scopeKey = "okuu.reader.scope.v1";
const pageSizes = { grid: 72, list: 20 };
const scopes = {
  all: "All books",
  series: "Series",
  collections: "Collections",
};
const collator = new Intl.Collator(undefined, { numeric: true });
function rememberedScope(): Scope | null {
  try {
    const value = localStorage.getItem(scopeKey);
    return value === "all" || value === "series" || value === "collections"
      ? value
      : null;
  } catch {
    return null;
  }
}
function position(book: ReaderBook) {
  const n = book.number?.trim() ? Number(book.number) : NaN;
  return Number.isFinite(n) ? n : Infinity;
}
function ordered(books: ReaderBook[]) {
  return [...books].sort((a, b) =>
    position(a) === position(b) ? 0 : position(a) - position(b),
  );
}
function belongsTo(book: ReaderBook) {
  return book.series?.trim() ? book.series : null;
}
function matches(book: ReaderBook, term: string) {
  return [book.title, book.series, book.folder, book.author].some((v) =>
    v?.toLocaleLowerCase().includes(term),
  );
}
function progress(book: ReaderBook) {
  return (
    [
      book.state,
      book.percent === null
        ? null
        : book.percent.toLocaleString(undefined, { maximumFractionDigits: 1 }) +
          "%",
    ]
      .filter(Boolean)
      .join(" · ") || "Progress unavailable"
  );
}
function seriesShelves(books: ReaderBook[]): Shelf[] {
  const groups = new Map<string | null, ReaderBook[]>();
  for (const book of books) {
    const id = belongsTo(book);
    const members = groups.get(id);
    if (members) members.push(book);
    else groups.set(id, [book]);
  }
  return Array.from(groups, ([id, members]) => ({
    id,
    name: id ?? "No series",
    books: id === null ? members : ordered(members),
    total: members.length,
  })).sort((a, b) =>
    a.id === null ? 1 : b.id === null ? -1 : collator.compare(a.name, b.name),
  );
}
function ShelfCard({
  shelf,
  covers,
  open,
}: {
  shelf: Shelf;
  covers: Map<string, string | null>;
  open: () => void;
}) {
  const count = shelf.books.length;
  const caption =
    count === shelf.total
      ? count + (count === 1 ? " book" : " books")
      : count + " on reader · " + shelf.total + " in collection";
  const examples = shelf.books.slice(0, 3);
  const images = examples
    .map((b) => covers.get(b.id))
    .filter((v): v is string => !!v);
  return (
    <li>
      <button
        className="reader-shelf-card"
        data-shelf={JSON.stringify(shelf.id)}
        aria-label={"Open " + shelf.name + ", " + caption}
        onClick={open}
      >
        <span className="reader-shelf-art" aria-hidden="true">
          <span className="reader-cover-stack">
            {count > 2 && (
              <span className="stack-back">
                <BookCover src={images[2] ?? images[0]} />
              </span>
            )}
            {count > 1 && (
              <span className="stack-middle">
                <BookCover src={images[1] ?? images[0]} />
              </span>
            )}
            <span className="stack-front">
              <BookCover src={images[0]} />
            </span>
          </span>
        </span>
        <span className="reader-shelf-caption">
          <strong>{shelf.name}</strong>
          <span className="item-sub">{caption}</span>
        </span>
      </button>
    </li>
  );
}

export function ReaderBrowse({
  device,
  catalog,
  collections,
  layout,
  setLayout,
  busy,
  run,
  saved,
  report,
}: {
  device: ReaderInfo;
  catalog: Catalog;
  collections: CollectionAccess;
  layout: Layout;
  setLayout: (mode: Layout) => void;
  busy: boolean;
  run: Run;
  saved: (message: string) => void;
  report: (message: string) => void;
}) {
  const [preference, setPreference] = useState(rememberedScope);
  const [drill, setDrill] = useState<{ id: string | null } | null>(null);
  const [seriesFilter, setSeriesFilter] = useState("");
  const [query, setQuery] = useState("");
  const [status, setStatus] = useState("");
  const [page, setPage] = useState(0);
  const [manage, setManage] = useState(false);
  const [editing, setEditing] = useState<{
    book: ReaderBook;
    button: HTMLButtonElement;
  } | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const back = useRef<HTMLButtonElement>(null);
  const shelfOrigin = useRef({ query: "", start: 0 });
  const focusAfter = useRef<{
    kind: "book" | "shelf" | "back";
    id?: string;
  } | null>(null);
  const series = useMemo(() => seriesShelves(catalog.books), [catalog.books]);
  const native = useMemo(() => {
    const byId = new Map(catalog.books.map((b) => [b.id, b]));
    return (collections.data?.shelves ?? []).map((s) => ({
      id: s.identity,
      name: s.name,
      total: s.members.length,
      books: s.members
        .flatMap((id) => {
          const book = byId.get(id);
          return book ? [book] : [];
        })
        .sort((a, b) => collator.compare(a.title, b.title)),
    }));
  }, [catalog.books, collections.data]);
  const fallback = series.some((s) => s.id !== null) ? "series" : "all";
  const scope =
    preference === "collections" && device.kind !== "kobo"
      ? fallback
      : (preference ?? fallback);
  const groups = scope === "collections" ? native : series;
  const active =
    scope !== "all" && drill
      ? groups.find((s) => s.id === drill.id)
      : undefined;
  const showBooks = scope === "all" || !!active;
  const filterShelf =
    scope === "all" && seriesFilter
      ? series.find((s) => JSON.stringify(s.id) === seriesFilter)
      : undefined;
  const term = query.trim().toLocaleLowerCase();
  const filteredBooks = useMemo(
    () =>
      !showBooks
        ? []
        : (active?.books ?? filterShelf?.books ?? catalog.books).filter(
            (b) =>
              (!status || b.state === status) && (!term || matches(b, term)),
          ),
    [active, filterShelf, catalog.books, status, term, showBooks],
  );
  const filteredGroups = useMemo(
    () =>
      showBooks
        ? []
        : groups.filter(
            (s) =>
              !term ||
              s.name.toLocaleLowerCase().includes(term) ||
              s.books.some((b) => matches(b, term)),
          ),
    [groups, term, showBooks],
  );
  const count = showBooks ? filteredBooks.length : filteredGroups.length;
  const size = pageSizes[layout];
  const last = Math.max(0, Math.ceil(count / size) - 1);
  const current = Math.min(page, last);
  const start = current * size;
  const visible = filteredBooks.slice(start, start + size);
  const visibleGroups = filteredGroups.slice(start, start + size);
  const covers = useReaderCovers(
    device.id,
    catalog,
    manage
      ? []
      : [
          ...visible.map((b) => b.id),
          ...visibleGroups.flatMap((s) => s.books.slice(0, 3).map((b) => b.id)),
        ],
  );
  useLayoutEffect(() => {
    const focus = focusAfter.current;
    if (!focus || busy || editing) return;
    const target =
      focus.kind === "back"
        ? back.current
        : Array.from(
            root.current?.querySelectorAll<HTMLButtonElement>(
              "[data-book-edit],[data-shelf]",
            ) ?? [],
          ).find(
            (b) =>
              (focus.kind === "book" ? b.dataset.bookEdit : b.dataset.shelf) ===
              focus.id,
          );
    (target ?? search.current)?.focus({ preventScroll: focus.kind === "book" });
    focusAfter.current = null;
  }, [active, editing, busy, catalog, scope, drill]);
  function clearFilters() {
    setQuery("");
    setStatus("");
    setSeriesFilter("");
    setPage(0);
  }
  function chooseScope(next: Scope) {
    clearFilters();
    setDrill(null);
    setManage(false);
    setPreference(next);
    try {
      localStorage.setItem(scopeKey, next);
    } catch {
      /* Session preference still works. */
    }
  }
  function openShelf(shelf: Shelf) {
    shelfOrigin.current = { query, start };
    clearFilters();
    setDrill({ id: shelf.id });
    focusAfter.current = { kind: "back" };
  }
  function closeEdit() {
    if (editing) focusAfter.current = { kind: "book", id: editing.book.id };
    setEditing(null);
  }
  const unavailable = scope === "collections" && !collections.data;
  return (
    <div className="reader-browse" ref={root}>
      <div className="reader-browse-bar">
        <div className="reader-scopes" role="group" aria-label="Browse by">
          {(Object.keys(scopes) as Scope[])
            .filter((s) => s !== "collections" || device.kind === "kobo")
            .map((s) => (
              <button
                key={s}
                className={s === "series" ? "series-accent" : undefined}
                aria-pressed={scope === s}
                onClick={() => chooseScope(s)}
              >
                {scopes[s]}
              </button>
            ))}
        </div>
        <div className="reader-layout" role="group" aria-label="Reader layout">
          {(["grid", "list"] as const).map((mode) => (
            <button
              key={mode}
              aria-pressed={layout === mode}
              onClick={() => {
                setPage(Math.floor(start / pageSizes[mode]));
                setLayout(mode);
              }}
            >
              <span
                aria-hidden="true"
                className={"layout-icon layout-icon--" + mode}
              />
              {mode === "grid" ? "Grid" : "List"}
            </button>
          ))}
        </div>
      </div>
      {(active || (scope === "collections" && collections.data)) && (
        <div className="toolbar-row">
          {active && (
            <div className="reader-breadcrumb">
              <button
                className="button"
                ref={back}
                aria-label={"Back to " + scopes[scope]}
                onClick={() => {
                  focusAfter.current = {
                    kind: "shelf",
                    id: JSON.stringify(active.id),
                  };
                  clearFilters();
                  setQuery(shelfOrigin.current.query);
                  setPage(Math.floor(shelfOrigin.current.start / size));
                  setDrill(null);
                  setManage(false);
                }}
              >
                ‹ {scopes[scope]}
              </button>
              <h3>{active.name}</h3>
            </div>
          )}
          {scope === "collections" && (
            <button
              className="button"
              aria-expanded={manage}
              onClick={() => setManage(!manage)}
            >
              {manage ? "Close collection editor" : "Manage collections"}
            </button>
          )}
        </div>
      )}
      {unavailable ? (
        <CollectionStatus access={collections} />
      ) : manage && scope === "collections" && collections.data ? (
        <CollectionEditor
          key={active?.id ?? ""}
          initialIdentity={active?.id ?? undefined}
          device={device.id}
          catalog={catalog}
          layout={layout}
          data={collections.data}
          reload={collections.reload}
          run={run}
          report={report}
        />
      ) : (
        <>
          <div className="reader-filter">
            <label className="field">
              {showBooks
                ? "Search books"
                : scope === "series"
                  ? "Find a series"
                  : "Find a collection"}
              <input
                ref={search}
                type="text"
                value={query}
                onChange={(e) => {
                  setQuery(e.target.value);
                  setPage(0);
                }}
              />
            </label>
            {scope === "all" && series.some((s) => s.id !== null) && (
              <label className="field">
                Series
                <select
                  value={filterShelf ? seriesFilter : ""}
                  onChange={(e) => {
                    setSeriesFilter(e.target.value);
                    setPage(0);
                  }}
                >
                  <option value="">All series</option>
                  {series.map((s) => (
                    <option
                      key={JSON.stringify(s.id)}
                      value={JSON.stringify(s.id)}
                    >
                      {s.name}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {showBooks && catalog.progress_available && (
              <label className="field">
                Reading status
                <select
                  value={status}
                  onChange={(e) => {
                    setStatus(e.target.value);
                    setPage(0);
                  }}
                >
                  <option value="">All statuses</option>
                  <option>Unread</option>
                  <option>Reading</option>
                  <option>Finished</option>
                </select>
              </label>
            )}
          </div>
          <p className="section-note" aria-live="polite">
            {!count
              ? !catalog.books.length && scope !== "collections"
                ? "No books found on this reader."
                : showBooks
                  ? "No books match these filters."
                  : scope === "collections" && !native.length
                    ? "No collections on this reader."
                    : "No groups match this search."
              : showBooks
                ? start +
                  1 +
                  "–" +
                  Math.min(start + size, count) +
                  " of " +
                  count +
                  " books"
                : scope === "collections"
                  ? count + (count === 1 ? " collection" : " collections")
                  : filteredGroups.filter((s) => s.id !== null).length +
                    " series" +
                    (filteredGroups.some((s) => s.id === null)
                      ? " · " +
                        filteredGroups.find((s) => s.id === null)!.total +
                        " without a series"
                      : "")}
          </p>
          {showBooks ? (
            <ul
              className={"reader-books reader-items reader-items--" + layout}
              aria-label="Reader books"
            >
              {visible.map((b) => (
                <li
                  key={b.id}
                  data-editing={editing?.book.id === b.id || undefined}
                >
                  <BookCover src={covers.get(b.id)} />
                  <div className="reader-caption">
                    <strong>{b.title}</strong>
                    {b.author && <span className="item-sub">{b.author}</span>}
                    <span className="item-sub">
                      {[
                        b.series,
                        b.series && b.number !== null ? "#" + b.number : null,
                        progress(b),
                      ]
                        .filter(Boolean)
                        .join(" · ")}
                    </span>
                  </div>
                  {b.editable && (
                    <button
                      className="button"
                      disabled={busy}
                      aria-label={"Edit " + b.title}
                      aria-haspopup="dialog"
                      data-book-edit={b.id}
                      onClick={(e) =>
                        setEditing({ book: b, button: e.currentTarget })
                      }
                    >
                      Edit
                    </button>
                  )}
                </li>
              ))}
            </ul>
          ) : (
            <ul
              className={"reader-shelves reader-shelves--" + layout}
              aria-label={
                scope === "collections" ? "Saved collections" : "Saved series"
              }
            >
              {visibleGroups.map((s) => (
                <ShelfCard
                  key={JSON.stringify(s.id)}
                  shelf={s}
                  covers={covers}
                  open={() => openShelf(s)}
                />
              ))}
            </ul>
          )}
          {last > 0 && (
            <div className="action-row">
              <button
                className="button"
                disabled={!current}
                onClick={() => setPage(current - 1)}
              >
                Previous {showBooks ? "books" : "groups"}
              </button>
              <button
                className="button"
                disabled={current === last}
                onClick={() => setPage(current + 1)}
              >
                Next {showBooks ? "books" : "groups"}
              </button>
            </div>
          )}
        </>
      )}
      {editing && (
        <ReaderBookDialog
          key={editing.book.id}
          book={editing.book}
          anchor={editing.button}
          device={device}
          cover={covers.get(editing.book.id)}
          busy={busy}
          run={run}
          close={closeEdit}
          saved={(message) => {
            closeEdit();
            saved(message);
          }}
        />
      )}
    </div>
  );
}
