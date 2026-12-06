import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { BulkRunLine, useTagRuns } from "./BulkRunLine";
import type { GalleryState, ViewerState } from "./Gallery";
import { GalleryTile } from "./GalleryTile";
import { SelectionBar, type SelectionAction } from "./SelectionBar";
import { galleryRequest, type GalleryRowsAnswer } from "./galleryCollection";
import { SB_IDS, groupDigits, idFor, mediaKind, setSourcebookCalendarTiles, type GalleryItem } from "./galleryModel";
import { MAX_SELECTION, sourcebookInvoke, sourcebookRequestId, toSourcebookError } from "./sourcebookApi";
import { labelOf } from "./subjectCatalog";
import { tileTagText } from "./tagCatalog";
import {
  NO_EVENT_ROOM,
  UNPLACED_BASIS_WORDS,
  awaitRun,
  dayText,
  itemsWord,
  placeButtonText,
  readUnplacedDays,
  readUnplacedPage,
  setPlacement,
  startSync,
  undoRun,
  type NearestEvent,
  type SyncResult,
  type UnplacedDaysAnswer,
  type UnplacedGroup,
} from "./calendarApi";

/** A status line of the calendar: a sentence, and the Undo of what was just saved when there is one. */
export type CalendarStatus = { text: string; tone: "ok" | "stop" | "info"; undo?: () => Promise<string | void>; code?: string };
export type SetStatus = (status: CalendarStatus | null) => void;

/** Ids per sourcebook.gallery.rows call (the command takes at most 50). */
const FULL_BATCH = 24;
const TILE_REQUEST = galleryRequest("all", "", []);
/** Lean rows the window reads at most for one list of tiles (one event, one day of a book). */
export const TILE_PAGE = 48;

/**
 * WP-0362: lean gallery rows (sourcebook.gallery.page shape) shown as the gallery's own tiles, their full rows read in small
 * batches through sourcebook.gallery.rows for the viewer, and the existing viewer over them (as the Brought in shelf does). The
 * grid registers with the gallery's settle signal while it is mounted on a shown page (VV-0362-TD-047).
 */
export function useItemTiles(g: GalleryState, rows: readonly GalleryItem[], total: number, loading: boolean, error: string | null, visible: boolean, key: string, onMore: () => void) {
  const registry = g.registry;
  const [full, setFull] = useState<ReadonlyMap<string, GalleryItem>>(() => new Map());
  const [fullError, setFullError] = useState<string | null>(null);
  const [viewer, setViewer] = useState<ViewerState | null>(null);
  const [hiddenMarks, setHiddenMarks] = useState<ReadonlyMap<string, boolean>>(() => new Map());
  const requested = useRef(new Set<string>());
  const queue = useRef<string[]>([]);
  const pumping = useRef(false);
  const mounted = useRef(true);
  const rowsRef = useRef(rows);
  rowsRef.current = rows;
  const moreRef = useRef(onMore);
  moreRef.current = onMore;

  useEffect(() => {
    mounted.current = true;
    setSourcebookCalendarTiles(true);
    return () => { mounted.current = false; setSourcebookCalendarTiles(false); };
  }, []);

  const pump = useCallback(async () => {
    if (pumping.current) return;
    pumping.current = true;
    try {
      while (queue.current.length && mounted.current) {
        const ids = queue.current.splice(0, FULL_BATCH);
        try {
          const answer = await sourcebookInvoke<GalleryRowsAnswer>("sourcebook.gallery.rows", { item_ids: ids, query: null, subject_id: null, source_key: null }, { requestId: sourcebookRequestId("sourcebook.gallery.rows", "calendar") });
          if (!mounted.current) return;
          setFull((current) => {
            const next = new Map(current);
            for (const row of answer.rows) next.set(row.id, row);
            return next;
          });
          setFullError(null);
        } catch (failure) {
          for (const id of ids) requested.current.delete(id);
          queue.current = [];
          if (mounted.current) setFullError(toSourcebookError(failure).message);
          return;
        }
      }
    } finally {
      pumping.current = false;
    }
  }, []);
  const requestFull = useCallback((ids: readonly string[], first = false) => {
    const fresh = ids.filter((id) => !requested.current.has(id));
    if (!fresh.length) return;
    for (const id of fresh) requested.current.add(id);
    queue.current = first ? [...fresh, ...queue.current] : [...queue.current, ...fresh];
    void pump();
  }, [pump]);

  useEffect(() => {
    const timer = setTimeout(() => registry.setPage({ mounted: true, visible }), 0);
    return () => { clearTimeout(timer); registry.setPage({ mounted: true, visible: false }); };
  }, [registry, visible]);
  const rowsReady = !loading || error !== null;
  useEffect(() => {
    const timer = setTimeout(() => registry.setRowsReady(rowsReady), 0);
    return () => clearTimeout(timer);
  }, [registry, rowsReady]);
  useEffect(() => { registry.viewChanged(); }, [registry, key]);

  const cleanup = useRef<(() => void) | null>(null);
  const gridRef = useCallback((element: HTMLDivElement | null) => {
    cleanup.current?.();
    cleanup.current = null;
    registry.setGrid(element);
    if (!element) return;
    const onScroll = () => {
      registry.viewChanged();
      if (element.scrollTop + element.clientHeight >= element.scrollHeight - 600) moreRef.current();
    };
    element.addEventListener("scroll", onScroll, { passive: true });
    const Observer = element.ownerDocument.defaultView?.ResizeObserver;
    const observer = Observer ? new Observer(() => registry.recompute()) : null;
    observer?.observe(element);
    cleanup.current = () => { element.removeEventListener("scroll", onScroll); observer?.disconnect(); };
  }, [registry]);

  /** The lean row's marks (sb_event, sb_hidden) stay when the full row has none. */
  const itemAt = useCallback((index: number): GalleryItem | undefined => {
    const lean = rows[index];
    if (!lean) return undefined;
    const fullRow = full.get(lean.id);
    return fullRow ? { ...fullRow, sb_event: fullRow.sb_event ?? lean.sb_event, sb_hidden: fullRow.sb_hidden ?? lean.sb_hidden } : lean;
  }, [rows, full]);
  const ensureFull = useCallback((itemId: string) => requestFull([itemId], true), [requestFull]);
  const ensureIndex = useCallback((index: number) => {
    const row = rowsRef.current[index];
    if (row) requestFull([row.id], true); else moreRef.current();
  }, [requestFull]);
  const kindAt = useCallback((index: number) => { const item = itemAt(index); return item ? mediaKind(item) : undefined; }, [itemAt]);
  const isHidden = useCallback((item: GalleryItem) => hiddenMarks.get(item.id) ?? item.sb_hidden === true, [hiddenMarks]);
  const markHidden = useCallback((itemId: string, hidden: boolean) => setHiddenMarks((current) => new Map(current).set(itemId, hidden)), []);
  const loadedItems = useMemo(() => rows.map((_, index) => itemAt(index)).filter((item): item is GalleryItem => item !== undefined), [rows, itemAt]);
  const tileGallery: GalleryState = {
    ...g,
    request: TILE_REQUEST,
    rows: { ...g.rows, total, loading, error, loadedItems },
    itemAt,
    ensureFull,
    ensureIndex,
    kindAt,
    status: { ...g.status, fullError },
    totalText: groupDigits(total),
    countText: itemsWord(total),
    isHidden,
    markHidden,
    subjectId: null,
    source: null,
    viewer,
    setViewer,
    openViewer: (index: number) => setViewer({ index, slideshow: false }),
    closeViewer: () => setViewer(null),
  };
  return { tileGallery, gridRef, itemAt, viewer, setViewer, isHidden };
}

/** One tile of a calendar list of tiles: the gallery's own tile, with the item's tags, subjects and Hidden mark. */
export function CalendarTile({ g, item, index, onOpen, selecting = false, picked = false, onPick }: {
  g: GalleryState; item: GalleryItem; index: number; onOpen: (index: number) => void; selecting?: boolean; picked?: boolean; onPick?: (itemId: string) => void;
}) {
  return <GalleryTile
    item={item}
    index={index}
    captions={false}
    favourite={g.favourites.has(item.id)}
    hasNote={g.hasNote(item)}
    loader={g.loader}
    registry={g.registry}
    onOpen={onOpen}
    tags={tileTagText(g.catalogState, g.tagsOf(item), g.tagMoreOf(item))}
    selecting={selecting}
    picked={picked}
    onPick={onPick}
    who={g.whoOf(item)}
    hiddenEverywhere={g.isHidden(item)}
  />;
}

type DayTiles = { rows: GalleryItem[]; next: unknown; loading: boolean; error: string | null };
const groupKey = (group: Pick<UnplacedGroup, "day" | "basis">) => `${group.day}.${group.basis}`;
/** Groups whose first tiles are read at once; the next groups load as the shelf is scrolled to its end. */
const GROUPS_AHEAD = 6;

/** "Sun 30 Nov 2025 · 14 items · uploaded" (the items may be videos and pictures; the answer counts items). */
export function unplacedHead(group: Pick<UnplacedGroup, "day" | "basis" | "items">): string[] {
  return [dayText(group.day), itemsWord(group.items), UNPLACED_BASIS_WORDS[group.basis] ?? group.basis];
}

/** "2,051 of Summer’s 2,629 items have no upload date; …" (mock-up state unplaced). */
export function undatedSentence(answer: UnplacedDaysAnswer, name: string, total: number | null): string {
  const undated = answer.groups.filter((group) => group.basis !== "uploaded").reduce((sum, group) => sum + group.items, 0);
  const of = total !== null && total >= undated ? ` of ${name}’s ${groupDigits(total)}` : "";
  return `${groupDigits(undated)}${of} items have no upload date; they are grouped here by the date in their title or the day they were downloaded and are never placed by themselves.`;
}
/** The nearest events of one group as the mock-up words them: "MMA red carpet (Sun 30 Nov 2025, confirmed)". */
export const nearestText = (event: NearestEvent) => `(${event.day_text}, ${event.confirm_state})`;

/**
 * WP-0362 "No event yet" on the Calendar (VV-0362-POLICY-034, TD-032; mock-up state unplaced): the chosen subject's book items with
 * no confirmed or by-date placement, grouped by day newest first under sticky headers ("Sun 30 Nov 2025 · 14 items · uploaded")
 * with Select this day (the existing selection bar, at most 2,000), the nearest events (at most two) and one button each: "Place 14
 * on MMA red carpet" or "Confirm and place 14 on Airport" (sourcebook.calendar.placement.set place with book_day; Undo). The first
 * line also holds Check placements (sourcebook.calendar.sync, decision s0-gaps 8).
 */
export function UnplacedShelf({ gallery: g, subjectId, visible, renderViewer, setStatus, refreshKey = 0 }: {
  gallery: GalleryState;
  subjectId: string;
  visible: boolean;
  renderViewer: (gallery: GalleryState, scope: string) => ReactNode;
  setStatus: SetStatus;
  refreshKey?: number;
}) {
  const [tick, setTick] = useState(0);
  const key = `${subjectId}|${refreshKey}|${tick}`;
  const [days, setDays] = useState<{ key: string; answer: UnplacedDaysAnswer | null; error: string | null }>({ key: "", answer: null, error: null });
  const [tiles, setTiles] = useState<ReadonlyMap<string, DayTiles>>(() => new Map());
  const [shown, setShown] = useState(GROUPS_AHEAD);
  const [picked, setPicked] = useState<ReadonlySet<string>>(() => new Set());
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [syncing, setSyncing] = useState(false);
  const mounted = useRef(true);
  const tilesRef = useRef(tiles);
  tilesRef.current = tiles;
  const keyRef = useRef(key);
  keyRef.current = key;
  const loadingGroups = useRef(new Set<string>());
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);

  useEffect(() => {
    if (!visible) return;
    let live = true;
    setTiles(new Map());
    tilesRef.current = new Map();
    loadingGroups.current.clear();
    setShown(GROUPS_AHEAD);
    readUnplacedDays(subjectId)
      .then((answer) => { if (live) setDays({ key, answer, error: null }); })
      .catch((error) => { if (live) setDays({ key, answer: null, error: toSourcebookError(error).message }); });
    return () => { live = false; };
  }, [key, visible]);

  const answer = days.key === key ? days.answer : null;
  const groups = answer?.groups ?? [];

  const loadGroup = useCallback(async (group: UnplacedGroup, more: boolean) => {
    const id = groupKey(group);
    const entry = tilesRef.current.get(id);
    if (loadingGroups.current.has(id) || (!more && entry) || (more && (!entry || entry.next === null))) return;
    loadingGroups.current.add(id);
    const at = keyRef.current;
    const cursor = more && entry ? entry.next : null;
    const before = more && entry ? entry.rows : [];
    setTiles((current) => new Map(current).set(id, { rows: before, next: cursor, loading: true, error: null }));
    try {
      const page = await readUnplacedPage({ subject_id: subjectId, day: group.day, basis: group.basis, cursor, limit: TILE_PAGE });
      if (!mounted.current || keyRef.current !== at) return;
      setTiles((current) => new Map(current).set(id, { rows: [...before, ...page.rows.filter((row) => !before.some((seen) => seen.id === row.id))], next: page.next ?? null, loading: false, error: null }));
    } catch (error) {
      if (mounted.current && keyRef.current === at) setTiles((current) => new Map(current).set(id, { rows: before, next: cursor, loading: false, error: toSourcebookError(error).message }));
    } finally {
      loadingGroups.current.delete(id);
    }
  }, [subjectId]);

  useEffect(() => {
    if (!visible) return;
    for (const group of groups.slice(0, shown)) void loadGroup(group, false);
  }, [groups, shown, visible, loadGroup]);

  // The viewer walks the tiles shown, group after group.
  const flat = useMemo(() => groups.flatMap((group) => tiles.get(groupKey(group))?.rows ?? []), [groups, tiles]);
  const loadingAny = !answer || [...tiles.values()].some((entry) => entry.loading);
  const tileState = useItemTiles(g, flat, flat.length, loadingAny && !days.error, days.error, visible, key, () => setShown((value) => Math.min(groups.length, value + GROUPS_AHEAD)));

  const runs = useTagRuns(TILE_REQUEST, g.catalogState, (what) => {
    if (what.hidden) setPicked(new Set());
    void g.catalog.refresh();
    void g.subjects.refresh();
    if (what.hidden) setTick((value) => value + 1);
  }, undefined, g.subjectsState);

  const togglePick = (itemId: string) => {
    if (!picked.has(itemId) && picked.size >= MAX_SELECTION) { setNotice(`You can pick at most ${groupDigits(MAX_SELECTION)} items.`); return; }
    setPicked((current) => { const next = new Set(current); if (next.has(itemId)) next.delete(itemId); else next.add(itemId); return next; });
  };

  /** Every item of the day and basis, read from the backend (not only the tiles on screen; at most 2,000). */
  async function selectDay(group: UnplacedGroup) {
    setBusy(`select.${groupKey(group)}`);
    setNotice("");
    try {
      const ids: string[] = [];
      let cursor: unknown = null;
      for (let page = 0; page < 50; page += 1) {
        const answerPage = await readUnplacedPage({ subject_id: subjectId, day: group.day, basis: group.basis, cursor, limit: 100 });
        ids.push(...answerPage.rows.map((row) => row.id));
        cursor = answerPage.next ?? null;
        if (cursor === null || ids.length >= MAX_SELECTION) break;
      }
      if (!mounted.current) return;
      const next = new Set(picked);
      let over = cursor !== null;
      for (const id of ids) {
        if (next.has(id)) continue;
        if (next.size >= MAX_SELECTION) { over = true; break; }
        next.add(id);
      }
      if (over) setNotice(`You can pick at most ${groupDigits(MAX_SELECTION)} items.`);
      setPicked(next);
    } catch (error) {
      if (mounted.current) setNotice(`Could not select the day: ${toSourcebookError(error).message}`);
    } finally {
      if (mounted.current) setBusy(null);
    }
  }

  async function place(group: UnplacedGroup, event: NearestEvent) {
    const confirmed = event.confirm_state === "confirmed";
    setBusy(`place.${groupKey(group)}.${event.event_id}`);
    try {
      const answerPlace = await setPlacement({ event_id: event.event_id, action: "place", book_day: { subject_id: subjectId, day: group.day, basis: group.basis }, confirm_event: !confirmed });
      const runId = answerPlace.run_id;
      setStatus({
        text: `Saved: placed ${itemsWord(answerPlace.changed)} on ${event.name}${answerPlace.event_confirmed ? " and confirmed it" : ""}.`,
        tone: "ok",
        undo: runId ? async () => { await undoRun(runId); setTick((value) => value + 1); return "Undone."; } : undefined,
      });
      // placement.set is one save; its run_id is the Undo handle, not a run to poll (decision mt04-points; D6).
      setTick((value) => value + 1);
    } catch (error) {
      const failure = toSourcebookError(error);
      setStatus({ text: failure.message, tone: "stop", code: failure.code });
    } finally {
      if (mounted.current) setBusy(null);
    }
  }

  async function checkPlacements() {
    setSyncing(true);
    try {
      const started = await startSync(subjectId);
      const done = await awaitRun<SyncResult>(started.run_id);
      const report = done.report;
      setStatus({ text: report ? `Placements checked: ${groupDigits(report.added)} added by date, ${groupDigits(report.withdrawn)} withdrawn, ${groupDigits(report.unchanged)} unchanged.` : "Placements checked.", tone: "ok" });
      setTick((value) => value + 1);
    } catch (error) {
      const failure = toSourcebookError(error);
      setStatus({ text: failure.message, tone: "stop", code: failure.code });
    } finally {
      if (mounted.current) setSyncing(false);
    }
  }

  const onSelection = (action: SelectionAction) => {
    const ids = [...picked];
    if (action === "hide") { void runs.hide(ids); return; }
    if (action === "book_add") { runs.askBook({ book: "book_add", target: { kind: "selection", ids }, subjectId: null }); return; }
    if (action === "book_remove" || action === "book_hide" || action === "book_show") return;
    runs.ask({ action: action === "untag" || action === "album_remove" ? "unlink" : "link", tagKind: action === "album_add" || action === "album_remove" ? "album" : "tag", target: { kind: "selection", ids } });
  };

  const name = labelOf(g.subjectsState, subjectId) || "this subject";
  const total = g.subjectsState.subjects.find((entry) => entry.subject_id === subjectId)?.items ?? null;
  let flatIndex = 0;
  const current = tileState.viewer ? flat[tileState.viewer.index] : undefined;
  const currentGroup = current ? groups.find((group) => tiles.get(groupKey(group))?.rows.some((row) => row.id === current.id)) : undefined;
  const scope = `No event yet · ${name}${currentGroup ? ` · ${dayText(currentGroup.day)}` : ""}`;
  return <>
    {picked.size > 0 ? <SelectionBar count={picked.size} busy={runs.running} onAction={onSelection} onClear={() => setPicked(new Set())} /> : null}
    <BulkRunLine runs={runs} catalog={g.catalogState} subjects={g.subjectsState} />
    {notice ? <p className="sb-notice" role="status">{notice}</p> : null}
    <div className="sb-cshelf" ref={tileState.gridRef} role="region" aria-label="No event yet" data-agent-scroll-region="true" data-testid="sb-cal-unplaced">
      <div className="sb-cheld" data-testid="sb-cal-unplaced-held">
        <span>{answer ? undatedSentence(answer, name, total) : days.error ? `Could not read No event yet: ${days.error}` : "Loading…"}</span>
        {answer?.over_limit ? <span className="sb-warn">More than 20,000 items: this view stops there.</span> : null}
        <button type="button" className="sb-btn-small" disabled={syncing} data-agent-action-id={SB_IDS.calSync} data-agent-effect-class="reversible_state_change" onClick={() => void checkPlacements()}>{syncing ? "Checking…" : "Check placements"}</button>
      </div>
      {groups.map((group, groupIndex) => {
        const entry = tiles.get(groupKey(group));
        const sameDayBefore = groups.slice(0, groupIndex).filter((other) => other.day === group.day).reduce((sum, other) => sum + Math.min(2, other.nearest.length), 0);
        const head = unplacedHead(group);
        return <section key={groupKey(group)} className="sb-dayblock" aria-label={`${head[0]}, ${head[2]}`}>
          <div className="sb-dayhead sb-cdayhead" role="heading" aria-level={3} data-testid={`sb-unplaced-group-${group.day}-${group.basis}`}>
            <span className="sb-dayname">{head[0]}</span><span className="sb-sep">·</span><span>{head[1]}</span><span className="sb-sep">·</span><span className="sb-basis">{head[2]}</span>
            <button type="button" className="sb-btn-small" disabled={busy !== null} data-agent-action-id={idFor(SB_IDS.unplacedDay, `${group.day}-${group.basis}`)} data-agent-effect-class="read_only" onClick={() => void selectDay(group)}>Select this day</button>
            <span className="sb-nearline">
              <span className="sb-muted">Nearest:</span>
              {group.nearest.length ? group.nearest.slice(0, 2).map((event, at) => <span key={event.event_id} className="sb-nearevent">
                <span>{event.name}</span> <span className={event.confirm_state === "confirmed" ? "sb-muted" : "sb-warn"}>{nearestText(event)}</span>
                <button type="button" className="sb-btn-small" disabled={busy !== null} data-agent-action-id={idFor(SB_IDS.unplacedPlace, `${group.day}-${sameDayBefore + at + 1}`)} data-agent-effect-class="reversible_state_change"
                  onClick={() => void place(group, event)}>{placeButtonText(group.items, event.name, event.confirm_state === "confirmed")}</button>
              </span>) : <span className="sb-muted">{NO_EVENT_ROOM}</span>}
            </span>
          </div>
          <div className="sb-shelfgrid">
            {(entry?.rows ?? []).map((row) => {
              const index = flatIndex;
              flatIndex += 1;
              const item = tileState.itemAt(index) ?? row;
              return <CalendarTile key={row.id} g={tileState.tileGallery} item={item} index={index} onOpen={tileState.tileGallery.openViewer} selecting={picked.size > 0} picked={picked.has(row.id)} onPick={togglePick} />;
            })}
          </div>
          {entry?.error ? <p className="sb-notice" role="alert">Could not read this day: {entry.error}</p> : null}
          {entry && entry.next !== null && !entry.loading ? <p className="sb-notice"><span className="sb-muted">{itemsWord(Math.max(0, group.items - entry.rows.length))} more on this day</span>
            <button type="button" className="sb-btn-small" data-agent-action-id={idFor(SB_IDS.unplacedMore, `${group.day}-${group.basis}`)} data-agent-effect-class="read_only" onClick={() => void loadGroup(group, true)}>Show more</button></p> : null}
        </section>;
      })}
      {answer && !groups.length ? <p className="sb-notice">Every item of this book sits on an event.</p> : null}
    </div>
    {tileState.viewer && visible ? renderViewer(tileState.tileGallery, scope) : null}
  </>;
}
