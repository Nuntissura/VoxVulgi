import { SB_IDS, groupDigits } from "./galleryModel";
import { MAX_SELECTION } from "./sourcebookApi";

export type SelectionAction = "tag" | "untag" | "album_add" | "album_remove" | "hide" | "book_add" | "book_remove" | "book_hide" | "book_show";

/**
 * WP-0360 selection bar (VV-0360-POLICY-008): replaces the filter line while anything is picked. Tag…, Remove
 * tag…, Add to album… and Remove from album… open the run line's question; Hide everywhere hides at once with
 * a session Undo on the run line (VV-0360-POLICY-027 a). WP-0361 (VV-0361-POLICY-025, 045 c): Add to book… asks
 * which book; with a Subject filter on, Remove from this book (items added by hand), Hide from this book and Show
 * in this book act on that book.
 */
export function SelectionBar({ count, busy, onAction, onClear, inBook = false }: {
  count: number;
  busy: boolean;
  onAction: (action: SelectionAction) => void;
  onClear: () => void;
  /** A Subject filter is on: the book actions of that book show. */
  inBook?: boolean;
}) {
  const action = (label: string, id: string, which: SelectionAction) =>
    <button type="button" disabled={busy} data-agent-action-id={id} data-agent-effect-class="reversible_state_change" onClick={() => onAction(which)}>{label}</button>;
  return <div className="sb-selline" role="toolbar" aria-label="Selection" data-testid="sb-selection-bar">
    <strong data-testid="sb-selection-count">{groupDigits(count)} selected</strong>
    <span className="sb-sep" aria-hidden="true">|</span>
    {action("Tag…", SB_IDS.selectionTag, "tag")}
    {action("Remove tag…", SB_IDS.selectionUntag, "untag")}
    {action("Add to album…", SB_IDS.selectionAlbumAdd, "album_add")}
    {action("Remove from album…", SB_IDS.selectionAlbumRemove, "album_remove")}
    {action("Add to book…", SB_IDS.selectionBookAdd, "book_add")}
    {inBook ? <>
      {action("Remove from this book", SB_IDS.selectionBookRemove, "book_remove")}
      {action("Hide from this book", SB_IDS.selectionBookHide, "book_hide")}
      {action("Show in this book", SB_IDS.selectionBookShow, "book_show")}
    </> : null}
    {action("Hide everywhere", SB_IDS.selectionHide, "hide")}
    <button type="button" data-agent-action-id={SB_IDS.selectionClear} data-agent-effect-class="read_only" onClick={onClear}>Clear</button>
    <span className="sb-sel-hint">Click a picture or press Space to pick it; up to {groupDigits(MAX_SELECTION)}.</span>
  </div>;
}
