import { useLayoutEffect, useRef, useState } from "react";
import { BookCover } from "./ReaderCovers";
import type { Run } from "./ReaderManagement";
import {
  readers,
  type Draft,
  type ReaderBook,
  type ReaderInfo,
  type Suggestion,
} from "./api";

export function ReaderBookDialog({
  device,
  book,
  anchor,
  cover,
  busy,
  run,
  close,
  saved,
}: {
  device: ReaderInfo;
  book: ReaderBook;
  anchor: HTMLButtonElement;
  cover?: string | null;
  busy: boolean;
  run: Run;
  close: () => void;
  saved: (message: string) => void;
}) {
  const [draft, setDraft] = useState<Draft>(() => ({
    id: book.id,
    title: book.title,
    series: book.series,
    number: book.number,
  }));
  const [plan, setPlan] = useState<Suggestion | null>(null);
  const [error, setError] = useState("");
  const panel = useRef<HTMLDialogElement>(null);
  const title = useRef<HTMLInputElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  useLayoutEffect(() => {
    const dialog = panel.current!;
    const card = anchor.closest("li") ?? anchor;
    function position() {
      const bounds = card.getBoundingClientRect();
      const trigger = anchor.getBoundingClientRect();
      const width = document.documentElement.clientWidth;
      const height = window.innerHeight;
      const margin = 8;
      const lastX = width - dialog.offsetWidth - margin;
      const lastY = height - dialog.offsetHeight - margin;
      let x = trigger.right - dialog.offsetWidth;
      if (bounds.right + margin <= lastX) x = bounds.right + margin;
      else if (bounds.left - dialog.offsetWidth - margin >= margin)
        x = bounds.left - dialog.offsetWidth - margin;
      const y =
        (Math.max(bounds.top, 0) +
          Math.min(trigger.bottom, height) -
          dialog.offsetHeight) /
        2;
      dialog.style.left = Math.max(margin, Math.min(x, lastX)) + "px";
      dialog.style.top = Math.max(margin, Math.min(y, lastY)) + "px";
    }
    dialog.showModal();
    position();
    const observer =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(position);
    observer?.observe(dialog);
    observer?.observe(card);
    window.addEventListener("resize", position);
    window.addEventListener("scroll", position, true);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", position);
      window.removeEventListener("scroll", position, true);
      dialog.close();
      if (anchor.isConnected) anchor.focus({ preventScroll: true });
    };
  }, [anchor]);
  useLayoutEffect(() => {
    (plan ? heading.current : title.current)?.focus({ preventScroll: true });
  }, [plan]);

  async function preview() {
    setError("");
    try {
      setPlan(await readers.preview(device.id, draft));
    } catch (e) {
      setError(String(e));
    }
  }
  async function apply() {
    if (!plan) return;
    setError("");
    try {
      const result = await readers.apply(device.id, plan.token, draft);
      saved(
        result.backup
          ? "1 book updated on the Kobo. Backup saved to " + result.backup
          : "1 book updated in OkuuManga.",
      );
    } catch (e) {
      setPlan(null);
      setError(String(e));
    }
  }
  const change = plan?.edits[0];
  const differences = change
    ? [
        ["Book title", change.old_title, change.title],
        ["Series name", change.old_series, plan?.series],
        ["Series number", change.old_number, change.number],
      ].filter(([, from, to]) => from !== to)
    : [];
  return (
    <dialog
      ref={panel}
      className="reader-book-dialog"
      aria-labelledby="book-dialog-heading"
      onCancel={(e) => {
        e.preventDefault();
        if (!busy) close();
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          if (!busy) close();
        }
      }}
    >
      <header className="reader-book-dialog-header">
        <BookCover src={cover} />
        <div>
          <h3 id="book-dialog-heading" ref={heading} tabIndex={-1}>
            {plan ? "Preview changes" : "Edit book"}
          </h3>
          <span className="item-sub">{book.title}</span>
        </div>
        <button
          className="button"
          aria-label="Close editor"
          disabled={busy}
          onClick={close}
        >
          ×
        </button>
      </header>
      {error && <p role="alert">{error}</p>}
      {plan ? (
        <>
          <dl className="reader-book-diff">
            {differences.map(([field, from, to]) => (
              <div key={field}>
                <dt>{field}</dt>
                <dd>
                  <span>From</span> {from || "Empty"}
                </dd>
                <dd>
                  <span>To</span> {to || "Empty"}
                </dd>
              </div>
            ))}
          </dl>
          <p className="section-note">
            {device.kind === "kobo"
              ? "A catalog backup will be saved before updating this book on the Kobo."
              : "This edit is saved in OkuuManga on this computer."}
          </p>
          <div className="action-row">
            <button
              className="button button--primary"
              disabled={busy || !differences.length}
              onClick={() => void run(apply)}
            >
              {device.kind === "kobo" ? "Apply on Kobo" : "Save in OkuuManga"}
            </button>
            <button
              className="button"
              disabled={busy}
              onClick={() => setPlan(null)}
            >
              Back to editing
            </button>
          </div>
        </>
      ) : (
        <form
          className="reader-book-form"
          onSubmit={(e) => {
            e.preventDefault();
            void run(preview);
          }}
        >
          <label className="field">
            Book title
            <input
              ref={title}
              type="text"
              required
              value={draft.title}
              onChange={(e) => setDraft({ ...draft, title: e.target.value })}
            />
          </label>
          <div className="reader-book-fields">
            <label className="field">
              Series name
              <input
                type="text"
                value={draft.series ?? ""}
                onChange={(e) =>
                  setDraft({ ...draft, series: e.target.value || null })
                }
              />
            </label>
            <label className="field">
              Series number
              <input
                type="text"
                inputMode="decimal"
                value={draft.number ?? ""}
                onChange={(e) =>
                  setDraft({ ...draft, number: e.target.value || null })
                }
              />
            </label>
          </div>
          <div className="action-row">
            <button
              className="button button--primary"
              type="submit"
              disabled={busy}
            >
              Preview changes
            </button>
            <button
              className="button"
              type="button"
              disabled={busy}
              onClick={close}
            >
              Cancel edit
            </button>
          </div>
        </form>
      )}
    </dialog>
  );
}
