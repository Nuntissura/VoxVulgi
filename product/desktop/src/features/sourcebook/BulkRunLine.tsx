import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import type { GalleryRequest } from "./galleryCollection";
import { SB_IDS, groupDigits } from "./galleryModel";
import {
  MAX_SELECTION,
  MAX_VIEW_ITEMS,
  RUN_POLL_MS,
  TAG_CHUNK_ITEMS,
  VIEW_OVER_TEXT,
  cancelRun,
  defineTag,
  pollRun,
  runErrorCode,
  runErrorText,
  setHiddenEverywhere,
  startBookBulk,
  startBulk,
  startBulkUndo,
  startTagRetire,
  toSourcebookError,
  type BulkAction,
  type BulkBookAction,
  type BulkReport,
  type RunPoll,
  type RunStatus,
  type TagEntry,
  type TagKind,
} from "./sourcebookApi";
import { entriesOf, entryById, itemsText, type TagCatalogState } from "./tagCatalog";
import { labelOf, sortedSubjects, subjectLabel, type SubjectCatalogState } from "./subjectCatalog";

/**
 * WP-0360 run line (VV-0360-POLICY-009 to 012, POLICY-027): one status line under the toolbar, the pattern of
 * the Facial line, for tagging many items, album adds and removals, delete, merge, rename Undo, the selection's
 * Hide everywhere and every Undo. "This view" goes to the backend as the request, which walks it to its end.
 * WP-0361 (VV-0361-POLICY-025, 045 c, i): the selection's book actions run the same way, with their own sentences.
 */
export type RunTarget = { kind: "view"; count: number | null; plus: boolean } | { kind: "selection"; ids: string[] };
export type RunAsk = { action: BulkAction; tagKind: TagKind; target: RunTarget; bucketLabel?: string };
/** A book run: Add to book… asks which book; the others act on the book of the Subject filter (`subjectId`). */
export type BookAsk = { book: BulkBookAction; target: RunTarget; subjectId: string | null; exclude?: string | null };

type Undo =
  | { kind: "run"; runId: string }
  | { kind: "hide"; ids: string[] }
  | { kind: "rename"; tagId: string; tagKind: TagKind; from: string; to: string; rev: number };

/** What a tracked run did, for its done sentence. */
export type RunWhat =
  | { kind: "bulk"; action: BulkAction; tagKind: TagKind; name: string }
  | { kind: "delete"; tagKind: TagKind; name: string; tagId: string }
  | { kind: "merge"; tagKind: TagKind; name: string; target: string; tagId: string }
  | { kind: "book"; action: BulkBookAction; name: string }
  | { kind: "undo" };

export type RunLineState =
  | { step: "idle" }
  | { step: "confirm"; ask: RunAsk; tagId: string }
  | { step: "confirm"; book: BookAsk; subjectId: string }
  | { step: "over" }
  | { step: "running"; runId: string | null; verb: string; done: number; total: number; cancelling: boolean }
  | { step: "done"; text: string; extra: string; undo: Undo | null }
  | { step: "error"; message: string; code?: string };

const verbOf = (what: RunWhat): string => {
  switch (what.kind) {
    case "bulk":
      if (what.tagKind === "tag") return what.action === "link" ? "Tagging" : "Removing the tag";
      return what.action === "link" ? "Adding to the album" : "Removing from the album";
    case "delete": return "Deleting";
    case "merge": return "Merging";
    case "book": return { book_add: "Adding to the book", book_remove_added: "Removing from the book", book_hide: "Hiding in the book", book_show: "Showing in the book" }[what.action];
    case "undo": return "Undoing";
  }
};

/** The fixed book run sentences of VV-0361-POLICY-045 (i), word for word ("1 item" singular). */
export function bookSentence(action: BulkBookAction, name: string, changed: number, already: number): string {
  switch (action) {
    case "book_add": return `Added ${itemsText(changed)} to the book of ${name}; ${groupDigits(already)} ${already === 1 ? "was" : "were"} in it already.`;
    case "book_remove_added": return `Removed ${itemsText(changed)} from the book of ${name}.`;
    case "book_hide": return `Hidden ${itemsText(changed)} in the book of ${name}.`;
    case "book_show": return `Shown ${itemsText(changed)} in the book of ${name} again.`;
  }
}

/** The fixed status sentences of VV-0360-POLICY-027 (f). */
export function doneSentence(what: RunWhat, report: BulkReport | null): string {
  const changed = report?.changed ?? 0;
  switch (what.kind) {
    case "bulk":
      if (what.tagKind === "tag") return what.action === "link" ? `Added the tag ${what.name} to ${itemsText(changed)}.` : `Removed the tag ${what.name} from ${itemsText(changed)}.`;
      return what.action === "link" ? `Added ${itemsText(changed)} to the album ${what.name}.` : `Removed ${itemsText(changed)} from the album ${what.name}.`;
    case "delete": return what.tagKind === "tag" ? `Deleted the tag ${what.name}.` : `Deleted the album ${what.name}.`;
    case "merge": return `Merged ${what.name} into ${what.target}: ${itemsText(report?.items ?? changed)}.`;
    case "book": return bookSentence(what.action, what.name, changed, report?.already ?? 0);
    case "undo": return `Undone: ${itemsText(changed)} put back.`;
  }
}

/** Counts the done sentence leaves out: items that already had it, and items refused at the 64-tag limit (D5). */
export function extraSentence(what: RunWhat, report: BulkReport | null): string {
  if (!report) return "";
  const refused = report.refused_over_limit
    ? `${itemsText(report.refused_over_limit)} left out: ${report.refused_over_limit === 1 ? "it already carries" : "they already carry"} 64 tags.`
    : "";
  if (what.kind === "undo") return report.already ? `${itemsText(report.already)} changed since and kept.` : "";
  if (what.kind !== "bulk") return refused;
  const already = !report.already ? "" : what.action === "link" ? `${groupDigits(report.already)} already had it.` : `${groupDigits(report.already)} did not have it.`;
  return [already, refused].filter(Boolean).join(" ");
}

/**
 * The line of a cancelled run (D5): the items written come from the run's report, which counts every chunk that
 * was saved; the last progress poll may be a chunk behind.
 */
export function stoppedSentence(report: BulkReport | null, progress: { done: number; total: number } | null): string {
  const written = report ? report.changed : progress?.done ?? null;
  const total = report?.items || progress?.total || 0;
  if (written === null) return "Stopped; what was written stays.";
  return `Stopped after ${groupDigits(written)} of ${groupDigits(Math.max(total, written))}; what was written stays.`;
}

export function askText(ask: RunAsk): { before: string; after: string } {
  if (ask.bucketLabel && ask.target.kind === "selection") {
    return { before: `Tag all ${itemsText(ask.target.ids.length)} in “${ask.bucketLabel}” with`, after: "?" };
  }
  const many = ask.target.kind === "view"
    ? `the ${ask.target.count === null ? "" : `${groupDigits(ask.target.count)}${ask.target.plus ? "+" : ""} `}items of this view`
    : `the ${groupDigits(ask.target.ids.length)} selected ${ask.target.ids.length === 1 ? "item" : "items"}`;
  if (ask.tagKind === "tag") return ask.action === "link" ? { before: `Tag ${many} with`, after: "?" } : { before: "Remove the tag", after: ` from ${many}?` };
  return ask.action === "link" ? { before: `Add ${many} to the album`, after: "?" } : { before: `Remove ${many} from the album`, after: "?" };
}

/** The question of a book run; Add to book… shows a book picker between `before` and `after`. */
export function bookAskText(ask: BookAsk, name: string): { before: string; after: string; hint: string } {
  const many = ask.target.kind === "view"
    ? `the ${ask.target.count === null ? "" : `${groupDigits(ask.target.count)}${ask.target.plus ? "+" : ""} `}items of this view`
    : `the ${groupDigits(ask.target.ids.length)} selected ${ask.target.ids.length === 1 ? "item" : "items"}`;
  switch (ask.book) {
    case "book_add": return { before: `Add ${many} to the book of`, after: "?", hint: "Added items stay in the book whatever their sources do." };
    case "book_remove_added": return { before: `Remove ${many} from the book of ${name}?`, after: "", hint: "Only items you added leave; an item a source brings stays." };
    case "book_hide": return { before: `Hide ${many} in the book of ${name}?`, after: "", hint: "They stay in the gallery, in other books and in the Media Library." };
    case "book_show": return { before: `Show ${many} in the book of ${name} again?`, after: "", hint: "" };
  }
}

export function useTagRuns(request: GalleryRequest, catalog: TagCatalogState, onChanged: (what: { tagRetired?: string; hidden?: boolean }) => void, pollMs = RUN_POLL_MS, subjects: SubjectCatalogState | null = null) {
  const [state, setState] = useState<RunLineState>({ step: "idle" });
  const poll = useRef<RunPoll<BulkReport> | null>(null);
  const stopHide = useRef(false);
  const changed = useRef(onChanged);
  changed.current = onChanged;
  useEffect(() => () => { poll.current?.stop(); stopHide.current = true; }, []);
  // A question about "this view" belongs to the view it was asked for; another view drops it (runs and results stay).
  const viewKey = JSON.stringify(request);
  useEffect(() => {
    setState((current) => (current.step === "confirm" && ("ask" in current ? current.ask.target : current.book.target).kind === "view" ? { step: "idle" } : current));
  }, [viewKey]);

  const running = state.step === "running";

  const track = useCallback((runId: string, what: RunWhat, total: number) => {
    poll.current?.stop();
    setState({ step: "running", runId, verb: verbOf(what), done: 0, total, cancelling: false });
    poll.current = pollRun<BulkReport>(runId, {
      onUpdate: (status: RunStatus<BulkReport>) => {
        const progress = status.progress;
        if (status.state === "running") {
          setState((current) => current.step === "running" && current.runId === runId
            ? { ...current, done: progress?.done ?? current.done, total: progress?.total || current.total }
            : current);
          return;
        }
        const report = status.report;
        const undo: Undo | null = what.kind !== "undo" && report?.undo === "available" ? { kind: "run", runId } : null;
        if (status.state === "done") {
          setState({ step: "done", text: doneSentence(what, report), extra: extraSentence(what, report), undo });
        } else if (status.state === "cancelled") {
          setState({ step: "done", text: stoppedSentence(report, progress), extra: extraSentence(what, report), undo });
        } else {
          setState({ step: "error", message: runErrorText(status.error, "The run did not finish."), code: runErrorCode(status.error) });
        }
        changed.current({ tagRetired: status.state === "done" && (what.kind === "delete" || what.kind === "merge") ? what.tagId : undefined });
      },
      onError: (error) => setState({ step: "error", message: `Could not read the run: ${error.message}`, code: error.code }),
    }, { intervalMs: pollMs, view: "gallery" });
  }, [pollMs]);

  const fail = (error: unknown) => {
    const failure = toSourcebookError(error);
    setState({ step: "error", message: failure.message, code: failure.code });
  };

  /** Opens the confirm line; a view known to hold more than 20,000 items is refused before anything starts. */
  const ask = useCallback((next: RunAsk, tagId = "") => {
    if (running) return;
    if (next.target.kind === "view" && next.target.count !== null && !next.target.plus && next.target.count > MAX_VIEW_ITEMS) { setState({ step: "over" }); return; }
    if (next.target.kind === "selection" && (next.target.ids.length === 0 || next.target.ids.length > MAX_SELECTION)) return;
    const choices = entriesOf(catalog, next.tagKind);
    const preset = tagId || (choices.length === 1 ? choices[0].tag_id : "");
    setState({ step: "confirm", ask: next, tagId: preset });
  }, [running, catalog]);

  const choose = useCallback((tagId: string) => setState((current) => (current.step === "confirm" && "ask" in current ? { ...current, tagId } : current)), []);

  /** Opens the confirm line of a book run (selection only in this packet's UI; the backend also takes a view). */
  const askBook = useCallback((next: BookAsk) => {
    if (running) return;
    if (next.target.kind === "selection" && (next.target.ids.length === 0 || next.target.ids.length > MAX_SELECTION)) return;
    if (next.target.kind === "view" && next.target.count !== null && !next.target.plus && next.target.count > MAX_VIEW_ITEMS) { setState({ step: "over" }); return; }
    const choices = subjects ? sortedSubjects(subjects).filter((entry) => entry.subject_id !== next.exclude) : [];
    const preset = next.book === "book_add" ? (choices.length === 1 ? choices[0].subject_id : "") : next.subjectId ?? "";
    setState({ step: "confirm", book: next, subjectId: preset });
  }, [running, subjects]);

  const chooseBook = useCallback((subjectId: string) => setState((current) => (current.step === "confirm" && "book" in current ? { ...current, subjectId } : current)), []);

  const acceptBook = useCallback(async () => {
    if (state.step !== "confirm" || !("book" in state) || !state.subjectId) return;
    const { book: asked, subjectId } = state;
    const what: RunWhat = { kind: "book", action: asked.book, name: subjects ? labelOf(subjects, subjectId) : "" };
    const total = asked.target.kind === "selection" ? asked.target.ids.length : asked.target.count ?? 0;
    try {
      const target = asked.target.kind === "selection" ? { item_ids: [...asked.target.ids] } : { view: request };
      const { run_id: runId } = await startBookBulk(asked.book, subjectId, target);
      track(runId, what, total);
    } catch (error) {
      fail(error);
    }
  }, [state, subjects, request, track]);

  const accept = useCallback(async () => {
    if (state.step === "confirm" && "book" in state) { await acceptBook(); return; }
    if (state.step !== "confirm" || !("ask" in state) || !state.tagId) return;
    const { ask: asked, tagId } = state;
    const entry = entryById(catalog, tagId);
    const what: RunWhat = { kind: "bulk", action: asked.action, tagKind: asked.tagKind, name: entry?.name ?? "" };
    const total = asked.target.kind === "selection" ? asked.target.ids.length : asked.target.count ?? 0;
    try {
      const target = asked.target.kind === "selection" ? { item_ids: [...asked.target.ids] } : { view: request };
      const { run_id: runId } = await startBulk(asked.action, tagId, target);
      track(runId, what, total);
    } catch (error) {
      fail(error);
    }
  }, [state, catalog, request, track, acceptBook]);

  const retire = useCallback(async (entry: TagEntry, into: TagEntry | null) => {
    if (running) return;
    const what: RunWhat = into
      ? { kind: "merge", tagKind: entry.kind, name: entry.name, target: into.name, tagId: entry.tag_id }
      : { kind: "delete", tagKind: entry.kind, name: entry.name, tagId: entry.tag_id };
    try {
      const { run_id: runId } = await startTagRetire(entry.tag_id, into?.tag_id ?? null);
      track(runId, what, entry.count ?? 0);
    } catch (error) {
      fail(error);
    }
  }, [running, track]);

  /** Hide everywhere for picked items: sourcebook.item.hidden.set in chunks of 200, with a session Undo. */
  const hide = useCallback(async (ids: string[], hidden = true): Promise<string[]> => {
    if (running || ids.length === 0) return [];
    stopHide.current = false;
    const flipped: string[] = [];
    setState({ step: "running", runId: null, verb: hidden ? "Hiding" : "Showing again", done: 0, total: ids.length, cancelling: false });
    try {
      for (let start = 0; start < ids.length; start += TAG_CHUNK_ITEMS) {
        if (stopHide.current) break;
        const answer = await setHiddenEverywhere(ids.slice(start, start + TAG_CHUNK_ITEMS), hidden);
        flipped.push(...answer.changed);
        const done = Math.min(ids.length, start + TAG_CHUNK_ITEMS);
        setState((current) => (current.step === "running" && current.runId === null ? { ...current, done } : current));
      }
      const stopped = stopHide.current && flipped.length < ids.length;
      const text = hidden ? `Hidden everywhere: ${itemsText(flipped.length)}.` : `Shown again: ${itemsText(flipped.length)}.`;
      setState({ step: "done", text: stopped ? `Stopped. ${text}` : text, extra: "", undo: hidden && flipped.length ? { kind: "hide", ids: flipped } : null });
    } catch (error) {
      const failure = toSourcebookError(error);
      setState({ step: "done", text: hidden ? `Hidden everywhere: ${itemsText(flipped.length)}.` : `Shown again: ${itemsText(flipped.length)}.`, extra: failure.message, undo: hidden && flipped.length ? { kind: "hide", ids: flipped } : null });
    }
    changed.current({ hidden: true });
    return flipped;
  }, [running]);

  /** Rename is a single save; its status line carries the rename Undo (VV-0360-POLICY-027 g). */
  const renamed = useCallback((tagId: string, tagKind: TagKind, from: string, to: string, rev: number) => {
    setState({ step: "done", text: `Renamed ${from} to ${to}.`, extra: "", undo: { kind: "rename", tagId, tagKind, from, to, rev } });
  }, []);

  const undo = useCallback(async () => {
    if (state.step !== "done" || !state.undo) return;
    const target = state.undo;
    if (target.kind === "hide") { await hide(target.ids, false); return; }
    if (target.kind === "rename") {
      try {
        await defineTag({ tag_id: target.tagId, kind: target.tagKind, name: target.from, expected_rev: target.rev });
        setState({ step: "done", text: `Renamed ${target.to} to ${target.from}.`, extra: "", undo: null });
        changed.current({});
      } catch (error) {
        fail(error);
      }
      return;
    }
    try {
      const { run_id: runId } = await startBulkUndo(target.runId);
      track(runId, { kind: "undo" }, 0);
    } catch (error) {
      fail(error);
    }
  }, [state, hide, track]);

  /** Cancel: closes a question or result; stops a running run after its current chunk. */
  const cancel = useCallback(() => {
    if (state.step === "running") {
      if (state.runId === null) { stopHide.current = true; return; }
      setState({ ...state, cancelling: true });
      void cancelRun(state.runId, "gallery").catch((error) => fail(error));
      return;
    }
    setState({ step: "idle" });
  }, [state]);

  return { state, running, ask, choose, askBook, chooseBook, accept, retire, hide, renamed, undo, cancel, close: () => setState({ step: "idle" }), report: fail };
}

export type TagRuns = ReturnType<typeof useTagRuns>;

/** The one status line under the toolbar while a question, run or result is shown. */
export function BulkRunLine({ runs, catalog, subjects = null }: { runs: TagRuns; catalog: TagCatalogState; subjects?: SubjectCatalogState | null }) {
  const { state } = runs;
  const button = (label: string, id: string, effect: "read_only" | "reversible_state_change", onClick: () => void, primary = false, disabled = false) =>
    <button type="button" className={primary ? "btn-primary" : undefined} disabled={disabled} data-agent-action-id={id} data-agent-effect-class={effect} onClick={onClick}>{label}</button>;
  let body: ReactNode = null;
  switch (state.step) {
    case "idle":
      return null;
    case "confirm": {
      if ("book" in state) {
        const ask = state.book;
        const words = bookAskText(ask, subjects ? labelOf(subjects, state.subjectId) : "");
        const choices = subjects ? sortedSubjects(subjects).filter((entry) => entry.subject_id !== ask.exclude) : [];
        body = ask.book === "book_add" && choices.length === 0
          ? <><span className="sb-say sb-say-warn">There are no other subjects yet. The Subjects tab makes one.</span>{button("Close", SB_IDS.runCancel, "read_only", runs.cancel)}</>
          : <>
            <span>{words.before}</span>
            {ask.book === "book_add" ? <select aria-label="Book to add to" value={state.subjectId} data-agent-action-id={SB_IDS.bookPicker} data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => runs.chooseBook(event.currentTarget.value)}>
              <option value="">Choose a subject</option>
              {choices.map((entry) => <option key={entry.subject_id} value={entry.subject_id}>{subjects ? subjectLabel(subjects, entry) : entry.name}</option>)}
            </select> : null}
            {words.after ? <span>{words.after}</span> : null}
            {button("Confirm", SB_IDS.runConfirm, "reversible_state_change", () => void runs.accept(), true, !state.subjectId)}
            {button("Cancel", SB_IDS.runCancel, "read_only", runs.cancel)}
            {words.hint ? <span className="sb-muted">{words.hint}</span> : null}
          </>;
        break;
      }
      const { ask } = state;
      const words = askText(ask);
      const choices = entriesOf(catalog, ask.tagKind);
      const pickerId = ask.tagKind === "tag" ? SB_IDS.tagPicker : SB_IDS.albumPicker;
      body = choices.length === 0
        ? <><span className="sb-say sb-say-warn">{ask.tagKind === "tag" ? "There are no tags yet. Open a picture and use + Add tag to make one." : "There are no albums yet. Album ▾ > New album… makes one."}</span>{button("Close", SB_IDS.runCancel, "read_only", runs.cancel)}</>
        : <>
          <span>{words.before}</span>
          <select aria-label={ask.tagKind === "tag" ? "Tag" : "Album"} value={state.tagId} data-agent-action-id={pickerId} data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => runs.choose(event.currentTarget.value)}>
            <option value="">{ask.tagKind === "tag" ? "Choose a tag" : "Choose an album"}</option>
            {choices.map((entry) => <option key={entry.tag_id} value={entry.tag_id}>{entry.name}</option>)}
          </select>
          <span>{words.after}</span>
          {button("Confirm", SB_IDS.runConfirm, "reversible_state_change", () => void runs.accept(), true, !state.tagId)}
          {button("Cancel", SB_IDS.runCancel, "read_only", runs.cancel)}
          <span className="sb-muted">{ask.bucketLabel ? "Includes bucket images outside the current view." : ask.target.kind === "view" ? "Every item of the view is changed, not only the ones on screen." : "Only the picked items are changed."}</span>
        </>;
      break;
    }
    case "over":
      body = <><span className="sb-say sb-say-warn">{VIEW_OVER_TEXT}.</span>{button("Close", SB_IDS.runCancel, "read_only", runs.cancel)}</>;
      break;
    case "running": {
      const total = Math.max(state.total, state.done);
      body = <>
        <span>{state.verb} <strong>{groupDigits(state.done)} of {groupDigits(total)}</strong>…</span>
        <span className="sb-progress" aria-hidden="true"><span style={{ width: `${total ? Math.min(100, Math.round((state.done / total) * 100)) : 0}%` }} /></span>
        {button(state.cancelling ? "Stopping…" : "Cancel", SB_IDS.runCancel, "read_only", runs.cancel, false, state.cancelling)}
      </>;
      break;
    }
    case "done": {
      const undo = state.undo;
      const undoId = undo?.kind === "hide" ? SB_IDS.selectionHideUndo : undo?.kind === "rename" ? SB_IDS.tagsRenameUndo : SB_IDS.runUndo;
      body = <>
        <span className="sb-say sb-say-ok" data-testid="sb-gallery-run-text">{state.text}</span>
        {state.extra ? <span className="sb-muted">{state.extra}</span> : null}
        {undo ? button("Undo", undoId, "reversible_state_change", () => void runs.undo()) : null}
        {undo ? <span className="sb-muted">Undo is available until VoxVulgi closes.</span> : null}
        {button("Close", SB_IDS.runCancel, "read_only", runs.cancel)}
      </>;
      break;
    }
    case "error":
      body = <><span className="sb-say sb-say-stop">{state.message}</span>{button("Close", SB_IDS.runCancel, "read_only", runs.cancel)}</>;
      break;
  }
  return <div className="sb-runline" role="status" data-testid="sb-gallery-run-line" data-run-state={state.step} data-error-code={state.step === "error" ? state.code : undefined}>{body}</div>;
}
