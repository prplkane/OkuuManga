import { useEffect, useId, useRef, type CSSProperties } from "react";

interface Props {
  label: string;
  helpLabel: string;
  description: string;
  disabled?: boolean;
  primary?: boolean;
  onClick: () => void;
}

export function TransferAction({ label, helpLabel, description, disabled, primary, onClick }: Props) {
  const id = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  const hintId = "transfer-help-" + id;
  const hint = useRef<HTMLDivElement>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);

  function schedule() {
    clearTimeout(timer.current);
    timer.current = setTimeout(() => hint.current?.showPopover?.(), 500);
  }
  function close() {
    clearTimeout(timer.current);
    hint.current?.hidePopover?.();
  }

  return <div className="transfer-action" style={{"--help-anchor": "--" + hintId} as CSSProperties}
    onMouseEnter={schedule} onMouseLeave={close}
    onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) close(); }}
    onKeyDown={event => { if (event.key === "Escape") close(); }}>
    <button type="button" className={primary ? "button button--primary" : "button"} disabled={disabled}
      aria-describedby={hintId} onFocus={schedule} onClick={() => { close(); onClick(); }}>{label}</button>
    <button type="button" className="transfer-help" aria-label={helpLabel} aria-describedby={hintId}
      popoverTarget={hintId} onClick={() => clearTimeout(timer.current)}>?</button>
    <div ref={hint} id={hintId} popover="auto" className="transfer-help-popover" role="tooltip">
      <strong aria-hidden="true">{label}</strong><p>{description}</p>
    </div>
  </div>;
}
