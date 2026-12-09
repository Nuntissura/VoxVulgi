import { useEffect, useRef, useState } from "react";
import type { TileLoader, TileOutcome } from "../../shared/tiles/tileLoader";
import type { GalleryTilesRegistry } from "../../shared/tiles/tilesSettled";
import { SB_IDS, durationText, groupDigits, idFor, type GalleryItem } from "./galleryModel";
import {
  calendarClock,
  kindWord,
  picturesWord,
  placeText,
  stateWords,
  videosWord,
  whenLines,
  type CalendarClock,
  type EventRowAnswer,
  type EventTile,
} from "./calendarApi";
import type { RowDepthFields } from "./coloursApi";
import { DepthMark } from "./DepthMark";

/**
 * WP-0362 calendar row (VV-0362-POLICY-006, TD-047; mock-up states default and show-all): the day over its time in both zones,
 * the name, kind and place, the state words, the counts and the by-date line with Confirm N, up to four 56 px tiles of the
 * gallery's tile loader (hidden items never come), and Confirm (unconfirmed only) and Open. Labels from an old job or the notes
 * are React text, never markup. WP-0363 (VV-0363-POLICY-008, TD-030; decision row): a past event with a cell shows its depth
 * mark at the end of the second line, which is drawn also when the mark is its only content; upcoming rows and rows without a
 * cell show none. A tile of the backend's kind `picture` (or `image`) is a picture (decision picture-tiles).
 */
export type RowTiles = { items: ReadonlyMap<string, GalleryItem>; loader: TileLoader; registry: GalleryTilesRegistry };

export function CalendarRow({ row, selected, onSelect, onOpen, onConfirm, onConfirmNamed, tiles, busy = false, clock = calendarClock(), saved = false, pastFirst = false }: {
  row: EventRowAnswer;
  selected: boolean;
  onSelect: () => void;
  onOpen: () => void;
  onConfirm: () => void;
  onConfirmNamed: () => void;
  tiles: RowTiles;
  busy?: boolean;
  clock?: CalendarClock;
  /** The row the add line just saved shows "Saved". */
  saved?: boolean;
  pastFirst?: boolean;
}) {
  const when = whenLines(row, clock);
  const state = stateWords(row);
  const place = placeText(row.venue, row.city);
  const counts: string[] = [];
  if (row.confirm_state === "unconfirmed" && row.placed_by_you > 0) counts.push(`${groupDigits(row.placed_by_you)} ${row.placed_by_you === 1 ? "picture" : "pictures"} you placed`);
  else {
    if (row.pictures > 0) counts.push(picturesWord(row.pictures));
    if (row.videos > 0) counts.push(videosWord(row.videos));
    if (!counts.length && !row.upcoming && row.origin !== "vault") counts.push(picturesWord(0));
  }
  // A notes event still unconfirmed says so, unless its passed-date sentence already fills the line (mock-up states default, notes).
  if (row.origin === "vault" && row.confirm_state === "unconfirmed" && !row.passed_unproven && state.tone === "notes") counts.unshift("Unconfirmed");
  if (row.attachments > 0) counts.push(`Attached: ${groupDigits(row.attachments)}`);
  const l2 = [state.text, ...counts].filter(Boolean);
  const monthAhead = row.upcoming && row.precision === "month";
  const colours = row as EventRowAnswer & Partial<RowDepthFields>;
  const mark = !row.upcoming && colours.depth && colours.colour
    ? <DepthMark depth={colours.depth} colour={colours.colour} reason={colours.colour_reason ?? null} eventId={row.event_id} onOpen={onOpen} /> : null;
  return <div
    className={`sb-crow${selected ? " sb-crow-sel" : ""}${saved ? " sb-crow-new" : ""}${pastFirst ? " sb-crow-pastfirst" : ""}`}
    role="group"
    aria-label={row.name}
    aria-current={selected ? "true" : undefined}
    data-event-id={row.event_id}
    data-testid="sb-cal-row"
    onClick={onSelect}
    onDoubleClick={onOpen}
  >
    <div className="sb-cday">{when.day}<small>{when.small}</small></div>
    <div className="sb-cmain">
      <div className="sb-cl1"><span className="sb-cname">{row.name}</span><span className="sb-ckind"> · {kindWord(row.kind)}</span>{place ? <span className="sb-cplace"> · {place}</span> : null}</div>
      {l2.length || monthAhead || saved || mark ? <div className="sb-cl2">
        {saved ? <span className="sb-say sb-say-ok sb-csaved">Saved</span> : null}
        {l2.map((part, index) => <span key={index} className={index === 0 && state.text ? `sb-csw sb-csw-${state.tone}` : undefined}>{index ? <span className="sb-sep"> · </span> : null}{part}</span>)}
        {monthAhead ? <span>{l2.length ? <span className="sb-sep"> · </span> : null}no day yet</span> : null}
        {mark}
      </div> : null}
      {row.by_date > 0 ? <div className="sb-cl3" data-testid="sb-cal-row-bydate">
        <span className="sb-bd">{groupDigits(row.by_date)} by date</span>
        {row.by_date_named > 0 ? <>
          <span className="sb-sep"> · </span><span>{groupDigits(row.by_date_named)} name this event</span>
          <button type="button" className="sb-btn-small" disabled={busy} data-agent-action-id={idFor(SB_IDS.calRowConfirmNamed, row.event_id)} data-agent-effect-class="reversible_state_change"
            onClick={(event) => { event.stopPropagation(); onConfirmNamed(); }}>Confirm {groupDigits(row.by_date_named)}</button>
        </> : null}
      </div> : null}
    </div>
    <div className="sb-ctiles">
      {row.tiles.length ? row.tiles.slice(0, 4).map((tile) => <RowTile key={tile.item_id} tile={tile} item={tiles.items.get(tile.item_id)} loader={tiles.loader} registry={tiles.registry} />)
        : <span className="sb-cnotiles">no pictures yet</span>}
    </div>
    <div className="sb-cbtns">
      {row.confirm_state === "unconfirmed" ? <button type="button" className="sb-btn-small" disabled={busy} data-agent-action-id={idFor(SB_IDS.calRowConfirm, row.event_id)} data-agent-effect-class="reversible_state_change"
        onClick={(event) => { event.stopPropagation(); onConfirm(); }}>Confirm</button> : null}
      <button type="button" className="sb-btn-small" data-agent-action-id={idFor(SB_IDS.calRow, row.event_id)} data-agent-effect-class="read_only"
        onClick={(event) => { event.stopPropagation(); onOpen(); }}>Open</button>
    </div>
  </div>;
}

type TileView = { state: "pending" } | TileOutcome;

/** A 56 px tile of the gallery's loader; it registers with the settle signal once its full row (the media path) is known. */
function RowTile({ tile, item, loader, registry }: { tile: EventTile; item: GalleryItem | undefined; loader: TileLoader; registry: GalleryTilesRegistry }) {
  const ref = useRef<HTMLSpanElement>(null);
  const [view, setView] = useState<TileView>({ state: "pending" });
  const handle = useRef<ReturnType<GalleryTilesRegistry["register"]> | null>(null);
  const path = item?.media_path ?? null;
  useEffect(() => {
    if (path === null) return;
    const entry = registry.register(ref.current);
    handle.current = entry;
    if (tile.kind !== "picture" && tile.kind !== "image" && tile.kind !== "video") {
      setView({ state: "no_preview" });
      entry.setState("no_preview");
      return () => { handle.current = null; entry.unregister(); };
    }
    setView({ state: "pending" });
    const request = loader.request({ itemId: tile.item_id, mediaPath: path, priority: "view", display: true }, (outcome) => {
      setView(outcome);
      if (outcome.state !== "loaded") entry.setState(outcome.state);
    });
    return () => { handle.current = null; request.release(); entry.unregister(); };
  }, [tile.item_id, tile.kind, path, loader, registry]);
  const length = tile.kind === "video" ? durationText(tile.duration_ms) : "";
  return <span ref={ref} className={`sb-ctile${tile.kind === "video" ? " sb-video" : ""}`} aria-hidden="true" data-testid="sb-cal-tile">
    {view.state === "loaded" ? <img src={view.url} alt="" draggable={false} onLoad={() => handle.current?.setState("loaded")} onError={() => { setView({ state: "failed" }); handle.current?.setState("failed"); }} /> : null}
    {length ? <span className="sb-len">{length}</span> : null}
  </span>;
}
