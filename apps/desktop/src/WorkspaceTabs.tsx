import { useState, type KeyboardEvent, type ReactNode } from "react";
import { DiscoverPanel } from "./features/discover/DiscoverPanel";

const tabs = [
  { id: "library", label: "Library" },
  { id: "discover", label: "Discover" },
  { id: "reader", label: "My Reader" },
  { id: "settings", label: "Settings" },
] as const;
type Tab = (typeof tabs)[number]["id"];

export function WorkspaceTabs({
  children,
  reader,
  settings,
  onLibrary,
}: {
  children: ReactNode;
  reader: ReactNode;
  settings: ReactNode;
  onLibrary: (sourceId?: string) => void;
}) {
  const [active, setActive] = useState<Tab>("library");
  // Discover USB readers on first visit, then keep the user's selections and any transfer alive.
  const [openedReader, setOpenedReader] = useState(false);

  function select(tab: Tab, sourceId?: string) {
    setActive(tab);
    if (tab === "reader") setOpenedReader(true);
    if (tab === "library") onLibrary(sourceId);
  }

  function focusTab(tab: Tab, sourceId?: string) {
    select(tab, sourceId);
    document.getElementById(`tab-${tab}`)?.focus();
  }

  function navigate(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    let next: number;
    switch (event.key) {
      case "ArrowLeft":
        next = (index - 1 + tabs.length) % tabs.length;
        break;
      case "ArrowRight":
        next = (index + 1) % tabs.length;
        break;
      case "Home":
        next = 0;
        break;
      case "End":
        next = tabs.length - 1;
        break;
      default:
        return;
    }
    event.preventDefault();
    focusTab(tabs[next].id);
  }

  const panels: Record<Tab, ReactNode> = {
    library: children,
    discover: (
      <DiscoverPanel
        active={active === "discover"}
        openLibrary={(sourceId) => focusTab("library", sourceId)}
      />
    ),
    reader: openedReader && reader,
    settings,
  };

  return (
    <main className="workspace-main">
      <div className="workspace-tabs" role="tablist" aria-label="Workspace">
        {tabs.map(({ id, label }, index) => (
          <button
            type="button"
            role="tab"
            key={id}
            id={`tab-${id}`}
            aria-controls={`panel-${id}`}
            aria-selected={active === id}
            tabIndex={active === id ? 0 : -1}
            onClick={() => select(id)}
            onKeyDown={(event) => navigate(event, index)}
          >
            {label}
          </button>
        ))}
      </div>
      {tabs.map(({ id }) => (
        <div
          key={id}
          role="tabpanel"
          id={`panel-${id}`}
          aria-labelledby={`tab-${id}`}
          tabIndex={0}
          hidden={active !== id}
        >
          {panels[id]}
        </div>
      ))}
    </main>
  );
}
