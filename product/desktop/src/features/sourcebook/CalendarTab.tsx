import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import type { GalleryState } from "./Gallery";
import type { GalleryRowsAnswer } from "./galleryCollection";
import { SB_IDS, groupDigits, idFor, setSourcebookCalendarTiles, type GalleryItem } from "./galleryModel";
import { RUN_POLL_MS, sourcebookInvoke, sourcebookRequestId, toSourcebookError } from "./sourcebookApi";
import { sortedSubjects, subjectLabel } from "./subjectCatalog";
import type { BridgeProbe } from "./adoptApi";
import { CalendarRow } from "./CalendarRow";
import { CalendarImportFlow, ImportLines, useImportSession } from "./CalendarImport";
import { EventPage } from "./EventPage";
import { attachPasted, pasteContent, pasteInField } from "./EventAttachments";
import { NotesFolderLine } from "./NotesFolderLine";
import { QuickAddLine } from "./QuickAddLine";
import { UnplacedShelf, type CalendarStatus, type SetStatus } from "./UnplacedShelf";
import { CalendarRangeView, type RangePosition } from "./CalendarRangeView";
import { YearStrip } from "./YearStrip";
import { followColourRun, type PageDepth } from "./coloursApi";
import {
  PAGE_DEFAULT,
  awaitRun,
  calendarClock,
  confirmEvents,
  groupedYear,
  isoDay,
  type RangeView,
  monthAnchor,
  monthText,
  openEventRequest,
  readCalendarPage,
  readStrip,
  setPlacement,
  startEventRetire,
  startNotesRefresh,
  subscribeOpenEvent,
  todayLine,
  todayOf,
  undoRun,
  type CalendarClock,
  type CalendarPageAnswer,
  type EventRowAnswer,
  type PageCursor,
  type StripAnswer,
} from "./calendarApi";

/**
 * WP-0362 Calendar tab (VV-0362-POLICY-002 to 009, 034; TD-014, TD-015, TD-047, TD-048; decisions calendar-view, year-strip,
 * no-event-yet, ui-ids, s0-gaps 8, 14; mock-up governance/mockups/WP-0362/calendar.html): the top line "Who: ▾ · Today: Sat 5 Dec ·
 * Seoul: Sun 6 Dec 02:10 · Events | No event yet · Show all", the add line with its chips line (also the tab's status line with
 * Saved and Undo), the year strip, then the list, the only scroller: the held-back line (or, with Show all, the old job's and the
 * notes' lines), "Coming up" soonest first, then the past newest first, pages of 50 as it scrolls, an old job's unlabelled date
 * clusters folded into one line per year. Clicking a row selects it (Up and Down move the selection), Open (or Enter, or a double
 * click) opens its event page; Ctrl+V on a selected row attaches; Ctrl+Z is the status line's Undo. The tab's choices live in this
 * module, so they stay while VoxVulgi runs.
 */
export type CalendarView = "events" | "unplaced" | RangeView;
type Session = { range?: RangePosition; scope?: "combined" | "unassigned"; media?: boolean; who: string | null; showAll: boolean; view: CalendarView; oneLine: boolean; eventId: string | null; stripOffset: number; around: number | null };
const INITIAL: Session = { who: null, showAll: true, view: "events", oneLine: false, eventId: null, stripOffset: 0, around: null };
let session: Session = INITIAL;
const listeners = new Set<() => void>();
function setSession(update: (current: Session) => Session) {
  const next = update(session);
  if (next === session) return;
  session = next;
  for (const listener of [...listeners]) listener();
}
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
const snapshot = () => session;
/** Tests start each case from the opening view. */
export function resetCalendarSession() { setSession(() => INITIAL); }
// The viewer's Open event (any tab, calendarApi requestOpenEvent): the Calendar opens on that event's page.
let handledOpen = openEventRequest().seq;
subscribeOpenEvent(() => {
  const request = openEventRequest();
  if (request.seq === handledOpen || !request.eventId) return;
  handledOpen = request.seq;
  const eventId = request.eventId;
  setSession((current) => ({ ...current, eventId, media: request.media }));
});

const FULL_BATCH = 24;
const LOAD_AHEAD_PX = 600;

type Page = { key: string; viewKey: string; rows: EventRowAnswer[]; next: PageCursor | null; loading: boolean; error: string | null; answer: CalendarPageAnswer | null };

/** The default view's held-back line: "418 unconfirmed events from your old job · Show all · 7 from your notes". */
export function heldParts(answer: CalendarPageAnswer | null): string[] {
  const held = answer?.held_back;
  if (!held) return [];
  const parts: string[] = [];
  if (held.unconfirmed_job > 0) parts.push(`${groupDigits(held.unconfirmed_job)} unconfirmed ${held.unconfirmed_job === 1 ? "event" : "events"} from your old job`);
  if (held.from_notes > 0) parts.push(`${groupDigits(held.from_notes)} from your notes`);
  return parts;
}
/** "2025 · 61 dates with pictures from fan accounts, no name". */
export const foldedText = (count: number) => `${groupDigits(count)} ${count === 1 ? "date" : "dates"} with pictures from fan accounts, no name`;

type Line = { kind: "row"; row: EventRowAnswer; pastFirst: boolean } | { kind: "coming" } | { kind: "fold"; year: number; rows: EventRowAnswer[] };
/** The list's lines in answer order; with Show all an old job's unlabelled clusters of one year fold into one line after that year's rows. */
export function listLines(rows: readonly EventRowAnswer[], showAll: boolean): Line[] {
  const lines: Line[] = [];
  let pending: { year: number; rows: EventRowAnswer[] } | null = null;
  let sawPast = false;
  const flush = () => { if (pending) lines.push({ kind: "fold", year: pending.year, rows: pending.rows }); pending = null; };
  rows.forEach((row, index) => {
    if (index === 0 && row.upcoming) lines.push({ kind: "coming" });
    const year = groupedYear(row.earliest_day);
    if (showAll && row.folded && !row.upcoming) {
      if (pending && pending.year !== year) flush();
      if (!pending) pending = { year, rows: [] };
      pending.rows.push(row);
      sawPast = true;
      return;
    }
    if (pending && (row.upcoming || year !== pending.year)) flush();
    lines.push({ kind: "row", row, pastFirst: !row.upcoming && !sawPast && index > 0 });
    if (!row.upcoming) sawPast = true;
  });
  flush();
  return lines;
}

export function CalendarTab({ gallery: g, visible, renderViewer, clock = calendarClock(), pollMs = RUN_POLL_MS, probe }: {
  gallery: GalleryState;
  visible: boolean;
  renderViewer: (gallery: GalleryState, scope: string) => ReactNode;
  clock?: CalendarClock;
  pollMs?: number;
  probe?: BridgeProbe;
}) {
  const s = useSyncExternalStore(subscribe, snapshot);
  const imports = useImportSession();
  const importOpen = imports.flow.step !== "closed";
  // D10: while a check or its report is open the import flow needs the room; the hint line and the year strip fold until it closes.
  const importBusy = importOpen && imports.flow.step !== "folder";
  const [reload, setReload] = useState(0);
  // D13: a status line belongs to the view that wrote it (the list, No event yet, the import flow or one event page) and clears when
  // the view changes, so an Undo is only shown where its change is.
  const statusView = s.eventId ? `event:${s.eventId}` : importOpen ? "import" : s.view;
  const statusViewRef = useRef(statusView);
  statusViewRef.current = statusView;
  const [stamped, setStamped] = useState<{ view: string; value: CalendarStatus } | null>(null);
  const status = stamped && stamped.view === statusView ? stamped.value : null;
  useEffect(() => { setStamped((current) => (current && current.view !== statusView ? null : current)); }, [statusView]);
  const [selected, setSelected] = useState<string | null>(null);
  const [savedId, setSavedId] = useState<string | null>(null);
  const [openFolds, setOpenFolds] = useState<ReadonlySet<number>>(() => new Set());
  const [busy, setBusy] = useState(false);
  const [, setMinute] = useState(0);
  const today = todayOf(clock);
  // The view (who, Show all, a month from the strip, today); `reload` reads it again and keeps the rows on screen meanwhile.
  const viewKey = `${s.who ?? ""}|${s.showAll}|${s.around ?? ""}|${today}`;
  const key = `${viewKey}|${reload}`;
  const stripKey = `${s.who ?? ""}|${s.showAll}|${reload}|${today}`;
  const [page, setPage] = useState<Page>({ key: "", viewKey: "", rows: [], next: null, loading: true, error: null, answer: null });
  const [strip, setStrip] = useState<{ key: string; answer: StripAnswer | null; error: string | null }>({ key: "", answer: null, error: null });
  const [full, setFull] = useState<ReadonlyMap<string, GalleryItem>>(() => new Map());
  const pageRef = useRef(page);
  pageRef.current = page;
  const keyRef = useRef(key);
  keyRef.current = key;
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const changed = useCallback(() => setReload((value) => value + 1), []);
  const putStatus = useCallback((view: string, next: CalendarStatus | null) => setStamped(next ? { view, value: next } : null), []);
  /** The status setter of one view: what it writes shows only while that view is on screen. */
  const statusOf = useCallback((view: string): SetStatus => (next) => putStatus(view, next), [putStatus]);
  const setListStatus = useMemo(() => statusOf("events"), [statusOf]);
  const setUnplacedStatus = useMemo(() => statusOf("unplaced"), [statusOf]);
  const setEventStatus = useMemo(() => statusOf(`event:${s.eventId ?? ""}`), [statusOf, s.eventId]);
  const setStatusState = setListStatus;

  useEffect(() => {
    if (!visible) return;
    void g.subjects.refresh();
    void g.catalog.refresh();
    const timer = setInterval(() => setMinute((value) => value + 1), 60_000);
    return () => clearInterval(timer);
  }, [visible]);

  // When the Calendar opens, the notes are read again only if a log changed (VV-0362-POLICY-028); quietly, never in the way.
  useEffect(() => {
    if (!visible) return;
    let live = true;
    startNotesRefresh(false)
      .then(async (answer) => { if (answer.run_id) { await awaitRun(answer.run_id, undefined, pollMs); if (live) changed(); } })
      .catch(() => undefined);
    return () => { live = false; };
  }, [visible]);

  const range = s.view === "year" || s.view === "month" ? s.view : null;
  const listShown = visible && !s.eventId && !importOpen && s.view === "events";
  useEffect(() => {
    if (!listShown) return;
    let live = true;
    const same = pageRef.current.viewKey === viewKey;
    // A reload of the same view reads as many rows as are on screen (at most 100), so the list stays where it is.
    const limit = same ? Math.min(100, Math.max(PAGE_DEFAULT, pageRef.current.rows.length)) : PAGE_DEFAULT;
    setPage((current) => (current.viewKey === viewKey ? { ...current, key, loading: true, error: null } : { key, viewKey, rows: [], next: null, loading: true, error: null, answer: null }));
    const anchor = s.around && monthAnchor(s.around, today);
    readCalendarPage({ subject_id: s.who, show_all: s.showAll, today, limit, ...(anchor ? { around_day: anchor } : {}) })
      .then((answer) => { if (live) setPage({ key, viewKey, rows: answer.rows, next: answer.next, loading: false, error: null, answer }); })
      .catch((error) => { if (live) setPage((current) => ({ ...current, key, viewKey, rows: current.viewKey === viewKey ? current.rows : [], loading: false, error: toSourcebookError(error).message })); });
    return () => { live = false; };
  }, [key, listShown]);

  useEffect(() => {
    if (!visible || s.eventId || range) return;
    let live = true;
    readStrip(s.who, s.showAll, today)
      .then((answer) => { if (live) setStrip({ key: stripKey, answer, error: null }); })
      .catch((error) => { if (live) setStrip({ key: stripKey, answer: null, error: toSourcebookError(error).message }); });
    return () => { live = false; };
  }, [stripKey, visible, s.eventId, range]);

  // WP-0363 (decision colour-run; A19 f): a page answer's depth_run_id is the colour run that is running or waiting; it is followed
  // with the existing run polling and, when it ends, the page and the strip are read once more, so the new colours show.
  const depthRunId = (page.answer as (CalendarPageAnswer & Partial<PageDepth>) | null)?.depth_run_id ?? null;
  const endedRuns = useRef(new Set<string>());
  useEffect(() => {
    if (!visible || !depthRunId || endedRuns.current.has(depthRunId)) return;
    let live = true;
    const poll = followColourRun(depthRunId, pollMs);
    void poll.finished.then((status) => {
      if (!live || !status) return;
      endedRuns.current.add(depthRunId);
      changed();
    });
    return () => { live = false; poll.stop(); };
  }, [depthRunId, visible]);

  const loadMore = useCallback(async () => {
    const current = pageRef.current;
    if (current.loading || !current.next || current.key !== keyRef.current) return;
    setPage({ ...current, loading: true });
    try {
      const answer = await readCalendarPage({ subject_id: s.who, show_all: s.showAll, today, cursor: current.next, limit: PAGE_DEFAULT });
      if (!mounted.current || keyRef.current !== current.key) return;
      const seen = new Set(current.rows.map((row) => row.event_id));
      setPage({ ...current, rows: [...current.rows, ...answer.rows.filter((row) => !seen.has(row.event_id))], next: answer.next, loading: false });
    } catch (error) {
      if (mounted.current && keyRef.current === current.key) setPage({ ...current, loading: false, error: toSourcebookError(error).message });
    }
  }, [s.who, s.showAll, today]);
  const loadMoreRef = useRef(loadMore);
  loadMoreRef.current = loadMore;

  // Full rows (the media path) for the row tiles, FULL_BATCH ids per sourcebook.gallery.rows call.
  const rows = page.viewKey === viewKey ? page.rows : [];
  const requested = useRef(new Set<string>());
  useEffect(() => {
    const ids = rows.flatMap((row) => row.tiles.slice(0, 4).map((tile) => tile.item_id)).filter((id) => !requested.current.has(id));
    if (!ids.length) return;
    for (const id of ids) requested.current.add(id);
    void (async () => {
      for (let at = 0; at < ids.length && mounted.current; at += FULL_BATCH) {
        const batch = ids.slice(at, at + FULL_BATCH);
        try {
          const answer = await sourcebookInvoke<GalleryRowsAnswer>("sourcebook.gallery.rows", { item_ids: batch, query: null, subject_id: null, source_key: null }, { requestId: sourcebookRequestId("sourcebook.gallery.rows", "calendar") });
          if (!mounted.current) return;
          setFull((current) => { const next = new Map(current); for (const row of answer.rows) next.set(row.id, row); return next; });
        } catch {
          for (const id of batch) requested.current.delete(id);
          return;
        }
      }
    })();
  }, [rows]);

  // The list is the settle signal's grid while it is mounted on a shown page (as the Brought in shelf, WP-0365).
  const registry = g.registry;
  const hasTiles = rows.some((row) => row.tiles.length > 0);
  useEffect(() => {
    if (!listShown) return;
    const timer = setTimeout(() => registry.setPage({ mounted: true, visible: true }), 0);
    return () => { clearTimeout(timer); registry.setPage({ mounted: true, visible: false }); };
  }, [registry, listShown]);
  const tileIds = rows.slice(0, 12).flatMap((row) => row.tiles.slice(0, 4).map((tile) => tile.item_id));
  const rowsReady = page.key === key && !page.loading && (page.error !== null || tileIds.every((id) => full.has(id)));
  useEffect(() => {
    if (!listShown) return;
    const timer = setTimeout(() => registry.setRowsReady(rowsReady), 0);
    return () => clearTimeout(timer);
  }, [registry, rowsReady, listShown]);
  useEffect(() => { if (listShown) registry.viewChanged(); }, [registry, key, listShown]);
  useEffect(() => {
    if (!listShown || !hasTiles) return;
    setSourcebookCalendarTiles(true);
    return () => setSourcebookCalendarTiles(false);
  }, [listShown, hasTiles]);
  const listCleanup = useRef<(() => void) | null>(null);
  const listRef = useCallback((element: HTMLDivElement | null) => {
    listCleanup.current?.();
    listCleanup.current = null;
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
    listCleanup.current = () => { element.removeEventListener("scroll", onScroll); observer?.disconnect(); };
  }, [registry]);

  const lines = useMemo(() => listLines(rows, s.showAll), [rows, s.showAll]);
  const comingCount = lines.findIndex((line) => !(line.kind === "coming" || (line.kind === "row" && line.row.upcoming)));
  const comingLines = comingCount < 0 ? lines : lines.slice(0, comingCount);
  const restLines = comingCount < 0 ? [] : lines.slice(comingCount);
  const order = useMemo(() => lines.flatMap((line) => (line.kind === "row" ? [line.row.event_id] : line.kind === "fold" && openFolds.has(line.year) ? line.rows.map((row) => row.event_id) : [])), [lines, openFolds]);
  const rowById = useMemo(() => new Map(rows.map((row) => [row.event_id, row])), [rows]);

  async function runUndo() {
    const current = status;
    if (!current?.undo) return;
    const view = statusView;
    putStatus(view, { text: "Undoing…", tone: "info" });
    try {
      const said = await current.undo();
      putStatus(view, { text: typeof said === "string" ? said : "Undone.", tone: "ok" });
      setSavedId(null);
      changed();
    } catch (error) {
      const failure = toSourcebookError(error);
      putStatus(view, { text: failure.message, tone: "stop", code: failure.code });
    }
  }
  const undoRef = useRef(runUndo);
  undoRef.current = runUndo;

  // Keys, each with its button: Up and Down move the selection (a click), Enter opens it (Open), Ctrl+Z is Undo.
  useEffect(() => {
    if (!visible) return;
    const onKey = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if (target && ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName)) return;
      if (document.querySelector(".sb-viewer")) return;
      if ((event.ctrlKey || event.metaKey) && !event.shiftKey && event.key.toLowerCase() === "z") { event.preventDefault(); void undoRef.current(); return; }
      if (s.eventId || !listShown) return;
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        if (!order.length) return;
        event.preventDefault();
        const at = selected ? order.indexOf(selected) : -1;
        const next = event.key === "ArrowDown" ? Math.min(order.length - 1, at + 1) : Math.max(0, at < 0 ? 0 : at - 1);
        setSelected(order[next]);
      } else if (event.key === "Enter" && selected) {
        event.preventDefault();
        setSession((current) => ({ ...current, eventId: selected }));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [visible, order, selected, s.eventId, listShown]);

  // Ctrl+V on a selected row attaches to its event (the event page has its own paste target).
  useEffect(() => {
    if (!listShown || !selected) return;
    const eventId = selected;
    const onPaste = (event: ClipboardEvent) => {
      if (pasteInField(event.target)) return;
      event.preventDefault();
      void attachPasted(eventId, pasteContent(event.clipboardData), setListStatus).then((ok) => { if (ok) changed(); });
    };
    document.addEventListener("paste", onPaste);
    return () => document.removeEventListener("paste", onPaste);
  }, [listShown, selected]);

  const fail = (error: unknown) => { const failure = toSourcebookError(error); setStatusState({ text: failure.message, tone: "stop", code: failure.code }); };
  async function confirmRow(row: EventRowAnswer) {
    setBusy(true);
    try {
      await confirmEvents({ event_ids: [row.event_id], confirmed: true });
      setStatusState({ text: `Saved: ${row.name} is confirmed.`, tone: "ok", undo: async () => { await confirmEvents({ event_ids: [row.event_id], confirmed: false }); return "Undone."; } });
      changed();
    } catch (error) { fail(error); } finally { setBusy(false); }
  }
  async function confirmNamed(row: EventRowAnswer) {
    setBusy(true);
    try {
      const answer = await setPlacement({ event_id: row.event_id, action: "confirm_named" });
      const runId = answer.run_id;
      setStatusState({ text: `Saved: ${groupDigits(answer.changed)} placements confirmed on ${row.name}.`, tone: "ok", undo: runId ? async () => { await undoRun(runId); return "Undone."; } : undefined });
      changed();
    } catch (error) { fail(error); } finally { setBusy(false); }
  }

  const statusLine = status ? <span className={`sb-cstatus sb-say ${status.tone === "stop" ? "sb-say-stop" : status.tone === "info" ? "sb-say-info" : "sb-say-ok"}`} role={status.tone === "stop" ? "alert" : "status"} data-testid="sb-cal-status" data-error-code={status.code}>
    <span className="sb-cstatus-text">{status.text}</span>
    {status.undo ? <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.statusUndo} data-agent-effect-class="reversible_state_change" onClick={() => void runUndo()}>Undo</button> : null}
  </span> : null;

  if (s.eventId) {
    return <div className="sb-cal" data-testid="sb-calendar" data-view="event">
      <EventPage jumpToMedia={s.media} key={s.eventId} eventId={s.eventId} gallery={g} visible={visible} clock={clock} renderViewer={renderViewer} setStatus={setEventStatus} setBackStatus={setListStatus}
        statusLine={statusLine ? <div className="sb-cstatusline">{statusLine}</div> : null}
        onChanged={changed} onBack={() => { setSelected(s.eventId); setSession((current) => ({ ...current, media: false, eventId: null })); }} />
    </div>;
  }

  const who = s.who;
  const answer = page.viewKey === viewKey ? page.answer : null;
  const subjects = sortedSubjects(g.subjectsState);
  const now = todayLine(clock);
  const held = heldParts(answer);
  const scope = who ?? s.scope ?? "";
  const rangePosition = s.range ?? { focus: isoDay(s.around ?? today), pages: [] };
  const forcedOne = s.view === "unplaced" || importOpen;
  const stripAnswer = strip.key === stripKey ? strip.answer : null;
  return <div className="sb-cal" data-testid="sb-calendar" data-view={importOpen ? "import" : s.view}>
    <div className="sb-ctop">
      <label htmlFor="sb-cal-who-select">Who:</label>
      <select id="sb-cal-who-select" value={range ? scope : who ?? ""} data-agent-action-id={SB_IDS.calWho} data-agent-effect-class="read_only" data-agent-input-kind="select"
        onChange={event => {
          const value = event.currentTarget.value;
          const scope = value === "combined" || value === "unassigned" ? value : undefined;
          setSelected(null);
          setOpenFolds(new Set());
          setSession(current => ({ ...current, who: scope ? null : value || null, scope, around: null,
            range: current.range && { ...current.range, pages: [], scroll: 0 } }));
        }}>
        {range ? <>
          <option value="">Choose a scope</option>
          <option value="combined">Combined</option>
          <option value="unassigned">Unassigned</option>
        </> : <option value="">Everyone</option>}
        {subjects.map((entry) => <option key={entry.subject_id} value={entry.subject_id}>{subjectLabel(g.subjectsState, entry)}</option>)}
      </select>
      <span className="sb-ctoday" data-testid="sb-cal-today">Today: <strong>{now.today}</strong><span className="sb-sep"> · </span>Seoul: <strong>{now.seoul}</strong></span>
      <span className="sb-spacer" />
      <div className="sb-seg" role="group" aria-label="Calendar views">
        {(["month", "year"] as const).map(view =>
          <button type="button" key={view} aria-pressed={range === view} disabled={importOpen}
            data-agent-action-id={`sb-cal-switch-${view}`} data-agent-effect-class="read_only"
            onClick={() => setSession(current => ({ ...current, view, range: { focus: rangePosition.focus, pages: [] } }))}>
            {view === "year" ? "Year" : "Month"}
          </button>)}
      </div>
      <div className="sb-seg" role="group" aria-label="Events or No event yet">
        <button type="button" aria-pressed={s.view === "events"} data-agent-action-id={SB_IDS.calSwitchEvents} data-agent-effect-class="read_only" onClick={() => setSession((current) => ({ ...current, view: "events" }))}>Events</button>
        <button type="button" aria-pressed={s.view === "unplaced"} data-agent-action-id={SB_IDS.calSwitchUnplaced} data-agent-effect-class="read_only" onClick={() => setSession((current) => ({ ...current, view: "unplaced" }))}>No event yet</button>
      </div>
      {!range && <button type="button" className="sb-toggle" aria-pressed={s.showAll} data-agent-action-id={SB_IDS.calShowAll} data-agent-effect-class="read_only" onClick={() => { setOpenFolds(new Set()); setSession((current) => ({ ...current, showAll: !current.showAll, around: null, view: "events" })); }}>Show all</button>}
    </div>
    <QuickAddLine subjectId={who} clock={clock} status={statusLine} foldHint={importBusy} onSaved={(saved, _input, summary) => {
      setSavedId(saved.event_id);
      putStatus(statusViewRef.current, {
        text: `Saved: ${summary}`,
        tone: "ok",
        undo: async () => { const { run_id: runId } = await startEventRetire(saved.event_id, null); await awaitRun(runId, undefined, pollMs); return "Undone: the new event is off the calendar."; },
      });
      changed();
    }} />
    {importBusy || range ? null : <YearStrip key={JSON.stringify([s.who, s.showAll, forcedOne])} answer={stripAnswer} error={strip.key === stripKey ? strip.error : null} oneLine={s.oneLine || forcedOne} offset={s.stripOffset}
      current={s.around ? `${Math.floor(s.around / 10_000)}-${String(Math.floor(s.around / 100) % 100).padStart(2, "0")}` : null}
      onPick={(year, month) => { setSelected(null); setSession((current) => ({ ...current, view: "events", around: year * 10_000 + month * 100 + 1 })); }}
      onOneLine={() => setSession((current) => ({ ...current, oneLine: true }))}
      onShow={() => setSession((current) => (forcedOne ? { ...current, oneLine: false, view: "events" } : { ...current, oneLine: false }))}
      onOffset={(offset) => setSession((current) => ({ ...current, stripOffset: offset }))} />}
    {importOpen
      ? <CalendarImportFlow subjects={g.subjectsState} setStatus={setListStatus} visible={visible} pollMs={pollMs} probe={probe} onDone={() => { setSession((current) => ({ ...current, showAll: true })); changed(); }} />
      : range
      ? scope ? <CalendarRangeView key={scope + range} view={range} who={scope} catalog={g.subjectsState} today={isoDay(today)}
        reload={reload} position={rangePosition} change={(next, view, eventId) => setSession(current => ({
          ...current, view, range: next, eventId: eventId ?? null, media: false,
        }))} />
        : <p className="sb-cheld">Choose a subject, Combined or Unassigned above to see dates.</p>
      : s.view === "unplaced"
      ? who ? <UnplacedShelf gallery={g} subjectId={who} visible={visible} renderViewer={renderViewer} setStatus={setUnplacedStatus} refreshKey={reload} />
        : <div className="sb-cshelf" role="region" aria-label="No event yet" data-testid="sb-cal-unplaced"><p className="sb-cheld">Choose who: No event yet lists one subject’s book.</p></div>
      : <div className="sb-clist" ref={listRef} role="region" aria-label="Events" data-agent-scroll-region="true" data-testid="sb-cal-list">
        {s.showAll
          ? <><ImportLines imports={answer?.imports ?? []} subjectId={who ?? (subjects.length === 1 ? subjects[0].subject_id : null)} setStatus={setListStatus} onChanged={changed} /><NotesFolderLine subjects={g.subjectsState} setStatus={setListStatus} onChanged={changed} reloadKey={reload} /></>
          : held.length || (answer && !answer.notes.folder_set) ? <div className="sb-cheld" data-testid="sb-cal-held">
            {held.map((part, index) => <span key={index}>{index ? <span className="sb-sep">· </span> : null}{part}</span>)}
            {held.length ? <><span className="sb-sep">·</span><button type="button" className="sb-linkish" data-agent-action-id={SB_IDS.calShowAllLink} data-agent-effect-class="read_only" onClick={() => setSession((current) => ({ ...current, showAll: true, around: null }))}>Show all</button></> : null}
            {answer && !answer.notes.folder_set ? <>{held.length ? <span className="sb-sep">·</span> : null}<NotesFolderLine compact subjects={g.subjectsState} setStatus={setListStatus} onChanged={changed} reloadKey={reload} /></> : null}
          </div> : null}
        {s.around ? <div className="sb-bhead" role="heading" aria-level={3}>{monthText(s.around)}
          <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.calAroundClear} data-agent-effect-class="read_only" onClick={() => setSession((current) => ({ ...current, around: null }))}>Back to coming up</button></div> : null}
        {/* D13: Coming up and its rows are one section, so its sticky header leaves with them; the past rows below never show it. */}
        {comingLines.length ? <div className="sb-csec" data-testid="sb-cal-coming">{comingLines.map(lineOf)}</div> : null}
        {restLines.map(lineOf)}
        {page.viewKey === viewKey && page.error ? <p className="sb-notice" role="alert">Could not read the calendar: {page.error}</p> : null}
        {page.loading && !rows.length ? <p className="sb-notice" role="status">Loading…</p> : null}
        {page.key === key && !page.loading && !page.error && !rows.length ? <p className="sb-notice">{s.showAll ? "No events yet. Type one on the Add line, or bring in an old job’s events." : "Nothing coming up and no confirmed event with pictures. Show all lists every event."}</p> : null}
      </div>}
  </div>;

  function lineOf(line: Line) {
    if (line.kind === "coming") return s.around ? null : <div key="coming" className="sb-bhead" role="heading" aria-level={3}>Coming up</div>;
    if (line.kind === "fold") {
      const open = openFolds.has(line.year);
      return <div key={`fold-${line.year}`} className="sb-foldblock">
        <div className="sb-foldline" data-testid={`sb-cal-folded-${line.year}`}><span className="sb-fy">{line.year}</span><span className="sb-sep">·</span><span>{foldedText(line.rows.length)}</span>
          <button type="button" className="sb-btn-small" aria-expanded={open} data-agent-action-id={idFor(SB_IDS.calFolded, String(line.year))} data-agent-effect-class="read_only"
            onClick={() => setOpenFolds((current) => { const next = new Set(current); if (next.has(line.year)) next.delete(line.year); else next.add(line.year); return next; })}>{open ? "Close" : "Open"}</button></div>
        {open ? line.rows.map((row) => rowOf(row, false)) : null}
      </div>;
    }
    return rowOf(line.row, line.pastFirst);
  }

  function rowOf(row: EventRowAnswer, pastFirst: boolean) {
    return <CalendarRow key={row.event_id} row={row} clock={clock} selected={selected === row.event_id} saved={savedId === row.event_id} pastFirst={pastFirst} busy={busy}
      tiles={{ items: full, loader: g.loader, registry }}
      onSelect={() => setSelected(row.event_id)}
      onOpen={() => { setSelected(row.event_id); setSession((current) => ({ ...current, eventId: row.event_id })); }}
      onConfirm={() => void confirmRow(rowById.get(row.event_id) ?? row)}
      onConfirmNamed={() => void confirmNamed(row)} />;
  }
}
