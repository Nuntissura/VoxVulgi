import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { GalleryState } from "./Gallery";
import type { GalleryPageAnswer } from "./galleryCollection";
import { SB_IDS, groupDigits, idFor, type GalleryItem } from "./galleryModel";
import { sourcebookInvoke, sourcebookRequestId, toSourcebookError } from "./sourcebookApi";
import { sortedSubjects, subjectById, subjectLabel, type SubjectCatalogState } from "./subjectCatalog";
import { EventAttachments, EventHandIn } from "./EventAttachments";
import { EventDepth } from "./EventDepth";
import { CalendarTile, TILE_PAGE, useItemTiles, type CalendarStatus, type SetStatus } from "./UnplacedShelf";
import {
  FIXED_OFFSETS,
  KINDS,
  MAX_OTHER_NAMES,
  awaitRun,
  calendarClock,
  confirmEvents,
  dayFromText,
  defineEvent,
  deleteQuestion,
  isoDay,
  kindWord,
  picturesWord,
  placeText,
  readCalendarPage,
  readEvent,
  setPlacement,
  startEventRetire,
  stateWords,
  timelineLabels,
  todayOf,
  undoRun,
  videosWord,
  whenLines,
  zoneWord,
  type CalendarClock,
  type EventDefineInput,
  type EventGetAnswer,
  type EventRowAnswer,
  type Precision,
  type When,
  type WhenPair,
} from "./calendarApi";

/**
 * WP-0362 event page (VV-0362-POLICY-014 to 017, TD-011, TD-013; decisions event-page, confirm, attachments; mock-up states event,
 * event-attach, event-old, event-delete, event-vault): "← Calendar" (Esc), the name and state, Confirm or Mark unconfirmed, Delete
 * (one inline question) and Merge into… (an inline list of the subject's active events, newest first, a filter, at most 50); then
 * one scroller: the fields (editable for typed-in and old-job events, read-only with "From your notes: edit it in your notes" for
 * notes events, whose subjects still change here), the by-date line with Confirm N and Look at the N others, the pictures as
 * gallery tiles through the gallery's event filter, the attachments, and the disclosure Old list or From your notes with the rows
 * as plain text. Every change shows Saved with Undo on the page's status line.
 */
export type EventFields = {
  name: string; otherNames: string; kind: string; precision: Precision; date: string; end: string; time: string; zone: string; venue: string; city: string; subjects: string[];
};
const EDIT_PRECISIONS: Precision[] = ["year", "month", "date", "minute", "range", "approximate"];
const MERGE_SHOWN = 50;

const pad = (value: number) => String(value).padStart(2, "0");
/** The fields of an event as the page shows them. */
export function fieldsOf(event: EventGetAnswer, clock: CalendarClock = calendarClock()): EventFields {
  const start = event.when?.start;
  const precision: Precision = event.precision ?? start?.precision ?? "date";
  let date = isoDay(event.earliest_day);
  if (precision === "year") date = String(Math.floor(event.earliest_day / 10_000));
  if (precision === "month") date = date.slice(0, 7);
  if (precision === "approximate") date = (start?.value ?? date).slice(0, 10);
  let time = "";
  if ((precision === "minute" || precision === "second") && typeof event.start_ms === "number") {
    const offset = event.offset_min ?? FIXED_OFFSETS[event.zone ?? "Asia/Seoul"] ?? clock.offsetAt(event.start_ms);
    const at = new Date(event.start_ms + offset * 60_000);
    time = `${pad(at.getUTCHours())}:${pad(at.getUTCMinutes())}`;
  }
  return {
    name: event.name, otherNames: event.other_names.join("; "), kind: event.kind, precision: precision === "second" ? "minute" : precision, date,
    end: precision === "range" ? isoDay(event.latest_day) : "", time, zone: event.zone ?? "", venue: event.venue ?? "", city: event.city ?? "",
    subjects: event.subjects.map((subject) => subject.subject_id),
  };
}

/** The When pair of edited fields; null with a sentence when the date cannot be read. */
export function whenOfFields(fields: EventFields, clock: CalendarClock = calendarClock()): { when: WhenPair; localOffset: number } | { problem: string } {
  const zone = fields.zone.trim() || null;
  const make = (value: string, precision: Precision): When => ({ value, precision, timezone: zone, basis: null, confidence: null });
  const text = fields.date.trim();
  if (fields.precision === "year") {
    if (!/^\d{4}$/.test(text)) return { problem: "Write the year as 2025." };
    return { when: { start: make(text, "year"), end: null }, localOffset: clock.offsetAt(Date.UTC(Number(text), 6, 1)) };
  }
  if (fields.precision === "month") {
    const match = /^(\d{4})-(\d{1,2})$/.exec(text);
    if (!match || Number(match[2]) < 1 || Number(match[2]) > 12) return { problem: "Write the month as 2025-11." };
    return { when: { start: make(`${match[1]}-${pad(Number(match[2]))}`, "month"), end: null }, localOffset: clock.offsetAt(Date.UTC(Number(match[1]), Number(match[2]) - 1, 15)) };
  }
  const day = dayFromText(text);
  if (day === null) return { problem: "Write the date as 2025-11-30." };
  const iso = isoDay(day);
  const noon = Date.UTC(Math.floor(day / 10_000), Math.floor(day / 100) % 100 - 1, day % 100, 12);
  if (fields.precision === "range") {
    const end = dayFromText(fields.end);
    if (end === null || end < day) return { problem: "Write the last day as 2025-12-15, on or after the first." };
    return { when: { start: make(iso, "range"), end: make(isoDay(end), "date") }, localOffset: clock.offsetAt(noon) };
  }
  if (fields.precision === "minute") {
    const match = /^(\d{1,2}):(\d{2})$/.exec(fields.time.trim());
    if (!match || Number(match[1]) > 23 || Number(match[2]) > 59) return { problem: "Write the time as 19:00." };
    const local = clock.offsetAt(noon);
    const offset = zone ? FIXED_OFFSETS[zone] ?? (zone === clock.zone() ? local : null) : FIXED_OFFSETS["Asia/Seoul"];
    const sign = offset !== null && offset < 0 ? "-" : "+";
    const suffix = offset === null ? "" : `${sign}${pad(Math.floor(Math.abs(offset) / 60))}:${pad(Math.abs(offset) % 60)}`;
    return { when: { start: make(`${iso}T${pad(Number(match[1]))}:${match[2]}:00${suffix}`, "minute"), end: null }, localOffset: local };
  }
  return { when: { start: make(iso, fields.precision === "approximate" ? "approximate" : "date"), end: null }, localOffset: clock.offsetAt(noon) };
}

/** The define input of the fields; when nothing about the date changed, the event's own When pair goes back as it was. */
export function defineOfFields(event: EventGetAnswer, fields: EventFields, clock: CalendarClock = calendarClock()): EventDefineInput | { problem: string } {
  const before = fieldsOf(event, clock);
  const sameWhen = (["precision", "date", "end", "time", "zone"] as const).every((key) => before[key] === fields[key]);
  let when: WhenPair = event.when;
  let localOffset: number | undefined;
  if (!sameWhen || !event.when) {
    const made = whenOfFields(fields, clock);
    if ("problem" in made) return made;
    when = made.when;
    localOffset = made.localOffset;
  }
  const otherNames = fields.otherNames.split(";").map((name) => name.trim()).filter(Boolean);
  if (otherNames.length > MAX_OTHER_NAMES) return { problem: `At most ${MAX_OTHER_NAMES} other names.` };
  if (!fields.name.trim()) return { problem: "Add what it is, for example fansign." };
  return {
    event_id: event.event_id, name: fields.name.trim(), other_names: otherNames, kind: fields.kind, when, ...(localOffset === undefined ? {} : { local_offset_min: localOffset }),
    zone: fields.zone.trim() || null, venue: fields.venue.trim() || null, city: fields.city.trim() || null, subject_ids: fields.subjects, expected_rev: event.rev,
  };
}

/** The header's state words: "Confirmed", "Unconfirmed, from your old job", "From your notes", "Unconfirmed". */
export function pageStateText(event: Pick<EventGetAnswer, "confirm_state" | "origin" | "timeline_state">): { text: string; tone: string } {
  if (event.origin === "vault") return { text: event.confirm_state === "confirmed" ? "From your notes · Confirmed" : "From your notes", tone: "sb-state-grey" };
  if (event.timeline_state) return { text: timelineLabels[event.timeline_state], tone: event.timeline_state === "verified" ? "sb-state-ok" : "sb-state-warn" };
  if (event.confirm_state === "confirmed") return { text: "Confirmed", tone: "sb-state-ok" };
  return { text: event.origin === "job" ? "Unconfirmed, from your old job" : "Unconfirmed", tone: "sb-state-warn" };
}

export function EventPage({ jumpToMedia, eventId, gallery: g, visible, onBack, onChanged, setStatus, setBackStatus, statusLine, renderViewer, clock = calendarClock() }: {
  jumpToMedia?: boolean;
  eventId: string;
  gallery: GalleryState;
  visible: boolean;
  onBack: () => void;
  /** The list reads again (an event changed). */
  onChanged: () => void;
  setStatus: SetStatus;
  /** The list's status line: Delete and Merge go back to the list, where their Undo then shows (D13). */
  setBackStatus?: SetStatus;
  statusLine: ReactNode;
  renderViewer: (gallery: GalleryState, scope: string) => ReactNode;
  clock?: CalendarClock;
}) {
  const [tick, setTick] = useState(0);
  const [loaded, setLoaded] = useState<{ key: string; event: EventGetAnswer | null; error: string | null }>({ key: "", event: null, error: null });
  const [fields, setFields] = useState<EventFields | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [asking, setAsking] = useState<"delete" | "merge" | null>(null);
  const [busy, setBusy] = useState(false);
  const key = `${eventId}|${tick}`;
  const reload = useCallback(() => { setTick((value) => value + 1); onChanged(); }, [onChanged]);

  useEffect(() => {
    if (!visible) return;
    let live = true;
    readEvent(eventId)
      .then((event) => { if (!live) return; setLoaded({ key, event, error: null }); setFields(fieldsOf(event, clock)); setProblem(null); })
      .catch((error) => { if (live) setLoaded({ key, event: null, error: toSourcebookError(error).message }); });
    return () => { live = false; };
  }, [key, visible]);

  useEffect(() => {
    if (!visible) return;
    const onKey = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if (event.key !== "Escape" || (target && ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName))) return;
      if (document.querySelector(".sb-viewer")) return;
      event.preventDefault();
      if (asking) setAsking(null); else onBack();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [visible, asking, onBack]);

  const event = loaded.event?.event_id === eventId ? loaded.event : null;

  // The pictures: the gallery's event filter (sourcebook.gallery.page with event_id), the server's cursor passed back unread.
  const [tiles, setTiles] = useState<{ key: string; rows: GalleryItem[]; next: unknown; loading: boolean; error: string | null }>({ key: "", rows: [], next: null, loading: true, error: null });
  const [byDateOnly, setByDateOnly] = useState(false);
  const tilesRef = useRef(tiles);
  tilesRef.current = tiles;
  const loadTiles = useCallback(async (more: boolean) => {
    const current = tilesRef.current;
    if (more && (current.loading || current.next === null || current.key !== key)) return;
    const cursor = more ? current.next : null;
    const before = more ? current.rows : [];
    setTiles({ key, rows: before, next: cursor, loading: true, error: null });
    try {
      const answer = await sourcebookInvoke<GalleryPageAnswer>("sourcebook.gallery.page", {
        view: "all", cursor, limit: TILE_PAGE, favourite_ids: [], query: null, tag_ids: [], album_id: null, subject_id: null, source_key: null, event_id: eventId,
      }, { requestId: sourcebookRequestId("sourcebook.gallery.page", "calendar") });
      setTiles((now) => (now.key === key ? { key, rows: [...before, ...answer.rows.filter((row) => !before.some((seen) => seen.id === row.id))], next: answer.next_cursor ?? null, loading: false, error: null } : now));
    } catch (error) {
      setTiles((now) => (now.key === key ? { ...now, loading: false, error: toSourcebookError(error).message } : now));
    }
  }, [eventId, key]);
  useEffect(() => { if (visible) void loadTiles(false); }, [key, visible]);
  const shownTiles = useMemo(() => (tiles.key === key ? (byDateOnly ? tiles.rows.filter((row) => row.sb_event?.state === "by_date") : tiles.rows) : []), [tiles, key, byDateOnly]);
  const tileState = useItemTiles(g, shownTiles, shownTiles.length, tiles.loading, tiles.error, visible, `${key}|${byDateOnly}`, () => void loadTiles(true));

  const media = useRef<HTMLElement>(null);
  const jumped = useRef(false);
  useEffect(() => {
    const section = media.current;
    if (!jumpToMedia || jumped.current || !visible || !section || tiles.loading || tiles.key !== key) return;
    jumped.current = true;
    const body = section.parentElement!;
    body.scrollTop += section.getBoundingClientRect().top - body.getBoundingClientRect().top;
  }, [jumpToMedia, visible, event, tiles, key]);

  const say = (status: CalendarStatus | null) => setStatus(status);
  const fail = (error: unknown) => { const failure = toSourcebookError(error); say({ text: failure.message, tone: "stop", code: failure.code }); };

  async function setConfirmed(confirmed: boolean) {
    if (!event) return;
    setBusy(true);
    try {
      await confirmEvents({ event_ids: [event.event_id], confirmed });
      say({
        text: confirmed ? `Saved: ${event.name} is confirmed.` : `Saved: ${event.name} is unconfirmed; its by-date placements are withdrawn and come back with Undo.`,
        tone: "ok",
        undo: async () => { await confirmEvents({ event_ids: [event.event_id], confirmed: !confirmed }); reload(); return "Undone."; },
      });
      reload();
    } catch (error) { fail(error); } finally { setBusy(false); }
  }

  async function retire(into: EventRowAnswer | null) {
    if (!event) return;
    setBusy(true);
    try {
      const { run_id: runId } = await startEventRetire(event.event_id, into ? into.event_id : null);
      await awaitRun(runId);
      (setBackStatus ?? say)({
        text: into ? `Saved: ${event.name} is merged into ${into.name}.` : `Saved: ${event.name} is deleted. Its pictures stay in VoxVulgi.`,
        tone: "ok",
        undo: async () => { await undoRun(runId); onChanged(); return "Undone."; },
      });
      setAsking(null);
      onChanged();
      onBack();
    } catch (error) { fail(error); } finally { setBusy(false); }
  }

  async function save(next: EventFields) {
    if (!event) return;
    const input = defineOfFields(event, next, clock);
    if ("problem" in input) { setProblem(input.problem); return; }
    setProblem(null);
    setBusy(true);
    try {
      const saved = await defineEvent(input);
      const back = defineOfFields(event, fieldsOf(event, clock), clock);
      say({
        text: `Saved: ${input.name}.`,
        tone: "ok",
        undo: "problem" in back ? undefined : async () => { await defineEvent({ ...back, expected_rev: saved.rev }); reload(); return "Undone."; },
      });
      reload();
    } catch (error) { fail(error); } finally { setBusy(false); }
  }

  async function confirmNamed() {
    if (!event) return;
    setBusy(true);
    try {
      const answer = await setPlacement({ event_id: event.event_id, action: "confirm_named" });
      const runId = answer.run_id;
      say({ text: `Saved: ${groupDigits(answer.changed)} placements confirmed on ${event.name}.`, tone: "ok", undo: runId ? async () => { await undoRun(runId); reload(); return "Undone."; } : undefined });
      reload();
    } catch (error) { fail(error); } finally { setBusy(false); }
  }

  const head = (body: ReactNode) => <div className="sb-cevent" data-testid="sb-event-page">{body}</div>;
  if (!event) {
    return head(<>
      <div className="sb-evhead"><button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.eventBack} data-agent-effect-class="read_only" onClick={onBack}>← Calendar</button>
        <span className="sb-muted" role={loaded.error ? "alert" : "status"}>{loaded.error ? `Could not read the event: ${loaded.error}` : "Loading…"}</span></div>
    </>);
  }
  const listed = event.state === "active";
  const state = pageStateText(event);
  const vault = event.origin === "vault";
  const when = whenLines(event, clock);
  const others = Math.max(0, event.by_date - event.by_date_named);
  const scope = `Event · ${event.name}`;
  return head(<>
    <div className="sb-evhead" data-testid="sb-event-head">
      <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.eventBack} data-agent-effect-class="read_only" onClick={onBack}>← Calendar</button>
      <span className="sb-evname" title={event.name}>{event.name}</span>
      <span className={`sb-state ${listed ? state.tone : "sb-state-grey"}`}>{listed ? state.text : "(no longer listed)"}</span>
      <span className="sb-spacer" />
      {listed ? <>
        {event.confirm_state === "confirmed"
          ? <button type="button" disabled={busy} data-agent-action-id={SB_IDS.eventUnconfirm} data-agent-effect-class="reversible_state_change" onClick={() => void setConfirmed(false)}>Mark unconfirmed</button>
          : <button type="button" className="btn-primary" disabled={busy || event.can_confirm === false} data-agent-action-id={SB_IDS.eventConfirm} data-agent-effect-class="reversible_state_change" onClick={() => void setConfirmed(true)}>Confirm</button>}
        <button type="button" disabled={busy} aria-expanded={asking === "delete"} data-agent-action-id={SB_IDS.eventDelete} data-agent-effect-class="reversible_state_change" onClick={() => setAsking(asking === "delete" ? null : "delete")}>Delete</button>
        <button type="button" disabled={busy} aria-expanded={asking === "merge"} data-agent-action-id={SB_IDS.eventMerge} data-agent-effect-class="reversible_state_change" onClick={() => setAsking(asking === "merge" ? null : "merge")}>Merge into…</button>
      </> : null}
    </div>
    {asking === "delete" ? <div className="sb-confirmline" role="alert" data-testid="sb-event-delete-question">
      <span>{deleteQuestion(event.name)}</span>
      <button type="button" disabled={busy} data-agent-action-id={SB_IDS.eventDeleteConfirm} data-agent-effect-class="reversible_state_change" onClick={() => void retire(null)}>Delete</button>
      <button type="button" data-agent-action-id={SB_IDS.eventDeleteCancel} data-agent-effect-class="read_only" onClick={() => setAsking(null)}>Cancel</button>
    </div> : null}
    {asking === "merge" ? <MergePicker event={event} gallery={g} clock={clock} busy={busy} onPick={(target) => void retire(target)} onCancel={() => setAsking(null)} /> : null}
    {statusLine}
    <div className="sb-evbody" ref={tileState.gridRef} role="region" aria-label="Event" data-agent-scroll-region="true" data-testid="sb-event-body">
      <section className="sb-evsec" aria-label="Fields">
        {vault ? <p className="sb-vaultnote">Imported from your notes. The original fields are read-only. Subject and picture changes stay in VoxVulgi.</p> : null}
        {event.career_phase || event.published_on || event.evidence_url ? <div className="sb-fgrid">
          {event.career_phase && <><span className="sb-fk">Career phase</span><span className="sb-ro sb-span3">{event.career_phase}</span></>}
          {event.published_on && <><span className="sb-fk">Published</span><span className="sb-ro sb-span3">{event.published_on}</span></>}
          {event.evidence_url && <><span className="sb-fk">Evidence</span><span className="sb-ro sb-span3" style={{ overflowWrap: "anywhere" }}>{event.evidence_url}</span></>}
        </div> : null}
        {fields ? <EventFieldsForm event={event} fields={fields} editable={event.editable && !vault && listed} vault={vault} when={when} gallery={g} busy={busy} problem={problem}
          onChange={setFields} onSave={() => void save(fields)} /> : null}
      </section>
      <EventDepth sourceCount={event.source_count} eventId={event.event_id} readKey={key} clock={clock} />
      {event.by_date > 0 ? <section className="sb-evsec" aria-label="By date">
        <h3>By date</h3>
        <div className="sb-bdline" data-testid="sb-event-bydate">
          <span className="sb-bd">{groupDigits(event.by_date)} placed by date</span>
          {event.by_date_named > 0 ? <><span className="sb-sep">·</span><span>{groupDigits(event.by_date_named)} name this event</span>
            <button type="button" className="sb-btn-small" disabled={busy || event.can_confirm === false} data-agent-action-id={SB_IDS.eventConfirmNamed} data-agent-effect-class="reversible_state_change" onClick={() => void confirmNamed()}>Confirm {groupDigits(event.by_date_named)}</button></> : null}
          {others > 0 ? <button type="button" className="sb-btn-small" aria-pressed={byDateOnly} data-agent-action-id={SB_IDS.eventLookOthers} data-agent-effect-class="read_only"
            onClick={() => { if (byDateOnly) { setByDateOnly(false); return; } setByDateOnly(true); tileState.setViewer({ index: 0, slideshow: false }); }}>Look at the {groupDigits(others)} others</button> : null}
        </div>
      </section> : null}
      <section ref={media} className="sb-evsec" aria-label="Pictures and videos">
        <h3>Pictures and videos <span className="sb-muted">{[picturesWord(event.pictures), event.videos ? videosWord(event.videos) : ""].filter(Boolean).join(" · ")}{byDateOnly ? " · showing the ones placed by date" : ""}</span></h3>
        {tiles.error ? <p className="sb-notice" role="alert">Could not read the pictures: {tiles.error}</p> : null}
        <div className="sb-shelfgrid" data-testid="sb-event-tiles">
          {shownTiles.map((row, index) => <CalendarTile key={row.id} g={tileState.tileGallery} item={tileState.itemAt(index) ?? row} index={index} onOpen={tileState.tileGallery.openViewer} />)}
        </div>
        {!tiles.loading && !tiles.error && shownTiles.length === 0 ? <p className="sb-muted">{tiles.key === key && listed ? "No pictures on this event yet." : "(no longer listed)"}</p> : null}
      </section>
      {listed && event.confirm_state === "confirmed" && event.can_confirm !== false &&
        <EventHandIn key={event.event_id} eventId={event.event_id} subjects={event.subjects} active={visible}
          onFiled={() => { void loadTiles(false); onChanged(); }} />}
      <EventAttachments eventId={event.event_id} attachments={event.attachments ?? []} active={visible && listed} setStatus={setStatus} onChanged={() => setTick((value) => value + 1)} />
      {event.raw && event.raw.rows.length ? <OldRows event={event} /> : null}
    </div>
    {tileState.viewer && visible ? renderViewer(tileState.tileGallery, scope) : null}
  </>);
}

/** D1: the catalog's label when the catalog knows the subject, else the event's own name for it (event.get); "(no longer listed)" only when event.get says listed false. */
export function eventSubjectLabel(state: SubjectCatalogState, event: Pick<EventGetAnswer, "subjects">, subjectId: string): string {
  const entry = subjectById(state, subjectId);
  if (entry) return subjectLabel(state, entry);
  const own = event.subjects.find((subject) => subject.subject_id === subjectId);
  if (own) return own.listed === false ? "(no longer listed)" : own.name;
  return subjectLabel(state, undefined);
}

function EventFieldsForm({ event, fields, editable, vault, when, gallery: g, busy, problem, onChange, onSave }: {
  event: EventGetAnswer; fields: EventFields; editable: boolean; vault: boolean; when: { day: string; small: string }; gallery: GalleryState; busy: boolean; problem: string | null;
  onChange: (fields: EventFields) => void; onSave: () => void;
}) {
  const set = <K extends keyof EventFields>(name: K, value: EventFields[K]) => onChange({ ...fields, [name]: value });
  const text = (name: "name" | "otherNames" | "date" | "end" | "time" | "zone" | "venue" | "city", label: string, field: string, placeholder = "") =>
    <><label htmlFor={`sb-event-field-${field}`}>{label}</label>
      <input id={`sb-event-field-${field}`} type="text" value={fields[name]} placeholder={placeholder} spellCheck={false} disabled={busy} data-agent-action-id={idFor(SB_IDS.eventEdit, field)} data-agent-effect-class="read_only" data-agent-input-kind="text"
        onChange={(event) => set(name, event.currentTarget.value)} /></>;
  const subjects = sortedSubjects(g.subjectsState).filter((entry) => !fields.subjects.includes(entry.subject_id));
  const chips = <span className="sb-chiprow">
    {fields.subjects.map((id, index) => <span key={id} className="sb-chip">{eventSubjectLabel(g.subjectsState, event, id)}
      <button type="button" className="sb-chip-x" aria-label={`Remove ${eventSubjectLabel(g.subjectsState, event, id)}`} disabled={busy} data-agent-action-id={idFor(SB_IDS.eventEdit, `subjects-remove-${index + 1}`)} data-agent-effect-class="read_only"
        onClick={() => set("subjects", fields.subjects.filter((other) => other !== id))}>×</button></span>)}
    <select value="" aria-label="Add a subject" disabled={busy || !subjects.length} data-agent-action-id={idFor(SB_IDS.eventEdit, "subjects-add")} data-agent-effect-class="read_only" data-agent-input-kind="select"
      onChange={(event) => { const id = event.currentTarget.value; if (id) set("subjects", [...fields.subjects, id]); }}>
      <option value="">+ Subject…</option>
      {subjects.map((entry) => <option key={entry.subject_id} value={entry.subject_id}>{subjectLabel(g.subjectsState, entry)}</option>)}
    </select>
  </span>;
  const changed = JSON.stringify(fields) !== JSON.stringify(fieldsOf(event));
  const saveBar = <div className="sb-savebar">
    <button type="button" className="btn-primary" disabled={busy || !changed} data-agent-action-id={SB_IDS.eventSave} data-agent-effect-class="reversible_state_change" onClick={onSave}>Save</button>
    {problem ? <span className="sb-say sb-say-stop" role="alert">{problem}</span> : event.origin === "job" ? <span className="sb-muted">Saved changes keep the old list’s row below as it was.</span> : null}
  </div>;
  if (!editable) {
    const words = stateWords(event);
    return <>
      <div className="sb-fgrid" data-testid="sb-event-fields">
        <span className="sb-fk">Name</span><span className="sb-ro">{event.name}</span>
        <span className="sb-fk">Kind</span><span className="sb-ro">{kindWord(event.kind)}</span>
        <span className="sb-fk">When</span><span className="sb-ro">{when.day} · {when.small}</span>
        <span className="sb-fk">Where</span><span className="sb-ro">{placeText(event.venue, event.city) || "not known"}</span>
        {vault ? <><span className="sb-fk">Status</span><span className="sb-ro sb-span3">{words.text.replace(/^From your notes: /, "")}</span></> : null}
        <span className="sb-fk">Subjects</span><span className="sb-span3">{chips}</span>
      </div>
      {vault ? saveBar : null}
    </>;
  }
  return <>
    <div className="sb-fgrid" data-testid="sb-event-fields">
      {text("name", "Name", "name")}
      {text("otherNames", "Other names", "other_names", "name; other name")}
      <label htmlFor="sb-event-field-kind">Kind</label>
      <select id="sb-event-field-kind" value={fields.kind} disabled={busy} data-agent-action-id={idFor(SB_IDS.eventEdit, "kind")} data-agent-effect-class="read_only" data-agent-input-kind="select"
        onChange={(event) => set("kind", event.currentTarget.value)}>
        {[...new Set([...KINDS, fields.kind])].map((kind) => <option key={kind} value={kind}>{kindWord(kind)}</option>)}
      </select>
      <label htmlFor="sb-event-field-date">When</label>
      <span className="sb-whenrow">
        <input id="sb-event-field-date" type="text" value={fields.date} aria-label="Date" spellCheck={false} disabled={busy} data-agent-action-id={idFor(SB_IDS.eventEdit, "date")} data-agent-effect-class="read_only" data-agent-input-kind="text"
          onChange={(event) => set("date", event.currentTarget.value)} />
        {fields.precision === "range" ? <input type="text" value={fields.end} aria-label="Last day" spellCheck={false} disabled={busy} data-agent-action-id={idFor(SB_IDS.eventEdit, "end")} data-agent-effect-class="read_only" data-agent-input-kind="text"
          onChange={(event) => set("end", event.currentTarget.value)} /> : null}
        {fields.precision === "minute" ? <input type="text" value={fields.time} aria-label="Time" placeholder="19:00" spellCheck={false} disabled={busy} data-agent-action-id={idFor(SB_IDS.eventEdit, "time")} data-agent-effect-class="read_only" data-agent-input-kind="text"
          onChange={(event) => set("time", event.currentTarget.value)} /> : null}
        <select aria-label="Precision" value={fields.precision} disabled={busy} data-agent-action-id={idFor(SB_IDS.eventEdit, "precision")} data-agent-effect-class="read_only" data-agent-input-kind="select"
          onChange={(event) => set("precision", event.currentTarget.value as Precision)}>
          {EDIT_PRECISIONS.map((precision) => <option key={precision} value={precision}>{precision}</option>)}
        </select>
      </span>
      <label htmlFor="sb-event-field-zone">Zone</label>
      <span className="sb-whenrow">
        <input id="sb-event-field-zone" type="text" value={fields.zone} placeholder="Asia/Seoul" spellCheck={false} disabled={busy} data-agent-action-id={idFor(SB_IDS.eventEdit, "zone")} data-agent-effect-class="read_only" data-agent-input-kind="text"
          onChange={(event) => set("zone", event.currentTarget.value)} />
        {!fields.zone.trim() ? <span className="sb-assumed">{zoneWord(null)} time assumed</span> : null}
      </span>
      {text("venue", "Venue", "venue")}
      {text("city", "City", "city")}
      <span className="sb-fk">Subjects</span><span className="sb-span3">{chips}</span>
    </div>
    {saveBar}
  </>;
}

function MergePicker({ event, gallery: g, clock, busy, onPick, onCancel }: {
  event: EventGetAnswer; gallery: GalleryState; clock: CalendarClock; busy: boolean; onPick: (target: EventRowAnswer) => void; onCancel: () => void;
}) {
  const [filter, setFilter] = useState("");
  const [rows, setRows] = useState<{ list: EventRowAnswer[]; error: string | null; loaded: boolean }>({ list: [], error: null, loaded: false });
  const subjectId = event.subjects[0]?.subject_id ?? null;
  useEffect(() => {
    let live = true;
    readCalendarPage({ subject_id: subjectId, show_all: true, today: todayOf(clock), limit: 100 })
      .then((answer) => { if (live) setRows({ list: answer.rows.filter((row) => row.event_id !== event.event_id), error: null, loaded: true }); })
      .catch((error) => { if (live) setRows({ list: [], error: toSourcebookError(error).message, loaded: true }); });
    return () => { live = false; };
  }, [event.event_id, subjectId]);
  const text = filter.trim().toLowerCase();
  const shown = [...rows.list].sort((a, b) => b.earliest_day - a.earliest_day || (a.event_id < b.event_id ? 1 : -1))
    .filter((row) => !text || row.name.toLowerCase().includes(text) || row.other_names.some((name) => name.toLowerCase().includes(text))).slice(0, MERGE_SHOWN);
  return <div className="sb-mergepick" role="group" aria-label="Merge into" data-testid="sb-event-merge-picker">
    <div className="sb-mergehead">
      <span>Merge {event.name} into {subjectId ? `an event of ${eventSubjectLabel(g.subjectsState, event, subjectId)}` : "another event"}; its names, pictures and attachments go there, with Undo.</span>
      <input type="search" value={filter} placeholder="Filter events…" aria-label="Filter events" data-agent-action-id={SB_IDS.eventMergeFilter} data-agent-effect-class="read_only" data-agent-input-kind="text"
        onChange={(change) => setFilter(change.currentTarget.value)} />
      <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.eventMergeCancel} data-agent-effect-class="read_only" onClick={onCancel}>Cancel</button>
    </div>
    {rows.error ? <p className="sb-notice" role="alert">Could not read the events: {rows.error}</p> : null}
    <ul className="sb-mergelist">
      {shown.map((row) => <li key={row.event_id}><button type="button" className="sb-opt" disabled={busy} data-agent-action-id={idFor(SB_IDS.eventMergePick, row.event_id)} data-agent-effect-class="reversible_state_change" onClick={() => onPick(row)}>
        <span className="sb-optname">{row.name}</span><span className="sb-optcount">{whenLines(row, clock).day}</span></button></li>)}
      {rows.loaded && !shown.length ? <li className="sb-muted">No other active event{text ? " matches" : ""}.</li> : null}
    </ul>
  </div>;
}

function OldRows({ event }: { event: EventGetAnswer }) {
  const [open, setOpen] = useState(false);
  const vault = event.origin === "vault";
  const count = event.raw.rows.length;
  const summary = vault ? `From your notes (${groupDigits(count)} ${count === 1 ? "record" : "records"})` : `Old list (${groupDigits(count)} ${count === 1 ? "row" : "rows"})`;
  return <section className="sb-evsec" aria-label={vault ? "From your notes" : "Old list"}>
    <details className="sb-oldrows" open={open}>
      <summary data-agent-action-id={SB_IDS.eventOldRows} data-agent-effect-class="read_only" aria-expanded={open} onClick={(click) => { click.preventDefault(); setOpen(!open); }}>{summary}</summary>
      {open ? <>
        <div className="sb-rawhead">{event.raw.source_label}</div>
        {event.raw.rows.map((row, index) => <pre key={index} className="sb-rawrow" data-testid="sb-event-raw-row">{row}</pre>)}
        {event.raw.truncated ? <p className="sb-muted">Long rows were cut; the safety copy keeps them as they were read.</p> : null}
        <p className="sb-muted">Plain text from {vault ? "your notes" : "the old job"}; links are never opened.</p>
      </> : null}
    </details>
  </section>;
}
