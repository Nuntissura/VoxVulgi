import { useEffect, useRef } from "react";
import type { LibraryItem } from "./libraryTypes";

export function hiddenGalleryItems(raw: string | null) {
  try {
    const ids: unknown = JSON.parse(raw ?? "[]");
    if (Array.isArray(ids) && ids.every(id => typeof id === "string")) return new Set<string>(ids);
  } catch { /* An unreadable preference must never hide an item. */ }
  return new Set<string>();
}

export function galleryPage(total: number, size: number, requested: number) {
  const count = Math.max(1, Math.ceil(total / size));
  const number = Math.max(1, Math.min(requested, count));
  const first = (number - 1) * size;
  return { number, count, first, length: Math.min(total - first, size) };
}

type GalleryNavigationProps = {
  children?: React.ReactNode;
  page: ReturnType<typeof galleryPage>;
  onPage: (page: number) => void;
  size: number;
  onSize: (size: number) => void;
  disabled: boolean;
  status: "available" | "all" | "operator_deleted";
  onStatus: (value: GalleryNavigationProps["status"]) => void;
  hiddenOnly: boolean;
  hiddenCount: number;
  toggleHidden: () => void;
};

export function GalleryNavigation({ page, onPage, size, onSize, disabled, status, onStatus, hiddenOnly, hiddenCount, toggleHidden, children }: GalleryNavigationProps) {
  return <div className="library-navigation" role="group" aria-label="Gallery navigation">
    <div role="group" aria-label="File status">
      {(["available","operator_deleted","all"] as const).map(s =>
        <button key={s} type="button" aria-pressed={status === s} disabled={disabled}
          data-agent-action-id={`library.show.${s}`} data-agent-effect-class="read_only"
          onClick={() => onStatus(s)}>{{available:"In library", operator_deleted:"Deleted", all:"Both"}[s]}</button>)}
      {(hiddenCount > 0 || hiddenOnly) && <button type="button" disabled={disabled} aria-pressed={hiddenOnly}
        data-agent-action-id="library.show.hidden" data-agent-effect-class="read_only" onClick={toggleHidden}>Hidden ({hiddenCount})</button>}
    </div>
    {children}
    <div role="group" aria-label="Pages">
      <select aria-label="Items per page" value={size} disabled={disabled} onChange={(e) => onSize(Number(e.target.value))}
        data-agent-action-id="library.page.size" data-agent-effect-class="read_only" data-agent-input-kind="select">
        {[24,60,120].map(n => <option key={n} value={n}>{n} per page</option>)}
      </select>
      <button type="button" disabled={disabled || page.number <= 1} aria-label="Previous page"
        data-agent-action-id="library.page.previous" data-agent-effect-class="read_only" onClick={() => onPage(page.number-1)}>‹</button>
      <label>Page <input key={page.number} aria-label="Page number" type="number" min={1} max={page.count} defaultValue={page.number}
            onBlur={(e) => {const n = Number(e.target.value); if (Number.isInteger(n) && n >= 1 && n <= page.count && n !== page.number) onPage(n); else e.target.value = String(page.number);}}
        onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }} disabled={disabled} /> of {page.count.toLocaleString()}</label>
      <button type="button" disabled={disabled || page.number >= page.count} aria-label="Next page"
        data-agent-action-id="library.page.next" data-agent-effect-class="read_only" onClick={() => onPage(page.number+1)}>›</button>
    </div>
  </div>;
}

export function GalleryMenu({ item, x, y, close, inspect, hide, hidden, remove, restore, restoreMessage, open }: {
  item: LibraryItem; x: number; y: number; close: () => void; inspect: () => void;
  hide?: () => void; hidden: boolean; remove: () => void; restore?: () => void; restoreMessage: string; open: () => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const menu = ref.current!;
    menu.showModal();
    menu.style.left = Math.max(8, Math.min(x, window.innerWidth - menu.offsetWidth - 10)) + "px";
    menu.style.top = Math.max(8, Math.min(y, window.innerHeight - menu.offsetHeight - 10)) + "px";
    return () => { menu.close(); };
  }, [x,y]);
  const run = (action: () => void) => () => { close(); action(); };
  return <dialog ref={ref} className="library-gallery-menu" aria-label="Media actions" onCancel={close}
    onClick={e => { if (e.target === e.currentTarget) close(); }}>
    <strong>{item.title || item.media_path}</strong>
    {item.file_status === "available" && <button type="button" onClick={run(open)}>Open file</button>}
    <button type="button" onClick={run(inspect)} data-agent-action-id="library.menu.details" data-agent-effect-class="read_only">Details</button>
    {hide && <button type="button" onClick={run(hide)} data-agent-action-id="library.menu.visibility" data-agent-effect-class="reversible_state_change">{hidden ? "Show in this subscription" : "Hide in this subscription"}</button>}
    {item.file_status === "available" ? <button className="remove" type="button" onClick={run(remove)} data-agent-action-id="library.menu.ask-remove" data-agent-effect-class="read_only">Delete file &amp; skip updates…</button>
      : restore ? <button type="button" onClick={run(restore)} data-agent-action-id="library.menu.ask-restore" data-agent-effect-class="read_only">Restore &amp; download again…</button>
      : <small>{item.file_status === "delete_pending" ? "Deletion needs review" : restoreMessage}</small>}
    <button type="button" data-agent-action-id="library.menu.close" data-agent-effect-class="read_only" onClick={close}>Cancel</button>
  </dialog>;
}
