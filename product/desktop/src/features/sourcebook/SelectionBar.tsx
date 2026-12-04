import { SB_IDS, groupDigits } from "./galleryModel";
import { MAX_SELECTION } from "./sourcebookApi";

export type SelectionAction = "tag" | "untag" | "album_add" | "album_remove" | "hide";

/**
 * WP-0360 selection bar (VV-0360-POLICY-008): replaces the filter line while anything is picked. Tag…, Remove
 * tag…, Add to album… and Remove from album… open the run line's question; Hide everywhere hides at once with
 * a session Undo on the run line (VV-0360-POLICY-027 a).
 */
export function SelectionBar({ count, busy, onAction, onClear }: {
  count: number;
  busy: boolean;
  onAction: (action: SelectionAction) => void;
  onClear: () => void;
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
    {action("Hide everywhere", SB_IDS.selectionHide, "hide")}
    <button type="button" data-agent-action-id={SB_IDS.selectionClear} data-agent-effect-class="read_only" onClick={onClear}>Clear</button>
    <span className="sb-sel-hint">Click a picture or press Space to pick it; up to {groupDigits(MAX_SELECTION)}.</span>
  </div>;
}
