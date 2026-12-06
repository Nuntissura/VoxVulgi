import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { BulkRunLine, useTagRuns } from "./BulkRunLine";
import type { GalleryState, ViewerState } from "./Gallery";
import { GalleryTile } from "./GalleryTile";
import { SelectionBar, type SelectionAction } from "./SelectionBar";
import { galleryRequest, type GalleryRowsAnswer } from "./galleryCollection";
import { SB_IDS, groupDigits, idFor, mediaKind, setSourcebookShelf, type GalleryItem } from "./galleryModel";
import { MAX_SELECTION, sourcebookInvoke, sourcebookRequestId, toSourcebookError } from "./sourcebookApi";
import { tileTagText } from "./tagCatalog";
import { placeButtonText, readNearest, setPlacement, undoRun, type NearestEvent } from "./calendarApi";
import {
  LANE_WORDS,
  SHELF_DAY_LIMIT,
  SHELF_PAGE_LIMIT,
  claimDayText,
  picturesText,
  readShelfDays,
  readShelfPage,
  type AdoptBatch,
  type AdoptLane,
  type ShelfCursor,
  type ShelfDaysAnswer,
  type ShelfRow,
} from "./adoptApi";

/**
 * WP-0365 "No event yet" shelf (VV-0365-POLICY-025 to 027, TD-033, TD-039): one batch's pictures as the gallery's own
 * tiles, newest claimed day first, under a sticky header per day ("Sat 4 Apr 2026 · 37 pictures · date from the old
 * list") and a last group "No date · 512"; the lane switch Kept | Small | Your rejects; "Select this day" puts every
 * picture of that day (read through sourcebook.adopt.page with the day, not only the ones on screen; at most 2,000) into
 * the existing selection bar. Tiles register with the gallery's settle signal; the viewer is the existing one. WP-0362
 * (VV-0362-POLICY-035, TD-032): each dated header also shows its nearest events (sourcebook.calendar.nearest) with one button each,
 * "Place 37 on …" or "Confirm and place 37 on …" (sourcebook.calendar.placement.set place with batch_day; Undo).
 */
export const SHELF_LANES: readonly AdoptLane[] = ["kept", "small", "rejects"];
/** Ids per sourcebook.gallery.rows call (the command takes at most 50). */
const FULL_BATCH = 24;
/** The next page loads when the shelf is scrolled within this many pixels of its end. */
const LOAD_AHEAD_PX = 600;
/** Pages read for one day before Select this day stops (400 rows each; more than MAX_SELECTION). */
const DAY_PAGES_MAX = 8;
const SHELF_REQUEST = galleryRequest("all", "", []);

type Loaded = { key: string; rows: ShelfRow[]; cursor: ShelfCursor | null; more: boolean; loading: boolean; error: string | null };
type Days = { key: string; answer: ShelfDaysAnswer | null; error: string | null };
export type DayGroup = { day: number; rows: Array<{ row: ShelfRow; index: number }> };

/** Consecutive rows of one claimed day form a group, in the order the page walk answered them (newest day first, No date last). */
export function groupByDay(rows: readonly ShelfRow[]): DayGroup[] {
  const groups: DayGroup[] = [];
  rows.forEach((row, index) => {
    const day = row.claim_day > 0 ? row.claim_day : 0;
    const last = groups[groups.length - 1];
    if (last && last.day === day) last.rows.push({ row, index });
    else groups.push({ day, rows: [{ row, index }] });
  });
  return groups;
}

/** "4,105 pictures · 186 days · newest first"; "543 pictures, hidden everywhere · newest first"; "2,100 pictures so far · newest first". */
export function shelfCountText(lane: AdoptLane, answer: ShelfDaysAnswer | null, running: boolean): string {
  if (!answer) return "Loading…";
  const pictures = picturesText(answer.total);
  if (running) return `${pictures} so far · newest first`;
  if (lane === "rejects") return `${pictures}, hidden everywhere · newest first`;
  const dated = answer.days.filter((entry) => entry.day > 0).length;
  return `${pictures} · ${groupDigits(dated)} ${dated === 1 ? "day" : "days"} · newest first`;
}

export function NoEventYetShelf({ gallery: g, batch, running, visible, refreshKey, countsKey, onShowGallery, renderViewer }: {
  gallery: GalleryState;
  batch: AdoptBatch;
  running: boolean;
  visible: boolean;
  /** Rises when the shelf must read again from its start (a bring-in ended). */
  refreshKey: number;
  /** Rises while a bring-in runs: only the day counts are read again. */
  countsKey: number;
  onShowGallery: () => void;
  renderViewer: (gallery: GalleryState, scope: string) => ReactNode;
}) {
  const registry = g.registry;
  const [lane, setLane] = useState<AdoptLane>("kept");
  const [reloadTick, setReloadTick] = useState(0);
  const key = `${batch.batch_id}|${lane}|${refreshKey}|${reloadTick}`;
  const [loaded, setLoaded] = useState<Loaded>({ key: "", rows: [], cursor: null, more: false, loading: true, error: null });
  const [days, setDays] = useState<Days>({ key: "", answer: null, error: null });
  const [full, setFull] = useState<ReadonlyMap<string, GalleryItem>>(() => new Map());
  const [fullError, setFullError] = useState<string | null>(null);
  const [picked, setPicked] = useState<ReadonlySet<string>>(() => new Set());
  const [viewer, setViewer] = useState<ViewerState | null>(null);
  const [hiddenMarks, setHiddenMarks] = useState<ReadonlyMap<string, boolean>>(() => new Map());
  const [notice, setNotice] = useState("");
  const [selectingDay, setSelectingDay] = useState<number | null>(null);
  const [nearest, setNearest] = useState<{ key: string; days: Record<string, NearestEvent[]> }>({ key: "", days: {} });
  const [placed, setPlaced] = useState<{ text: string; ok: boolean; runId: string | null } | null>(null);
  const [placing, setPlacing] = useState(false);
  const keyRef = useRef(key);
  keyRef.current = key;
  const loadedRef = useRef(loaded);
  loadedRef.current = loaded;
  const pickedRef = useRef(picked);
  pickedRef.current = picked;
  const loadingMore = useRef(false);
  const mounted = useRef(true);
  const requested = useRef(new Set<string>());
  const queue = useRef<string[]>([]);
  const pumping = useRef(false);

  useEffect(() => {
    mounted.current = true;
    setSourcebookShelf(true);
    return () => { mounted.current = false; setSourcebookShelf(false); };
  }, []);

  // The first page and the day counts of the batch and lane; a new key starts the shelf again from its start.
  useEffect(() => {
    if (!visible) return;
    let live = true;
    const batchId = batch.batch_id;
    setLoaded({ key, rows: [], cursor: null, more: false, loading: true, error: null });
    readShelfDays(batchId, lane)
      .then((answer) => { if (live) setDays({ key, answer, error: null }); })
      .catch((error) => { if (live) setDays({ key, answer: null, error: toSourcebookError(error).message }); });
    readShelfPage({ batch_id: batchId, lane, day: null, cursor: null, limit: SHELF_PAGE_LIMIT })
      .then((answer) => { if (live) setLoaded({ key, rows: answer.rows, cursor: answer.next_cursor, more: answer.next_cursor !== null, loading: false, error: null }); })
      .catch((error) => { if (live) setLoaded({ key, rows: [], cursor: null, more: false, loading: false, error: toSourcebookError(error).message }); });
    return () => { live = false; };
  }, [key, visible]);

  // While a bring-in runs, the day counts follow it; the rows stay where the operator is.
  useEffect(() => {
    if (!visible || countsKey === 0) return;
    let live = true;
    const current = keyRef.current;
    readShelfDays(batch.batch_id, lane)
      .then((answer) => { if (live && keyRef.current === current) setDays({ key: current, answer, error: null }); })
      .catch(() => undefined);
    return () => { live = false; };
  }, [countsKey]);

  const loadMore = useCallback(async () => {
    const current = loadedRef.current;
    if (loadingMore.current || current.loading || !current.more || !current.cursor || current.key !== keyRef.current) return;
    loadingMore.current = true;
    try {
      const answer = await readShelfPage({ batch_id: batch.batch_id, lane, day: null, cursor: current.cursor, limit: SHELF_PAGE_LIMIT });
      if (!mounted.current) return;
      setLoaded((now) => {
        if (now.key !== current.key) return now;
        const seen = new Set(now.rows.map((row) => row.item_id));
        return { ...now, rows: [...now.rows, ...answer.rows.filter((row) => !seen.has(row.item_id))], cursor: answer.next_cursor, more: answer.next_cursor !== null };
      });
    } catch (error) {
      if (mounted.current) setLoaded((now) => (now.key === current.key ? { ...now, error: toSourcebookError(error).message } : now));
    } finally {
      loadingMore.current = false;
    }
  }, [batch.batch_id, lane]);

  // Full rows (the engine's hydrated row: media path, title, size) for the tiles and the viewer, FULL_BATCH ids per call.
  const pump = useCallback(async () => {
    if (pumping.current) return;
    pumping.current = true;
    try {
      while (queue.current.length && mounted.current) {
        const ids = queue.current.splice(0, FULL_BATCH);
        try {
          const answer = await sourcebookInvoke<GalleryRowsAnswer>("sourcebook.gallery.rows", { item_ids: ids, query: null, subject_id: null, source_key: null }, { requestId: sourcebookRequestId("sourcebook.gallery.rows", "brought_in") });
          if (!mounted.current) return;
          setFull((current) => {
            const next = new Map(current);
            for (const row of answer.rows) next.set(row.id, row);
            return next;
          });
          setFullError(null);
        } catch (error) {
          for (const id of ids) requested.current.delete(id);
          queue.current = [];
          if (mounted.current) setFullError(toSourcebookError(error).message);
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
  useEffect(() => { if (visible) requestFull(loaded.rows.map((row) => row.item_id)); }, [loaded.rows, visible, requestFull]);

  // The gallery's settle signal (WP-0357): this shelf is the visible tile grid while it is mounted on a shown page. The page
  // flag is set after the gallery hook's own effect of the same commit, which turns the hidden gallery off.
  useEffect(() => {
    const timer = setTimeout(() => registry.setPage({ mounted: true, visible }), 0);
    return () => { clearTimeout(timer); registry.setPage({ mounted: true, visible: false }); };
  }, [registry, visible]);
  const firstScreen = loaded.rows.slice(0, FULL_BATCH);
  const rowsReady = loaded.key === key && !loaded.loading && (loaded.error !== null || fullError !== null || firstScreen.every((row) => full.has(row.item_id)));
  useEffect(() => {
    const timer = setTimeout(() => registry.setRowsReady(rowsReady), 0);
    return () => clearTimeout(timer);
  }, [registry, rowsReady]);
  useEffect(() => { registry.viewChanged(); }, [registry, key]);

  const scrollCleanup = useRef<(() => void) | null>(null);
  const shelfRef = useCallback((element: HTMLDivElement | null) => {
    scrollCleanup.current?.();
    scrollCleanup.current = null;
    registry.setGrid(element);
    if (!element) return;
    const onScroll = () => {
      registry.viewChanged();
      if (element.scrollTop + element.clientHeight >= element.scrollHeight - LOAD_AHEAD_PX) void loadMoreRef.current();
    };
    element.addEventListener("scroll", onScroll, { passive: true });
    const Observer = element.ownerDocument.defaultView?.ResizeObserver;
    const observer = Observer ? new Observer(() => registry.recompute()) : null;
    observer?.observe(element);
    scrollCleanup.current = () => {
      element.removeEventListener("scroll", onScroll);
      observer?.disconnect();
    };
  }, [registry]);
  const loadMoreRef = useRef(loadMore);
  loadMoreRef.current = loadMore;

  const rows = loaded.key === key ? loaded.rows : [];
  const answer = days.key === key ? days.answer : null;
  const total = Math.max(answer?.total ?? 0, rows.length);
  const counts = useMemo(() => new Map((answer?.days ?? []).map((entry) => [entry.day > 0 ? entry.day : 0, entry.count])), [answer]);
  const groups = useMemo(() => groupByDay(rows), [rows]);
  // WP-0362: the nearest events of the dated days shown (at most 400 a call); a backend without the calendar shows none.
  const shownDays = groups.map((group) => group.day).filter((day) => day > 0).slice(0, 400).join(",");
  useEffect(() => {
    if (!visible || !shownDays) return;
    let live = true;
    readNearest(null, shownDays.split(",").map(Number), "brought_in")
      .then((answer) => { if (live) setNearest({ key, days: answer.days ?? {} }); })
      .catch(() => undefined);
    return () => { live = false; };
  }, [shownDays, key, visible]);
  const nearestOf = (day: number) => (nearest.key === key ? nearest.days[String(day)] ?? [] : []).slice(0, 2);

  async function placeDay(day: number, event: NearestEvent) {
    setPlacing(true);
    try {
      const answer = await setPlacement({ event_id: event.event_id, action: "place", batch_day: { batch_id: batch.batch_id, lane, day }, confirm_event: event.confirm_state !== "confirmed" }, "brought_in");
      setPlaced({ ok: true, runId: answer.run_id, text: `Saved: ${picturesText(answer.changed)} placed on ${event.name}${answer.event_confirmed ? ", now confirmed" : ""}.` });
      setReloadTick((value) => value + 1);
    } catch (error) {
      setPlaced({ ok: false, runId: null, text: toSourcebookError(error).message });
    } finally {
      setPlacing(false);
    }
  }
  async function undoPlace(runId: string) {
    setPlaced(null);
    try {
      await undoRun(runId, "brought_in");
      setPlaced({ ok: true, runId: null, text: "Undone." });
      setReloadTick((value) => value + 1);
    } catch (error) {
      setPlaced({ ok: false, runId: null, text: toSourcebookError(error).message });
    }
  }
  const rowById = useMemo(() => new Map(rows.map((row) => [row.item_id, row])), [rows]);

  const runs = useTagRuns(SHELF_REQUEST, g.catalogState, (what) => {
    if (what.hidden) setPicked(new Set());
    setHiddenMarks(new Map());
    void g.catalog.refresh();
    void g.subjects.refresh();
    if (what.hidden) setReloadTick((value) => value + 1);
  }, undefined, g.subjectsState);

  const chooseLane = (next: AdoptLane) => {
    if (next === lane) return;
    setNotice("");
    setPicked(new Set());
    setViewer(null);
    setLane(next);
  };

  const togglePick = (itemId: string) => {
    if (!pickedRef.current.has(itemId) && pickedRef.current.size >= MAX_SELECTION) { setNotice(`You can pick at most ${groupDigits(MAX_SELECTION)} items.`); return; }
    setPicked((current) => {
      const next = new Set(current);
      if (next.has(itemId)) next.delete(itemId); else next.add(itemId);
      return next;
    });
  };

  /** Every picture of the day in this lane, read from the backend (VV-0360-POLICY-008: at most 2,000 picked). */
  async function selectDay(day: number) {
    setSelectingDay(day);
    setNotice("");
    try {
      const ids: string[] = [];
      let cursor: ShelfCursor | null = null;
      for (let page = 0; page < DAY_PAGES_MAX; page += 1) {
        const answer = await readShelfPage({ batch_id: batch.batch_id, lane, day, cursor, limit: SHELF_DAY_LIMIT });
        ids.push(...answer.rows.map((row) => row.item_id));
        cursor = answer.next_cursor;
        if (!cursor || ids.length >= MAX_SELECTION) break;
      }
      if (!mounted.current) return;
      const next = new Set(pickedRef.current);
      let over = false;
      for (const id of ids) {
        if (next.has(id)) continue;
        if (next.size >= MAX_SELECTION) { over = true; break; }
        next.add(id);
      }
      if (over || cursor) setNotice(`You can pick at most ${groupDigits(MAX_SELECTION)} items.`);
      setPicked(next);
    } catch (error) {
      if (mounted.current) setNotice(`Could not select the day: ${toSourcebookError(error).message}`);
    } finally {
      if (mounted.current) setSelectingDay(null);
    }
  }

  const onSelection = (action: SelectionAction) => {
    const ids = [...picked];
    if (action === "hide") { void runs.hide(ids); return; }
    if (action === "book_add") { runs.askBook({ book: "book_add", target: { kind: "selection", ids }, subjectId: null }); return; }
    if (action === "book_remove" || action === "book_hide" || action === "book_show") return;
    runs.ask({ action: action === "untag" || action === "album_remove" ? "unlink" : "link", tagKind: action === "album_add" || action === "album_remove" ? "album" : "tag", target: { kind: "selection", ids } });
  };

  // The viewer: the existing component over this shelf's rows (SourcebookPage mounts it into the app shell).
  const itemAt = useCallback((index: number): GalleryItem | undefined => {
    const row = rows[index];
    return row ? full.get(row.item_id) : undefined;
  }, [rows, full]);
  const ensureIndex = useCallback((index: number) => {
    const row = loadedRef.current.rows[index];
    if (row) requestFull([row.item_id], true);
    else void loadMoreRef.current();
  }, [requestFull]);
  const ensureFull = useCallback((itemId: string) => requestFull([itemId], true), [requestFull]);
  const kindAt = useCallback((index: number) => {
    const item = itemAt(index);
    return item ? mediaKind(item) : undefined;
  }, [itemAt]);
  const isHidden = useCallback((item: GalleryItem) => hiddenMarks.get(item.id) ?? rowById.get(item.id)?.hidden ?? item.sb_hidden === true, [hiddenMarks, rowById]);
  const markHidden = useCallback((itemId: string, hidden: boolean) => setHiddenMarks((current) => new Map(current).set(itemId, hidden)), []);
  const closeViewer = useCallback(() => setViewer(null), []);
  const openViewer = useCallback((index: number) => setViewer({ index, slideshow: false }), []);
  const loadedFull = useMemo(() => rows.map((row) => full.get(row.item_id)).filter((item): item is GalleryItem => item !== undefined), [rows, full]);
  const shelfGallery: GalleryState = {
    ...g,
    request: SHELF_REQUEST,
    rows: { ...g.rows, total, loading: loaded.loading, error: loaded.error, loadedItems: loadedFull },
    itemAt,
    ensureFull,
    ensureIndex,
    kindAt,
    status: { ...g.status, fullError },
    totalText: groupDigits(total),
    countText: picturesText(total),
    isHidden,
    markHidden,
    subjectId: null,
    source: null,
    viewer,
    setViewer,
    openViewer,
    closeViewer,
    showSource: (sourceKey: string, label: string) => { setViewer(null); g.showSource(sourceKey, label); onShowGallery(); },
  };
  const current = viewer ? rows[viewer.index] : undefined;
  const scope = `No event yet · ${LANE_WORDS[lane]}${current ? ` · ${current.claim_day > 0 ? claimDayText(current.claim_day, true) : "No date"}` : ""}`;

  const error = loaded.key === key ? loaded.error : null;
  const empty = loaded.key === key && !loaded.loading && !error && rows.length === 0;
  // A tile's existing Hidden mark shows only with inBook; with no book row on a shelf item it reads "Hidden everywhere".
  return <>
    <div className="sb-shelfhead">
      <span className="sb-shelftitle">No event yet</span>
      <div className="sb-seg" role="group" aria-label="Folder">
        {SHELF_LANES.map((entry) => <button key={entry} type="button" aria-pressed={lane === entry} data-agent-action-id={idFor(SB_IDS.shelfLane, entry)} data-agent-effect-class="read_only" onClick={() => chooseLane(entry)}>{LANE_WORDS[entry]}</button>)}
      </div>
      <span className="sb-muted" role="status" data-testid="sb-shelf-count">{days.error && !answer ? `Could not read the days: ${days.error}` : shelfCountText(lane, answer, running)}</span>
    </div>
    {picked.size > 0 ? <SelectionBar count={picked.size} busy={runs.running} onAction={onSelection} onClear={() => setPicked(new Set())} /> : null}
    <BulkRunLine runs={runs} catalog={g.catalogState} subjects={g.subjectsState} />
    {notice ? <p className="sb-notice" role="status">{notice}</p> : null}
    {placed ? <p className={`sb-notice ${placed.ok ? "" : "sb-say sb-say-stop"}`} role={placed.ok ? "status" : "alert"} data-testid="sb-shelf-placed">{placed.text}
      {placed.runId ? <> <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.statusUndo} data-agent-effect-class="reversible_state_change" onClick={() => void undoPlace(placed.runId!)}>Undo</button></> : null}</p> : null}
    {error ? <p className="sb-notice" role="alert">Could not read the shelf: {error}</p> : null}
    <div className="sb-shelf" ref={shelfRef} role="region" aria-label="No event yet" data-agent-scroll-region="true" data-testid="sb-shelf" data-total-count={total} data-rendered-count={rows.length} data-lane={lane}>
      {groups.map((group) => {
        const count = counts.get(group.day) ?? (group.day === 0 ? answer?.undated : undefined) ?? group.rows.length;
        const dayId = String(group.day);
        return <section key={group.day} className="sb-dayblock" aria-label={group.day ? claimDayText(group.day, true) : "No date"}>
          <div className="sb-dayhead" role="heading" aria-level={3} data-agent-action-id={idFor(SB_IDS.shelfDay, dayId)} data-agent-effect-class="read_only" data-testid={`sb-shelf-day-${dayId}`}>
            {group.day
              ? <><span className="sb-dayname">{claimDayText(group.day, true)}</span><span className="sb-sep">·</span><span>{picturesText(count)}</span><span className="sb-sep">·</span><span className="sb-basis">date from the old list</span></>
              : <><span className="sb-dayname">No date</span><span className="sb-sep">·</span><span>{groupDigits(count)}</span></>}
            <button type="button" className="sb-btn-small" disabled={selectingDay !== null} data-agent-action-id={idFor(SB_IDS.shelfSelectDay, dayId)} data-agent-effect-class="read_only" onClick={() => void selectDay(group.day)}>Select this day</button>
            {group.day && nearestOf(group.day).length ? <span className="sb-nearline" data-testid={`sb-shelf-nearest-${dayId}`}><span className="sb-muted">Nearest:</span>
              {nearestOf(group.day).map((event, at) => <span key={event.event_id} className="sb-nearevent"><span>{event.name}</span> <span className={event.confirm_state === "confirmed" ? "sb-muted" : "sb-warn"}>({event.day_text}, {event.confirm_state})</span>
                <button type="button" className="sb-btn-small" disabled={placing} data-agent-action-id={idFor(SB_IDS.shelfPlace, `${dayId}-${at + 1}`)} data-agent-effect-class="reversible_state_change"
                  onClick={() => void placeDay(group.day, event)}>{placeButtonText(count, event.name, event.confirm_state === "confirmed")}</button></span>)}
            </span> : null}
          </div>
          <div className="sb-shelfgrid">
            {group.rows.map(({ row, index }) => {
              const item = full.get(row.item_id);
              if (!item) return <div key={row.item_id} className="sb-tile-placeholder sb-shelf-wait" aria-label={`Loading picture ${index + 1}`} />;
              return <GalleryTile
                key={row.item_id}
                item={item}
                index={index}
                captions={false}
                favourite={g.favourites.has(item.id)}
                hasNote={g.hasNote(item)}
                loader={g.loader}
                registry={registry}
                onOpen={openViewer}
                tags={tileTagText(g.catalogState, g.tagsOf(item), g.tagMoreOf(item))}
                selecting={picked.size > 0}
                picked={picked.has(item.id)}
                onPick={togglePick}
                who={g.whoOf(item)}
                inBook
                hiddenEverywhere={isHidden(item)}
              />;
            })}
          </div>
        </section>;
      })}
      {empty ? <p className="sb-notice">Nothing to show for this choice.</p> : null}
      {loaded.key === key && loaded.loading ? <p className="sb-notice" role="status">Loading…</p> : null}
    </div>
    {viewer && visible ? renderViewer(shelfGallery, scope) : null}
  </>;
}
