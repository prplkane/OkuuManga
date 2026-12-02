import { useEffect, useReducer, useState } from "react";
import { SeriesBrowser } from "./SeriesBrowser";
import { AddChapter } from "./AddChapter";
import { SavedCatalogs } from "./SavedCatalogs";
import { downloads, type Download, type Snapshot } from "./api";

const stateLabels: Record<Download["state"], string> = {
  queued: "Queued",
  downloading: "Downloading",
  paused: "Paused",
  interrupted: "Interrupted",
  failed: "Failed",
  complete: "In library",
};
const sizes = ["B", "KiB", "MiB", "GiB"];
function bytes(value: number): string {
  const unit =
    value > 0
      ? Math.min(sizes.length - 1, Math.floor(Math.log(value) / Math.log(1024)))
      : 0;
  return `${Number((value / 1024 ** unit).toFixed(1))} ${sizes[unit]}`;
}

function DownloadRow({
  job,
  onRetry,
  openLibrary,
}: {
  job: Download;
  onRetry: () => void;
  openLibrary: (id: string) => void;
}) {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [replacing, setReplacing] = useState(false);
  const [newUrl, setNewUrl] = useState("");
  const { state, saved_bytes: saved, total_bytes: total } = job;
  const measured = total !== null && total > 0;
  const pct = measured
    ? Math.min(100, Math.floor((100 * saved) / total))
    : null;
  const amount = measured
    ? `${bytes(saved)} of ${bytes(total)}`
    : `${bytes(saved)} saved`;
  const sourceId = job.source_id;
  const retryDate = job.retry_at === null ? null : new Date(job.retry_at);
  const manual =
    state === "failed" ||
    state === "interrupted" ||
    (state === "paused" && job.retry_at === null);
  const tone =
    state === "failed"
      ? "danger"
      : state === "paused" || state === "interrupted"
        ? "warning"
        : state === "complete"
          ? "success"
          : undefined;
  const status =
    state === "downloading" && measured && saved === total
      ? "Verifying"
      : stateLabels[state];

  async function runAction(action: () => Promise<unknown>) {
    setPending(true);
    setError("");
    try {
      await action();
      onRetry();
    } catch (err) {
      setError(String(err));
    } finally {
      setPending(false);
    }
  }

  return (
    <li className="download-row" data-state={state}>
      <div className="download-row-heading">
        <h3 className="item-title">{job.title}</h3>
        <span className="status" data-tone={tone} role="status">
          {status}
        </span>
      </div>
      {(job.parts > 0 || saved > 0 || state === "downloading") && (
        <>
          <progress
            className="download-progress"
            aria-label={`Download progress for ${job.title}`}
            aria-valuetext={amount}
            max={measured ? total : job.parts || 1}
            value={
              measured
                ? Math.min(saved, total)
                : job.parts > 1 || state === "complete"
                  ? job.finished_parts
                  : undefined
            }
          />
          <div className="readout download-counts">
            <span>
              {amount}
              {job.parts > 1 &&
                ` · ${job.finished_parts} of ${job.parts} files verified`}
            </span>
            {pct !== null && <span>{pct}%</span>}
          </div>
        </>
      )}
      {job.reason && <p className="download-reason">{job.reason}</p>}
      {state === "paused" && retryDate && (
        <p className="item-sub">
          {Number.isFinite(retryDate.getTime()) ? (
            <>
              Automatic retry at{" "}
              <time dateTime={retryDate.toISOString()}>
                {retryDate.toLocaleString()}
              </time>
              .
            </>
          ) : (
            "Waiting for the provider’s retry window."
          )}
        </p>
      )}
      {error && (
        <p role="alert" className="download-error">
          {error}
        </p>
      )}
      {manual && (
        <button
          type="button"
          className="button download-row-action"
          disabled={pending}
          onClick={() => void runAction(() => downloads.retry(job.id))}
        >
          {state === "interrupted" ? "Resume download" : "Retry download"}
        </button>
      )}
      {job.can_replace_link && (replacing ? (
        <form className="field" onSubmit={(event) => {
          event.preventDefault();
          void runAction(async () => {
            await downloads.replaceLink(job.id, newUrl.trim());
            setNewUrl("");
            setReplacing(false);
          });
        }}>
          <label className="field">Replacement CBZ URL
            <input required type="url" spellCheck={false} autoComplete="off" value={newUrl}
              onChange={(e) => setNewUrl(e.target.value)} />
          </label>
          <span className="item-sub">The new link starts at byte zero. Any provider wait still applies.</span>
          <div className="action-row">
            <button className="button" type="submit" disabled={pending || !newUrl.trim()}>Save replacement link</button>
            <button className="button" type="button" onClick={() => { setNewUrl(""); setReplacing(false); }}>Cancel</button>
          </div>
        </form>
      ) : (
        <button type="button" className="button download-row-action" onClick={() => setReplacing(true)}>Replace expired link</button>
      ))}
      {state === "complete" && sourceId && (
        <button
          type="button"
          className="download-link"
          onClick={() => openLibrary(sourceId)}
        >
          Open in Library
        </button>
      )}
      {state === "complete" && sourceId && job.can_refresh_credits && (
        <button type="button" className="button download-row-action" disabled={pending}
          onClick={() => void runAction(async () => {
            await downloads.refreshCredits(job.id);
            openLibrary(sourceId);
          })}>
          {pending ? "Looking up credits…" : "Look up chapter credits"}
        </button>
      )}
    </li>
  );
}

export function DiscoverPanel({
  active,
  openLibrary,
}: {
  active: boolean;
  openLibrary: (id: string) => void;
}) {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [pollError, setPollError] = useState("");
  const [revision, refresh] = useReducer((n: number) => n + 1, 0);
  const available = downloads.available();

  useEffect(() => {
    if (!active || !available) return;
    let live = true;
    let timer: ReturnType<typeof setTimeout>;
    async function read() {
      let delay = 1500;
      try {
        const next = await downloads.snapshot();
        if (!live) return;
        setSnapshot(next);
        setPollError("");
        if (
          next.jobs.some(
            (job) => job.state === "downloading" || job.state === "queued",
          )
        )
          delay = 400;
      } catch (err) {
        if (live) setPollError(String(err));
      } finally {
        if (live) timer = setTimeout(() => void read(), delay);
      }
    }
    void read();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [active, available, revision]);

  const history = snapshot?.jobs ?? [];
  const jobs = history
    .filter((job) => job.state !== "complete")
    .concat(history.filter((job) => job.state === "complete").reverse());
  return (
    <>
      <h1 className="workspace-heading">Discover</h1>
      <SavedCatalogs active={active} available={available} jobs={history} onAdded={refresh} openLibrary={openLibrary} />
      <SeriesBrowser active={active} available={available} jobs={history} onQueued={refresh} />
      <div className="discover-layout">
        <AddChapter onAdded={refresh} />
        <section
          className="panel discover-queue"
          aria-labelledby="download-queue-heading"
        >
          <div className="download-queue-heading">
            <h2 id="download-queue-heading" className="section-heading">
              Download queue
            </h2>
            {snapshot && jobs.length > 0 && (
              <span className="readout">
                {jobs.length} {jobs.length === 1 ? "chapter" : "chapters"}
              </span>
            )}
          </div>
          {(pollError || snapshot?.worker_error) && (
            <p className="download-error" role="alert">
              {pollError || snapshot?.worker_error}
            </p>
          )}
          {jobs.length > 0 ? (
            <ul className="download-list">
              {jobs.map((job) => (
                <DownloadRow
                  key={job.id}
                  job={job}
                  onRetry={refresh}
                  openLibrary={openLibrary}
                />
              ))}
            </ul>
          ) : (
            !pollError && (
              <p className="download-empty">
                {available && !snapshot
                  ? "Loading download queue…"
                  : "Your download queue is empty."}
              </p>
            )
          )}
        </section>
      </div>
    </>
  );
}
