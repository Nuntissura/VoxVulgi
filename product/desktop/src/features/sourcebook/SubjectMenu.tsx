import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { SB_IDS, groupDigits, idFor } from "./galleryModel";
import { RUN_POLL_MS, cancelRun, pollRun, readSubject, runErrorText, toSourcebookError, type RunPoll, type SyncReport } from "./sourcebookApi";
import { POP_GAP, POP_WIDTH, frameBox, placePopover, type PopoverPlace } from "./TagMenus";
import { entryById, type TagCatalogState } from "./tagCatalog";
import { groupedSubjects, subjectLabel, type SubjectCatalogState } from "./subjectCatalog";

/**
 * WP-0361 Subject ▾ and the filter line (VV-0361-POLICY-023, 024, 045 e, h, j; governance/mockups/WP-0361/
 * subjects_and_books.html states subject-menu, book, source): a popover like Tag ▾ listing every kind of subject,
 * grouped, with item counts; one subject at a time. The filter line shows "Subject: Summer (ODD YOUTH) ×", "Source:
 * ODD_YOUTH shorts ×", the tag and album filters, Clear filters, and the book's update status.
 */

/** Places the open popover inside the frame that clips it (WP-0360 D2), again when the window is resized. */
function usePlace(open: boolean, anchor: { current: HTMLElement | null }) {
  const ref = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<PopoverPlace | null>(null);
  useLayoutEffect(() => {
    const element = ref.current;
    const button = anchor.current;
    if (!open || !element || !button) { setPlace(null); return; }
    const view = element.ownerDocument.defaultView;
    const measure = () => {
      const rect = button.getBoundingClientRect();
      const next = placePopover({ left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom }, { width: POP_WIDTH, height: element.scrollHeight }, frameBox(button));
      setPlace((current) => (current && current.left === next.left && current.width === next.width && current.up === next.up && current.maxHeight === next.maxHeight ? current : next));
    };
    measure();
    view?.addEventListener("resize", measure);
    return () => view?.removeEventListener("resize", measure);
  }, [open]);
  const style = place
    ? { left: place.left, width: place.width, maxHeight: place.maxHeight, ...(place.up ? { top: "auto", bottom: `calc(100% + ${POP_GAP}px)` } : {}) }
    : undefined;
  return { ref, style, up: place?.up ?? false };
}

export function SubjectMenu({ catalog, active, onChoose, onOpen }: {
  catalog: SubjectCatalogState;
  /** The subject whose book the view shows, or null. */
  active: string | null;
  onChoose: (subjectId: string) => void;
  onOpen: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState("");
  const anchor = useRef<HTMLSpanElement>(null);
  const place = usePlace(open, anchor);

  useEffect(() => {
    if (!open) return;
    const doc = anchor.current?.ownerDocument;
    if (!doc) return;
    const outside = (event: Event) => { if (!anchor.current?.contains(event.target as Node)) setOpen(false); };
    const escape = (event: KeyboardEvent) => { if (event.key === "Escape") setOpen(false); };
    doc.addEventListener("mousedown", outside);
    doc.addEventListener("keydown", escape);
    return () => { doc.removeEventListener("mousedown", outside); doc.removeEventListener("keydown", escape); };
  }, [open]);

  const toggle = () => {
    if (!open) { onOpen(); setText(""); }
    setOpen(!open);
  };
  const groups = groupedSubjects(catalog, text);

  return <span className="sb-anchor" ref={anchor}>
    <button
      type="button"
      className={active ? "sb-menu-on" : undefined}
      aria-haspopup="true"
      aria-expanded={open}
      data-agent-action-id={SB_IDS.subjectMenu}
      data-agent-effect-class="read_only"
      onClick={toggle}
    >Subject ▾</button>
    {open ? <div className={`sb-pop${place.up ? " sb-pop-up" : ""}`} ref={place.ref} style={place.style} role="group" aria-label="Subjects" data-testid="sb-subject-menu">
      <input
        type="search"
        value={text}
        placeholder="Filter subjects…"
        aria-label="Filter subjects"
        data-agent-action-id={SB_IDS.subjectFilterSearch}
        data-agent-effect-class="read_only"
        data-agent-input-kind="text"
        onChange={(event) => setText(event.currentTarget.value)}
      />
      {catalog.error && !catalog.loaded ? <p className="sb-pophint" role="alert">Could not read the subjects: {catalog.error}</p> : null}
      {groups.length ? <div className="sb-optlist sb-optgroups">
        {groups.map((group) => <div key={group.kind} role="group" aria-label={group.heading}>
          <p className="sb-opthead">{group.heading}</p>
          <ul className="sb-optplain">
            {group.entries.map((entry) => {
              const on = active === entry.subject_id;
              return <li key={entry.subject_id}>
                <button
                  type="button"
                  className="sb-opt"
                  aria-pressed={on}
                  data-agent-action-id={idFor(SB_IDS.filterSubject, entry.subject_id)}
                  data-agent-effect-class="read_only"
                  onClick={() => { onChoose(entry.subject_id); setOpen(false); }}
                ><span className="sb-optname">{on ? "✓ " : ""}{subjectLabel(catalog, entry)}</span><span className="sb-optcount">{groupDigits(entry.items ?? 0)}</span></button>
              </li>;
            })}
          </ul>
        </div>)}
      </div> : <p className="sb-pophint">{catalog.loaded && !text ? "No subjects yet. The Subjects tab makes one." : catalog.loaded ? "Nothing matches." : "Loading…"}</p>}
      <p className="sb-pophint">One subject at a time. A book lists newest upload first.</p>
    </div> : null}
  </span>;
}

/** The state of one book update (book_sync run) the page watches. */
export type BookUpdate =
  | { step: "idle" }
  | { step: "running"; runId: string; added: number | null; cancelling: boolean }
  | { step: "done"; added: number | null }
  | { step: "stopped" }
  | { step: "error"; message: string; code?: string };

/** "Updating this book… 12 new", "Book updated: 12 new.", "Book updated: nothing new.". */
export function bookUpdateText(update: BookUpdate): string {
  switch (update.step) {
    case "idle": return "";
    case "running": return `Updating this book…${update.added ? ` ${groupDigits(update.added)} new` : ""}`;
    case "done": return update.added ? `Book updated: ${groupDigits(update.added)} new.` : "Book updated: nothing new.";
    case "stopped": return "Update stopped; what was written stays.";
    case "error": return update.message;
  }
}

/**
 * Follows a book_sync run (a link, member change, names change, Update now, or the update the backend starts when a
 * book opens and answers as book.sync_run_id); `onFinished` runs once when it ends, so the view or page reads again.
 */
export function useBookUpdate(onFinished: () => void, pollMs = RUN_POLL_MS) {
  const [update, setUpdate] = useState<BookUpdate>({ step: "idle" });
  const poll = useRef<RunPoll<SyncReport> | null>(null);
  const finished = useRef(onFinished);
  finished.current = onFinished;
  /** Runs already followed to their end: a later answer naming one again is not followed twice. */
  const ended = useRef(new Set<string>());
  useEffect(() => () => poll.current?.stop(), []);

  const track = useCallback((runId: string | null | undefined, view = "subjects") => {
    if (!runId || ended.current.has(runId)) return;
    if (poll.current && update.step === "running" && update.runId === runId) return;
    poll.current?.stop();
    setUpdate({ step: "running", runId, added: null, cancelling: false });
    poll.current = pollRun<SyncReport>(runId, {
      onUpdate: (status) => {
        const added = typeof status.report?.added_to_book === "number" ? status.report.added_to_book : null;
        if (status.state === "running") {
          setUpdate((current) => (current.step === "running" && current.runId === runId ? { ...current, added: added ?? current.added } : current));
          return;
        }
        ended.current.add(runId);
        if (status.state === "done") setUpdate({ step: "done", added });
        else if (status.state === "cancelled") setUpdate({ step: "stopped" });
        else setUpdate({ step: "error", message: runErrorText(status.error, "The book could not be updated."), code: typeof status.error?.code === "string" ? status.error.code : undefined });
        finished.current();
      },
      onError: (error) => setUpdate({ step: "error", message: `Could not read the book update: ${error.message}`, code: error.code }),
    }, { intervalMs: pollMs, view });
  }, [pollMs, update]);

  const cancel = useCallback(() => {
    if (update.step !== "running") { setUpdate({ step: "idle" }); return; }
    setUpdate({ ...update, cancelling: true });
    void cancelRun(update.runId, "subjects").catch((error) => setUpdate({ step: "error", message: toSourcebookError(error).message }));
  }, [update]);

  const fail = useCallback((error: unknown) => {
    const failure = toSourcebookError(error);
    setUpdate({ step: "error", message: failure.message, code: failure.code });
  }, []);

  /** Forgets the line and stops following (another book opened); the run itself goes on in the backend. */
  const clear = useCallback(() => {
    poll.current?.stop();
    poll.current = null;
    setUpdate({ step: "idle" });
  }, []);

  return { update, running: update.step === "running", track, cancel, fail, clear };
}

export type BookUpdateState = ReturnType<typeof useBookUpdate>;

/**
 * Opening a book (the Subject filter chosen) shows the rows at once; subject.get reports the update the backend
 * starts behind them (book.sync_run_id, at most once per subject in 10 minutes and never in Safe Mode, VV-0361-
 * POLICY-013), which this follows. A read that fails leaves the view as it is.
 */
export function useBookOpen(subjectId: string | null, book: BookUpdateState) {
  const track = useRef(book.track);
  track.current = book.track;
  const clear = useRef(book.clear);
  clear.current = book.clear;
  useEffect(() => {
    clear.current();
    if (!subjectId) return;
    let live = true;
    readSubject(subjectId, "gallery")
      .then((answer) => { if (live) track.current(answer.book?.sync_run_id ?? null, "gallery"); })
      .catch(() => undefined);
    return () => { live = false; };
  }, [subjectId]);
}

/** One filter of the line: a subject, a source, a tag or an album. */
type LineFilter = { id: string; word: "Subject" | "Source" | "Tag" | "Album"; name: string; removeId: string; onRemove: () => void };

/**
 * "Showing: Subject: Summer (ODD YOUTH) × · Source: ODD_YOUTH shorts × · Tag: red gown ×  Clear filters  Updating
 * this book…"; nothing while no filter is on. The tag and album entries are WP-0360's, unchanged.
 */
export function FilterLine({ catalog, tagIds, albumId, onRemove, onClear, subject = null, source = null, onRemoveSubject, onRemoveSource, book = null }: {
  catalog: TagCatalogState;
  tagIds: readonly string[];
  albumId: string | null;
  onRemove: (tagId: string) => void;
  onClear: () => void;
  subject?: { id: string; label: string } | null;
  source?: { key: string; label: string } | null;
  onRemoveSubject?: () => void;
  onRemoveSource?: () => void;
  /** The book update of the Subject filter, shown on this line to save a row at 800 × 600 (VV-0361-POLICY-045 j). */
  book?: BookUpdateState | null;
}) {
  const tagName = (id: string) => entryById(catalog, id)?.name ?? (catalog.loaded ? "(no longer listed)" : "…");
  const filters: LineFilter[] = [
    ...(subject ? [{ id: `subject-${subject.id}`, word: "Subject" as const, name: subject.label, removeId: SB_IDS.filterSubjectRemove, onRemove: () => onRemoveSubject?.() }] : []),
    ...(source ? [{ id: `source-${source.key}`, word: "Source" as const, name: source.label, removeId: SB_IDS.filterSourceRemove, onRemove: () => onRemoveSource?.() }] : []),
    ...tagIds.map((id) => ({ id, word: "Tag" as const, name: tagName(id), removeId: idFor(SB_IDS.filterRemove, id), onRemove: () => onRemove(id) })),
    ...(albumId ? [{ id: albumId, word: "Album" as const, name: tagName(albumId), removeId: idFor(SB_IDS.filterRemove, albumId), onRemove: () => onRemove(albumId) }] : []),
  ];
  if (!filters.length) return null;
  const status = subject && book ? bookUpdateText(book.update) : "";
  return <div className="sb-fline" data-testid="sb-gallery-filter-line">
    <span className="sb-fline-head">Showing:</span>
    {filters.map((filter, index) => <span key={filter.id} className="sb-fline-item">
      {index > 0 ? <span className="sb-sep" aria-hidden="true">·</span> : null}
      <span className="sb-chip" data-testid={`sb-filter-chip-${filter.word.toLowerCase()}`}>{filter.word}: {filter.name}
        <button type="button" className="sb-chip-x" aria-label={`Remove the filter ${filter.word}: ${filter.name}`} data-agent-action-id={filter.removeId} data-agent-effect-class="read_only" onClick={filter.onRemove}>×</button>
      </span>
    </span>)}
    <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.filtersClear} data-agent-effect-class="read_only" onClick={onClear}>Clear filters</button>
    {status && book ? <span className={`sb-fline-status${book.update.step === "error" ? " sb-say sb-say-stop" : ""}`} role="status" data-testid="sb-book-update" data-update-state={book.update.step}>{status}
      {book.update.step === "running" ? <button type="button" className="sb-btn-small" disabled={book.update.cancelling} data-agent-action-id={SB_IDS.bookUpdateCancel} data-agent-effect-class="read_only" onClick={book.cancel}>{book.update.cancelling ? "Stopping…" : "Cancel"}</button> : null}
    </span> : null}
  </div>;
}
