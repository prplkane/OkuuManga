import type { CatalogLink } from "./api";

export function CatalogEntries({ links, busy, onSelect }: {
  links: CatalogLink[]; busy: boolean; onSelect: (link: CatalogLink) => void;
}) {
  if (!links.length) return <p className="section-note">This feed has no chapter downloads or linked catalogs.</p>;
  return <ul>{links.map(link => {
    const action = link.kind === "catalog" ? "Open catalog" : "Download";
    const title = link.title || link.id;
    return <li key={JSON.stringify([link.kind, link.id, link.url])}>
      <span>{title}</span>
      <button type="button" className="button" disabled={busy} onClick={() => onSelect(link)}
        aria-label={action + " " + title}>{action}</button>
    </li>;
  })}</ul>;
}
