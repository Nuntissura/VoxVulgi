import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { GalleryState } from "./Gallery";
import { SB_IDS, formatDay, idFor, type GalleryItem, type ViewerFact } from "./galleryModel";
import { readSourcebookItem, setBook, toSourcebookError, type BookAction, type BookRow, type ItemSource, type SubjectEntry } from "./sourcebookApi";
import { labelOf, serviceWord, sortedSubjects, subjectById, subjectByTyped, subjectLabel, type SubjectCatalogState } from "./subjectCatalog";
import { sourceByText } from "./sourcesApi";
import { foldTagName } from "./tagCatalog";

/**
 * WP-0361 viewer rows (VV-0361-POLICY-026, 045 a, d, g): "Who" chips whose tooltip and accessible name give the
 * reason, "+ Add to a book…", "From: <source> (YouTube) · Everything from this source", the upload or download date
 * in place of the Downloaded fact, and, with a Subject filter on, "Hide from this book" / "Show in this book again"
 * with an Undo in this session. Each change is one sourcebook.book.set save.
 */
type Books = { itemId: string; books: BookRow[]; sources: ItemSource[]; loaded: boolean; error: string };
type Status = { itemId: string; text: string; error: boolean; undo: (() => Promise<void>) | null };

const KIND_RANK: Record<string, number> = { person: 0, group: 1, brand: 2, other: 3 };

/** A tile's who marks from an item's books, as rows carry them: in the book, not hidden there, persons first, then groups, then by name. */
export function whoIds(catalog: SubjectCatalogState, books: readonly BookRow[]): string[] {
  return books
    .filter((row) => row.in_book && !row.hidden_in_book)
    .map((row) => subjectById(catalog, row.subject_id))
    .filter((entry): entry is SubjectEntry => entry !== undefined)
    .sort((a, b) => (KIND_RANK[a.kind] ?? 9) - (KIND_RANK[b.kind] ?? 9) || (foldTagName(a.name) < foldTagName(b.name) ? -1 : foldTagName(a.name) > foldTagName(b.name) ? 1 : 0))
    .map((entry) => entry.subject_id);
}

/** Why an item is in a book, kind-neutral (VV-0361-POLICY-045 a). */
export function bookReason(row: Pick<BookRow, "basis" | "hidden_in_book" | "added_by" | "added_verified">): string {
  const reasons = [
    row.basis?.sources?.length ? "from its own source" : "",
    row.basis?.group_sources?.length ? "from a group source, named in the title" : "",
    row.basis?.added ? sourceByText({ via: null, added_by: row.added_by ?? null, added_verified: row.added_verified }) || "added by you" : "",
    row.hidden_in_book ? "hidden from this book" : "",
  ].filter(Boolean);
  return reasons.join("; ");
}

/**
 * The date row that replaces Downloaded (VV-0361-POLICY-045 g), in the existing "4 Dec 2026" form: "Uploaded" when
 * a book row carries the upload date (the Subject filter's book first, else the earliest), else "Downloaded …
 * (upload date unknown)"; null for an item in no book, which keeps the Downloaded row as it was.
 */
export function viewerDateFact(createdAtMs: number | null | undefined, books: readonly BookRow[] | null | undefined, subjectId: string | null): ViewerFact | null {
  const rows = books ?? [];
  if (!rows.length) return null;
  const own = subjectId ? rows.find((row) => row.subject_id === subjectId) : undefined;
  const dated = rows.map((row) => row.upload_at_ms).filter((ms): ms is number => typeof ms === "number" && Number.isFinite(ms) && ms > 0);
  const upload = own?.upload_at_ms ?? (dated.length ? Math.min(...dated) : null);
  if (upload != null && formatDay(upload)) return { label: "Uploaded", value: formatDay(upload) };
  return { label: "Downloaded", value: `${formatDay(createdAtMs) || "Not known"} (upload date unknown)` };
}

export function useViewerWho(gallery: GalleryState, item: GalleryItem | undefined) {
  const itemId = item?.id ?? null;
  const catalog = gallery.subjectsState;
  const [data, setData] = useState<Books | null>(null);
  const [status, setStatus] = useState<Status | null>(null);
  const [busy, setBusy] = useState(false);
  const [text, setText] = useState("");
  const current = useRef(itemId);
  current.current = itemId;
  const outside = useRef(gallery);
  outside.current = gallery;

  const reload = useCallback(async (id: string, mark = false) => {
    try {
      const answer = await readSourcebookItem(id);
      if (mark) outside.current.markWho(id, whoIds(outside.current.subjectsState, answer.books ?? []));
      if (current.current === id) setData({ itemId: id, books: answer.books ?? [], sources: answer.sources ?? [], loaded: true, error: "" });
    } catch (error) {
      if (current.current === id) setData({ itemId: id, books: [], sources: [], loaded: false, error: toSourcebookError(error).message });
    }
  }, []);

  useEffect(() => {
    setText("");
    if (!itemId) return;
    void reload(itemId);
  }, [itemId, reload]);

  const own = data?.itemId === itemId ? data : null;
  const filterId = gallery.subjectId;
  const filterRow = filterId ? own?.books.find((row) => row.subject_id === filterId && row.in_book) ?? null : null;

  /** After a change: the item's books and its tile's marks, the counts, and a book view (the item may leave or enter it). */
  const changed = (id: string) => {
    void reload(id, true);
    void outside.current.subjects.refresh();
    if (outside.current.subjectId) outside.current.refreshView();
  };

  const save = async (id: string, subjectId: string, action: BookAction) => {
    const answer = await setBook(subjectId, [id], action);
    changed(id);
    return answer;
  };

  const run = async (id: string, work: () => Promise<Omit<Status, "itemId" | "error"> | null>) => {
    setBusy(true);
    try {
      const done = await work();
      if (done) setStatus({ itemId: id, error: false, ...done });
    } catch (error) {
      setStatus({ itemId: id, text: toSourcebookError(error).message, error: true, undo: null });
    } finally {
      setBusy(false);
    }
  };

  const undoStep = (id: string, subjectId: string, action: BookAction) => async () => {
    await run(id, async () => {
      await save(id, subjectId, action);
      return { text: "Undone.", undo: null };
    });
  };

  async function add() {
    const id = itemId;
    if (!id) return;
    const typed = text;
    await run(id, async () => {
      const found = subjectByTyped(catalog, typed);
      if (!found.entry) {
        return {
          text: found.ambiguous ? `More than one subject is named ${typed.trim()}; type the name as the list shows it, with its group.` : `No subject is named ${typed.trim()}. The Subjects tab makes one.`,
          undo: null,
        };
      }
      const subjectId = found.entry.subject_id;
      const name = subjectLabel(catalog, found.entry);
      setText("");
      const answer = await save(id, subjectId, "add");
      if (!answer.changed.includes(id)) return { text: `Already in the book of ${name}.`, undo: null };
      return { text: `Added to the book of ${name}.`, undo: undoStep(id, subjectId, "remove_added") };
    });
  }

  async function removeAdded(subjectId: string) {
    const id = itemId;
    if (!id) return;
    const name = labelOf(catalog, subjectId);
    await run(id, async () => {
      const answer = await save(id, subjectId, "remove_added");
      const stays = answer.still_from_source?.includes(id);
      return { text: stays ? `Removed your add; a source still brings it to the book of ${name}.` : `Removed from the book of ${name}.`, undo: undoStep(id, subjectId, "add") };
    });
  }

  /** Hide from this book / Show in this book again: the book of the Subject filter (VV-0361-POLICY-017). */
  async function setHiddenInBook(hidden: boolean) {
    const id = itemId;
    if (!id || !filterId) return;
    await run(id, async () => {
      await save(id, filterId, hidden ? "hide" : "show");
      return { text: hidden ? "Hidden from this book." : "Shown in this book again.", undo: undoStep(id, filterId, hidden ? "show" : "hide") };
    });
  }

  const clearStatus = useCallback(() => setStatus(null), []);

  return {
    gallery, itemId, data: own, busy, text, setText, add, removeAdded, setHiddenInBook, filterRow,
    status, clearStatus,
    dateFact: item ? viewerDateFact(item.created_at_ms, own?.books, filterId) : null,
    nameOf: (subjectId: string) => subjectById(catalog, subjectId)?.name ?? (catalog.loaded ? "(no longer listed)" : "…"),
  };
}

export type ViewerWhoState = ReturnType<typeof useViewerWho>;

/** The Who and From rows above the facts list (a list of their own, so the facts list keeps its rows). */
export function ViewerWhoRows({ who }: { who: ViewerWhoState }) {
  const listId = useId();
  const { data, busy, gallery } = who;
  const catalog = gallery.subjectsState;
  // Persons first, then groups, then by name, as the tiles list them.
  const order = whoIds(catalog, (data?.books ?? []).map((row) => ({ ...row, hidden_in_book: false })));
  const rows = (data?.books ?? []).filter((row) => row.in_book && subjectById(catalog, row.subject_id)).sort((a, b) => order.indexOf(a.subject_id) - order.indexOf(b.subject_id));
  const known = new Set(rows.map((row) => row.subject_id));
  const choices = sortedSubjects(catalog).filter((entry) => !known.has(entry.subject_id));
  const sources = data?.sources ?? [];
  return <dl className="sb-facts sb-whofacts" data-testid="sb-viewer-who">
    <div className="sb-fact">
      <dt>Who</dt>
      <dd className="sb-whorow">
        <span role="list" aria-label="Who" className="sb-whochips">
          {rows.map((row) => {
            const name = who.nameOf(row.subject_id);
            const reason = bookReason(row);
            return <span key={row.subject_id} role="listitem" className={`sb-chip sb-chip-dark${row.hidden_in_book ? " sb-chip-hid" : ""}`} title={`${name}: ${reason}`} aria-label={`${name}: ${reason}`} data-testid="sb-viewer-who-chip">{name}
              {row.basis?.added ? <button type="button" className="sb-chip-x" disabled={busy} aria-label={`Remove ${name}’s add`} data-agent-action-id={idFor(SB_IDS.viewerBookRemove, row.subject_id)} data-agent-effect-class="reversible_state_change" onClick={() => void who.removeAdded(row.subject_id)}>×</button> : null}
            </span>;
          })}
          {data?.loaded && !rows.length ? <span className="sb-muted-dark">in no book</span> : null}
        </span>
        <input
          type="text"
          list={listId}
          value={who.text}
          placeholder="+ Add to a book…"
          aria-label="Add to a book"
          disabled={!data?.loaded}
          data-agent-action-id={SB_IDS.viewerBookInput}
          data-agent-effect-class="read_only"
          data-agent-input-kind="text"
          onChange={(event) => who.setText(event.currentTarget.value)}
          onKeyDown={(event: ReactKeyboardEvent<HTMLInputElement>) => { if (event.key === "Enter") { event.preventDefault(); void who.add(); } }}
        />
        <datalist id={listId}>{choices.map((entry) => <option key={entry.subject_id} value={subjectLabel(catalog, entry)} />)}</datalist>
        <button type="button" className="sb-btn-small" disabled={busy || !who.text.trim() || !data?.loaded} data-agent-action-id={SB_IDS.viewerBookAdd} data-agent-effect-class="reversible_state_change" onClick={() => void who.add()}>Add</button>
        {data?.error ? <span className="sb-saveerror">Could not read the books: {data.error}</span> : null}
      </dd>
    </div>
    {sources.length ? <div className="sb-fact">
      <dt>From</dt>
      <dd>{sources.map((source, index) => <span key={source.source_key} className="sb-fromsrc">
        {index > 0 ? <span className="sb-sep" aria-hidden="true">; </span> : null}
        {source.label} ({serviceWord(source.service)}) ·{" "}
        <button type="button" className="sb-linkbtn" data-agent-action-id={idFor(SB_IDS.viewerSourceView, source.source_key)} data-agent-effect-class="read_only" onClick={() => gallery.showSource(source.source_key, source.label)}>Everything from this source</button>
      </span>)}</dd>
    </div> : null}
  </dl>;
}

/** "Hide from this book" or "Show in this book again" in the actions row, while a Subject filter is on and the item is in that book. */
export function ViewerBookButton({ who }: { who: ViewerWhoState }) {
  if (!who.gallery.subjectId || !who.filterRow) return null;
  return who.filterRow.hidden_in_book
    ? <button type="button" disabled={who.busy} data-agent-action-id={SB_IDS.viewerBookShow} data-agent-effect-class="reversible_state_change" onClick={() => void who.setHiddenInBook(false)}>Show in this book again</button>
    : <button type="button" disabled={who.busy} data-agent-action-id={SB_IDS.viewerBookHide} data-agent-effect-class="reversible_state_change" onClick={() => void who.setHiddenInBook(true)}>Hide from this book</button>;
}

/** The status of the last book change in the viewer, with its Undo; it stays after the item left the view. */
export function ViewerBookStatus({ who }: { who: ViewerWhoState }) {
  const { status } = who;
  if (!status) return null;
  return <span className={status.error ? "sb-saveerror" : "sb-savestate"} role={status.error ? "alert" : "status"} data-testid="sb-viewer-book-state">{status.text}
    {status.undo ? <> <button type="button" className="sb-btn-small" disabled={who.busy} data-agent-action-id={SB_IDS.viewerBookUndo} data-agent-effect-class="reversible_state_change" onClick={() => void status.undo?.()}>Undo</button></> : null}
  </span>;
}
