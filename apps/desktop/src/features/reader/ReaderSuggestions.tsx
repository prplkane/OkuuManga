import { useLayoutEffect, useRef, useState } from "react";
import { BookCover, useReaderCovers } from "./ReaderCovers";
import {
  AuthorEditor,
  CollectionStatus,
  type CollectionAccess,
  type Run,
} from "./ReaderManagement";
import { AuthorCollectionSuggestions } from "./AuthorCollectionSuggestions";
import { readers, type Catalog, type ReaderInfo, type Suggestion } from "./api";

function groupCovers(group: Suggestion): string[] {
  return group.cover_ids ?? group.edits.slice(0, 3).map((edit) => edit.id);
}
const seriesLabel = (series: string | null, number: string | null) =>
  [series, number === null ? null : "#" + number].filter(Boolean).join(" · ") ||
  "No series";

function Review({
  item,
  onApply,
  onCancel,
  device,
  syncBusy,
}: {
  item: Suggestion;
  device: ReaderInfo;
  syncBusy: boolean;
  onApply: () => void;
  onCancel: () => void;
}) {
  const heading = useRef<HTMLHeadingElement>(null);
  useLayoutEffect(() => {
    heading.current?.focus();
  }, [item.token]);
  return (
    <section className="reader-review" aria-labelledby="review-heading">
      <h3 ref={heading} tabIndex={-1} id="review-heading">
        Review changes
      </h3>
      <p>{item.reason}</p>
      <p className="section-note">
        {device.kind === "kobo"
          ? "Applying saves a database backup on this computer and updates the Kobo book list. Each book keeps its file and reading position."
          : "Applying saves these titles and groups in OkuuManga on this computer."}
      </p>
      <div
        className="reader-change-list"
        tabIndex={0}
        aria-label="Proposed book changes"
      >
        <table>
          <thead>
            <tr>
              <th>Current</th>
              <th>Proposed</th>
            </tr>
          </thead>
          <tbody>
            {item.edits.map((c) => (
              <tr key={c.id}>
                <td>
                  {c.old_title}
                  <span className="item-sub">
                    {seriesLabel(c.old_series, c.old_number)}
                  </span>
                </td>
                <td>
                  {c.title}
                  <span className="item-sub">
                    {seriesLabel(item.series, c.number)}
                  </span>
                  {item.evidence?.[c.id] && (
                    <span className="item-sub reader-proof">
                      {item.evidence[c.id]}
                    </span>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <div className="action-row">
        <button
          className="button button--primary"
          disabled={syncBusy}
          onClick={onApply}
        >
          {device.kind === "kobo" ? "Apply on Kobo" : "Save in OkuuManga"}
        </button>
        <button className="button" onClick={onCancel}>
          Cancel review
        </button>
      </div>
    </section>
  );
}

export function ReaderSuggestions({
  device,
  data,
  collections,
  layout,
  busy,
  syncBusy,
  scanning,
  checkPages,
  run,
  applied,
  onAuthor,
  report,
  failed,
}: {
  device: ReaderInfo;
  data: Catalog;
  collections: CollectionAccess;
  layout: "list" | "grid";
  busy: boolean;
  syncBusy: boolean;
  scanning: boolean;
  checkPages: () => Promise<void>;
  run: Run;
  applied: () => void;
  onAuthor: (ids: string[], name: string) => void;
  report: (message: string) => void;
  failed: boolean;
}) {
  const [expanded, setExpanded] = useState(false);
  const [tool, setTool] = useState<"series" | "collections" | "authors" | null>(
    null,
  );
  const [review, setReview] = useState<Suggestion | null>(null);
  const origin = useRef<HTMLButtonElement | null>(null);
  const header = useRef<HTMLButtonElement>(null);
  const authorButton = useRef<HTMLButtonElement>(null);
  const collectionButton = useRef<HTMLButtonElement>(null);
  const returnFocus = useRef<HTMLButtonElement | null>(null);
  const pageScan = data.page_scan;
  const isKobo = device.kind === "kobo";
  const editable = data.books.some((b) => b.editable);
  const authorCount = data.author_issues?.length ?? 0;
  const collectionCount = collections.data?.author_suggestions.length ?? 0;
  const seriesCount = data.suggestions.length;
  const complete = !isKobo || !!collections.data;
  const count = seriesCount + authorCount + collectionCount;
  const detail = [
    seriesCount ? seriesCount + " series" : "",
    collectionCount
      ? collectionCount +
        (collectionCount === 1 ? " author collection" : " author collections")
      : "",
    authorCount
      ? authorCount + (authorCount === 1 ? " author credit" : " author credits")
      : "",
  ]
    .filter(Boolean)
    .join(" · ");
  const covers = useReaderCovers(
    device.id,
    data,
    expanded && tool === "series" ? data.suggestions.flatMap(groupCovers) : [],
  );
  useLayoutEffect(() => {
    if (!busy && !review && returnFocus.current) {
      (returnFocus.current.isConnected
        ? returnFocus.current
        : header.current
      )?.focus();
      returnFocus.current = null;
    }
  }, [busy, review, data, collections.data]);
  function choose(next: typeof tool) {
    setTool(next === tool ? null : next);
    setReview(null);
  }
  function cancelReview() {
    returnFocus.current = origin.current;
    setReview(null);
  }
  if (!editable && !isKobo) return null;
  return (
    <section className="reader-suggestion-bar" aria-label="Reader suggestions">
      <button
        className="reader-suggestion-toggle"
        ref={header}
        aria-label="Suggestions"
        aria-expanded={expanded}
        aria-controls="reader-suggestion-tools"
        disabled={busy}
        onClick={() => {
          setExpanded(!expanded);
          setReview(null);
        }}
      >
        <strong>Suggestions</strong>
        {complete && <span className="reader-count">{count}</span>}
        <span className="item-sub reader-suggestion-summary">
          {detail || (complete ? "Up to date" : "")}
        </span>
        <span className="reader-suggestion-action">
          {expanded ? "Close" : "Review"}{" "}
          <span aria-hidden="true">{expanded ? "⌄" : "›"}</span>
        </span>
      </button>
      {expanded && (
        <div id="reader-suggestion-tools" className="reader-tool-body">
          <div
            className="action-row"
            role="group"
            aria-label="Suggestion types"
          >
            {editable && (
              <button
                className="button"
                id="reader-groups-heading"
                aria-expanded={tool === "series"}
                onClick={() => choose("series")}
              >
                Organization suggestions ({seriesCount})
              </button>
            )}
            {isKobo && (
              <button
                className="button"
                ref={collectionButton}
                aria-expanded={tool === "collections"}
                onClick={() => choose("collections")}
              >
                Author collection suggestions
              </button>
            )}
            {isKobo && (authorCount > 0 || tool === "authors") && (
              <button
                className="button"
                ref={authorButton}
                aria-expanded={tool === "authors"}
                onClick={() => choose("authors")}
              >
                Review authors ({authorCount})
              </button>
            )}
          </div>
          {tool === "series" && (
            <section aria-labelledby="reader-groups-heading">
              <div className="reader-scan">
                <p className="section-note">
                  Look for series names in the first three pages of uncertain
                  EPUB and CBZ books.
                </p>
                <button
                  className="button"
                  aria-disabled={scanning || syncBusy}
                  onClick={() => {
                    if (!scanning && !syncBusy) {
                      setReview(null);
                      void checkPages();
                    }
                  }}
                >
                  Check opening pages
                </button>
              </div>
              <p className="section-note reader-scan-status" role="status">
                {scanning
                  ? "Checking opening pages on this computer…"
                  : pageScan
                    ? [
                        "Checked " +
                          pageScan.checked +
                          (pageScan.checked === 1 ? " book." : " books."),
                        pageScan.unavailable
                          ? pageScan.unavailable +
                            " could not be opened for review."
                          : "",
                        pageScan.ocr_available
                          ? ""
                          : "Image text recognition is unavailable on this computer.",
                        data.suggestions.length
                          ? ""
                          : "No matching groups found.",
                      ]
                        .filter(Boolean)
                        .join(" ")
                    : data.suggestions.length
                      ? ""
                      : "No groups found in the catalog."}
              </p>
              <ul
                className={"reader-items reader-items--" + layout}
                aria-label="Suggested groups"
              >
                {data.suggestions.map((s) => (
                  <li key={s.token}>
                    <BookCover
                      src={groupCovers(s)
                        .map((id) => covers.get(id))
                        .find(Boolean)}
                    />
                    <div className="reader-caption">
                      <strong>{s.series}</strong>
                      <span className="item-sub">
                        {s.book_count ?? s.edits.length} books
                        {s.book_count && s.book_count !== s.edits.length
                          ? " · " + s.edits.length + " to update"
                          : ""}
                      </span>
                    </div>
                    <button
                      className="button"
                      disabled={scanning}
                      aria-label={"Review group " + s.series}
                      onClick={(event) => {
                        origin.current = event.currentTarget;
                        setReview(s);
                      }}
                    >
                      Review group
                    </button>
                  </li>
                ))}
              </ul>

              {review && (
                <Review
                  item={review}
                  device={device}
                  syncBusy={syncBusy || busy || scanning}
                  onCancel={cancelReview}
                  onApply={() =>
                    void run(async () => {
                      try {
                        const result = await readers.apply(
                          device.id,
                          review.token,
                          null,
                        );
                        const n = result.updated;
                        report(
                          n +
                            (n === 1 ? " book" : " books") +
                            (result.backup
                              ? " updated on the Kobo. Backup saved to " +
                                result.backup
                              : " updated in OkuuManga."),
                        );
                        applied();
                      } finally {
                        cancelReview();
                      }
                    })
                  }
                />
              )}
            </section>
          )}
          {tool === "collections" && (
            <div id="author-collection-tools">
              {collections.data ? (
                <AuthorCollectionSuggestions
                  device={device.id}
                  catalog={data}
                  layout={layout}
                  suggestions={collections.data.author_suggestions}
                  run={run}
                  onSaved={async (message) => {
                    returnFocus.current = collectionButton.current;
                    report(message);
                    await collections.reload();
                  }}
                />
              ) : (
                <CollectionStatus access={collections} />
              )}
              {failed && collections.data && (
                <button
                  className="button"
                  onClick={() =>
                    void run(async () => {
                      await collections.reload();
                    })
                  }
                >
                  Reload suggestions
                </button>
              )}
            </div>
          )}
          {tool === "authors" && (
            <AuthorEditor
              device={device.id}
              catalog={data}
              run={run}
              saved={(ids, name) => {
                returnFocus.current = authorButton.current;
                onAuthor(ids, name);
                report(
                  ids.length === 1
                    ? "Saved the author “" + name + "” on the Kobo."
                    : "Saved " +
                        ids.length +
                        " author credits for “" +
                        name +
                        "” on the Kobo.",
                );
              }}
            />
          )}
        </div>
      )}
    </section>
  );
}
