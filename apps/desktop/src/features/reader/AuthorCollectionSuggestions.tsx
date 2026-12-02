import { useEffect, useRef, useState } from "react";
import { BookCover, useReaderCovers } from "./ReaderCovers";
import {
  readers,
  type AuthorCollectionSuggestion,
  type Catalog,
  type CollectionBook,
  type CollectionDraft,
  type CollectionReview,
} from "./api";

type Layout = "grid" | "list";
type ReaderView = { device: string; catalog: Catalog; layout: Layout };

function ShelfBooks({
  device,
  catalog,
  layout,
  label,
  books,
}: ReaderView & {
  label: string;
  books: CollectionBook[];
}) {
  const [limit, setLimit] = useState(12);
  const visible = books.slice(0, limit);
  const covers = useReaderCovers(
    device,
    catalog,
    visible.map((book) => book.id),
  );
  return (
    <div className="author-shelf-books">
      <h5>
        {label} ({books.length})
      </h5>
      {books.length > 0 && (
        <ul
          className={"reader-items reader-items--" + layout}
          aria-label={label}
        >
          {visible.map((book) => (
            <li key={book.id}>
              <BookCover src={covers.get(book.id)} />
              <span className="reader-caption">{book.title}</span>
            </li>
          ))}
        </ul>
      )}
      {visible.length < books.length && (
        <button className="button" onClick={() => setLimit(limit + 12)}>
          Show more · {label}
        </button>
      )}
    </div>
  );
}

export function AuthorCollectionSuggestions({
  device,
  catalog,
  layout,
  suggestions,
  run,
  onSaved,
}: ReaderView & {
  suggestions: AuthorCollectionSuggestion[];
  run: (operation: () => Promise<void>) => Promise<void>;
  onSaved: (message: string) => Promise<void>;
}) {
  const [selection, setSelection] = useState("");
  const group = suggestions.find((g) => g.name === selection) ?? suggestions[0];
  const [review, setReview] = useState<{
    draft: CollectionDraft;
    plan: CollectionReview;
  } | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const reviewButton = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (review) heading.current?.focus();
  }, [review]);

  if (!group) {
    return (
      <p className="section-note reader-tool-body">
        No author collections need additions. Suggestions look for two or more
        standalone books with the same saved author.
      </p>
    );
  }
  function preview() {
    const draft: CollectionDraft = {
      name: group.name,
      identity: group.identity,
      add: group.missing.map((b) => b.id),
      remove: [],
      author_suggestion: true,
    };
    void run(async () => {
      setReview({
        draft,
        plan: await readers.previewCollection(device, draft),
      });
    });
  }
  function approve() {
    if (!review) return;
    const { draft, plan } = review;
    void run(async () => {
      try {
        await readers.applyCollection(device, draft, plan.token);
      } finally {
        setReview(null);
      }
      const count = plan.add.length;
      await onSaved(
        `Added ${count} ${count === 1 ? "book" : "books"} to “${plan.name}” on the Kobo.`,
      );
    });
  }
  const view = { device, catalog, layout };
  return (
    <section
      className="reader-tool-body author-shelf"
      aria-labelledby="author-shelf-heading"
    >
      {suggestions.length > 1 && !review && (
        <label className="field">
          Suggested author
          <select
            value={group.name}
            onChange={(event) => setSelection(event.target.value)}
          >
            {suggestions.map((s) => (
              <option key={s.name} value={s.name}>
                {s.name} ({s.missing.length} missing)
              </option>
            ))}
          </select>
        </label>
      )}
      <div className="author-shelf-heading">
        <h4 id="author-shelf-heading" tabIndex={-1} ref={heading}>
          {review ? "Review additions to " + group.name : group.name}
        </h4>
        <span className="section-note">
          {group.identity ? "Existing collection" : "New collection"}
        </span>
      </div>
      <p className="section-note">
        {group.missing.length + group.collected.length} standalone books list
        this author in the Kobo catalog.
      </p>
      <ShelfBooks
        key={group.name + "/missing"}
        {...view}
        label="Missing from collection"
        books={review?.plan.add ?? group.missing}
      />
      <ShelfBooks
        key={group.name + "/collected"}
        {...view}
        label="Already collected"
        books={group.collected}
      />
      {review ? (
        <>
          <p className="section-note">
            {review.plan.creates
              ? "Approving creates this collection on the Kobo."
              : "Approving adds these missing books to the Kobo collection."}{" "}
            A catalog backup is saved first.
          </p>
          <div className="action-row">
            <button className="button button--primary" onClick={approve}>
              Approve additions
            </button>
            <button
              className="button"
              onClick={() => {
                setReview(null);
                requestAnimationFrame(() => reviewButton.current?.focus());
              }}
            >
              Cancel review
            </button>
          </div>
        </>
      ) : (
        <button
          className="button button--primary"
          ref={reviewButton}
          onClick={preview}
        >
          Review additions
        </button>
      )}
    </section>
  );
}
