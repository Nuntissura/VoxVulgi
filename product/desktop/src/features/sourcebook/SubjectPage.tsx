import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import type { GalleryState } from "./Gallery";
import { LinkSubscriptions } from "./LinkSubscriptions";
import { SubjectNoteEditor } from "./NoteEditor";
import { bookUpdateText, useBookUpdate } from "./SubjectMenu";
import { SB_IDS, groupDigits, idFor } from "./galleryModel";
import {
  MAX_NAMES,
  RUN_POLL_MS,
  SUBJECT_KINDS,
  defineSubject,
  isSimilarAnswer,
  linkSources,
  pollRun,
  readSubject,
  runErrorText,
  SourcebookError,
  setMember,
  startBookSync,
  startBulkUndo,
  startSubjectRetire,
  toSourcebookError,
  type RunPoll,
  type SourceEntry,
  type SubjectEntry,
  type SubjectGetAnswer,
  type SubjectKind,
  type SubjectRef,
  type SubjectSource,
} from "./sourcebookApi";
import { BEGIN_WORDS, KIND_WORDS, dayTimeText, labelOf, refIds, serviceWord, sortedSubjects, subjectById, subjectLabel, updatedText } from "./subjectCatalog";
import { tidyTagName } from "./tagCatalog";
import { LinkOutOfReach } from "./LinkOutOfReach";
import { GroupLine, ReadLine, SubjectReach, ownDepth, useSourceDepths } from "./SubjectReach";
import { SOURCE_WORDS, isOutOfReach, linkedOutOfReachText, type OutOfReachSource } from "./coloursApi";
import { AddSourceForm, OtherSources, useSubjectSources } from "./SubjectSources";
import { ADD_WORDS, addSource, readdInput, sourceTitle, splitSources, unlinkEntry, type OtherSource } from "./sourcesApi";

/**
 * WP-0361 subject page (VV-0361-POLICY-020, 028, 045; mock-up states person, names, person-sources, group, link,
 * delete, merge): top to bottom in one scroller, the name line with Edit and the names editor, members or groups,
 * the note, the Sources table with Link a subscription…, the book line with Update now, Open book, Delete… and
 * Merge into…. Every change is one save with Undo on the status line above the scroller; delete and merge are
 * runs whose Undo is sourcebook.bulk.undo.
 * WP-0363 (VV-0363-POLICY-012, 013; decisions subject-page, out-of-reach): each readable source's read line under "Linked", a
 * person's group line, and linked out-of-reach accounts out of the table in their own block with Unlink and "Link accounts from
 * an old job…" (a drawer in the place of Link a subscription…); linking them answers "Linked N accounts as out of reach." with
 * the status line's Undo, which keeps its Undo when the books are still being updated.
 * WP-0373 MT-01 (VV-0373-POLICY-002 to 005): "Add a source…" next to Link a subscription… opens a form row under the Sources
 * head; who added a source shows on its row; sites, pages, videos and what a group brings are listed under the table, the
 * subject's own with Unlink and the status line's Undo.
 */
type Draft = { names: Array<{ name: string; match: boolean }>; kind: SubjectKind; begin: string; error: string; saving: boolean };
type Status = { text: string; error: boolean; code?: string; undo: (() => Promise<void>) | null };
type Retire = { step: "running" | "done" | "undoing"; what: "delete" | "merge"; runId: string; target: string };

export const DELETE_QUESTION = (name: string) => `Delete ${name}? Its book goes; its items stay in the library and in other books.`;
export const NAMES_HINT = "The first name is shown. Names with “Use this name to find titles” on place a group’s videos in a member’s book when the title names them: whole words in Latin script, anywhere in Hangul and other scripts written without spaces.";
const BEGIN_HINT = "YYYY, YYYY-MM or YYYY-MM-DD; shown only, never used for an age";

/** "Summer · person · born 2004 · also known as 써머, Lee Eunseo, 이은서" (VV-0361-POLICY-020). */
export function nameLine(entry: Pick<SubjectEntry, "kind" | "names" | "begin_date" | "name">): string {
  const others = (entry.names ?? []).slice(1).map((name) => name.name);
  return [
    entry.kind,
    entry.begin_date ? `${BEGIN_WORDS[entry.kind].toLowerCase()} ${entry.begin_date}` : "",
    others.length ? `also known as ${others.join(", ")}` : "",
  ].filter(Boolean).join(" · ");
}

/** Refs of a groups or members list as {id, name}: the name from the list of subjects, else the ref's own. */
function refsOf(state: GalleryState["subjectsState"], refs: readonly SubjectRef[] | undefined): Array<{ id: string; name: string }> {
  return refIds(refs).map((id) => {
    const own = (refs ?? []).find((ref) => typeof ref !== "string" && ref.subject_id === id);
    const name = subjectById(state, id)?.name ?? (own && typeof own !== "string" ? own.name : undefined) ?? "…";
    return { id, name };
  });
}

const plural = (count: number, one: string, many: string) => `${groupDigits(count)} ${count === 1 ? one : many}`;

export function SubjectPage(props: {
  subjectId: string;
  gallery: GalleryState;
  onBack: () => void;
  onResearch: (id: string) => void;
  pollMs?: number;
} & ({
  sourcesOnly?: false;
  onOpenBook: (subjectId: string) => void;
  onOpenSources: (id: string) => void;
} | {
  sourcesOnly: true;
  onOpenSource: (sourceKey: string, label: string) => void;
})) {
  const { subjectId, gallery, onBack, sourcesOnly, pollMs = RUN_POLL_MS } = props;
  const catalog = gallery.subjectsState;
  const [answer, setAnswer] = useState<SubjectGetAnswer | null>(null);
  const [loadError, setLoadError] = useState("");
  const [draft, setDraft] = useState<Draft | null>(null);
  const [status, setStatus] = useState<Status | null>(null);
  const [mode, setMode] = useState<{ kind: "delete" } | { kind: "merge"; target: string } | null>(null);
  const [drawer, setDrawer] = useState(false);
  const [reachDrawer, setReachDrawer] = useState(false);
  const [addOpen, setAddOpen] = useState(false);
  // WP-0373: counts the page's own saves, so the add form drops the line of its last save when an Unlink or an Undo starts.
  const [saves, setSaves] = useState(0);
  const [busy, setBusy] = useState(false);
  const [retire, setRetire] = useState<Retire | null>(null);
  const retirePoll = useRef<RunPoll<unknown> | null>(null);
  const live = useRef(true);
  useEffect(() => { live.current = true; return () => { live.current = false; retirePoll.current?.stop(); }; }, []);

  const reload = useCallback(async (track = false) => {
    try {
      const next = await readSubject(subjectId);
      if (!live.current) return;
      setAnswer(next);
      setLoadError("");
      if (track && next.book?.sync_run_id) bookRef.current.track(next.book.sync_run_id);
    } catch (error) {
      if (live.current) setLoadError(toSourcebookError(error).message);
    }
  }, [subjectId]);

  // This subject's book update (Update now, links, the update the backend starts when the page opens) and a
  // member's book update started by a member change on a group's page.
  const book = useBookUpdate(() => { void reload(); void gallery.subjects.refresh(); }, pollMs);
  const other = useBookUpdate(() => { void gallery.subjects.refresh(); }, pollMs);
  const bookRef = useRef(book);
  bookRef.current = book;
  // WP-0363: read again whenever the subject is read again (after a link and at the end of its book update).
  const depths = useSourceDepths(subjectId, sourcesOnly ? answer : null, pollMs);
  // WP-0373: every source of the subject with who added it, read again with the subject (so also after an add).
  const listed = useSubjectSources(subjectId, sourcesOnly ? answer : null);

  useEffect(() => {
    setAnswer(null);
    setDraft(null);
    setMode(null);
    setStatus(null);
    setAddOpen(false);
    void reload(true);
  }, [subjectId, reload]);

  const entry = answer?.subject ?? subjectById(catalog, subjectId);
  const name = entry?.name ?? "…";
  const label = entry ? subjectLabel(catalog, entry as SubjectEntry) : "…";

  /** One save with Undo: the work returns the status sentence and the Undo step; the page and list read again. */
  const save = async (work: () => Promise<Omit<Status, "error"> | null>) => {
    setBusy(true);
    setSaves((count) => count + 1);
    try {
      const done = await work();
      if (done) setStatus({ ...done, error: false });
      void reload();
      void gallery.subjects.refresh();
    } catch (error) {
      const failure = toSourcebookError(error);
      setStatus({ text: failure.message, error: true, code: failure.code, undo: null });
    } finally {
      setBusy(false);
    }
  };
  const undoWith = (step: () => Promise<unknown>) => async () => {
    await save(async () => { await step(); return { text: "Undone.", undo: null }; });
  };

  /* Names, kind and begin date (subject.define with expected_rev). */
  const openEditor = () => {
    if (!entry) return;
    setDraft({ names: (entry.names?.length ? entry.names : [{ name: entry.name, match: true }]).map((n) => ({ name: n.name, match: n.match !== false })), kind: entry.kind, begin: entry.begin_date ?? "", error: "", saving: false });
  };
  const editDraft = (patch: Partial<Draft>) => setDraft((current) => (current ? { ...current, ...patch, error: patch.error ?? "" } : current));
  const editName = (index: number, patch: Partial<{ name: string; match: boolean }>) =>
    setDraft((current) => (current ? { ...current, error: "", names: current.names.map((n, at) => (at === index ? { ...n, ...patch } : n)) } : current));

  async function saveDraft() {
    if (!draft || !answer) return;
    const names = draft.names.map((n) => ({ name: tidyTagName(n.name), match: n.match }));
    if (names.some((n) => !n.name)) { editDraft({ error: "Every name needs at least one character; remove an empty name." }); return; }
    const begin = draft.begin.trim();
    if (begin && !/^\d{4}(-\d{2}(-\d{2})?)?$/.test(begin)) { editDraft({ error: `The date is a year, a year and month or a full date (${BEGIN_HINT.split(";")[0]}).` }); return; }
    const before = answer.subject;
    setDraft({ ...draft, saving: true, error: "" });
    try {
      const saved = await defineSubject({ subject_id: subjectId, kind: draft.kind, names, begin_date: begin || null, expected_rev: before.rev, confirm_duplicate: false });
      if (isSimilarAnswer(saved)) { editDraft({ error: "Another subject of this kind has this name.", saving: false }); return; }
      setDraft(null);
      const previous = { names: (before.names ?? []).map((n) => ({ name: n.name, match: n.match !== false })), kind: before.kind, begin: before.begin_date };
      // A names change of a group member starts her book's update; define answers its run id.
      book.track(saved.sync_run_id);
      setStatus({
        text: `Saved ${names[0].name}.`, error: false,
        undo: undoWith(async () => {
          const back = await defineSubject({ subject_id: subjectId, kind: previous.kind, names: previous.names, begin_date: previous.begin, expected_rev: saved.rev, confirm_duplicate: false });
          if (!isSimilarAnswer(back)) book.track(back.sync_run_id);
        }),
      });
      void reload(true);
      void gallery.subjects.refresh();
    } catch (error) {
      editDraft({ error: toSourcebookError(error).message, saving: false });
    }
  }

  /* Members (person into group only; VV-0361-POLICY-007). */
  async function member(groupId: string, personId: string, linked: boolean, who: string, group: string) {
    await save(async () => {
      const result = await setMember(groupId, personId, linked);
      if (result.sync_run_id) (personId === subjectId ? book : other).track(result.sync_run_id);
      return {
        text: linked ? `Added ${who} to ${group}.` : `Removed ${who} from ${group}.`,
        undo: undoWith(async () => {
          const back = await setMember(groupId, personId, !linked);
          if (back.sync_run_id) (personId === subjectId ? book : other).track(back.sync_run_id);
        }),
      };
    });
  }

  /* Sources (decision sources-and-links): linking reads only; the subscription keeps downloading as before. */
  async function link(entries: Array<Pick<SourceEntry, "service" | "profile_link" | "source_key" | "label">>, linked: boolean): Promise<string | null> {
    let failure: string | null = null;
    await save(async () => {
      try {
        const result = await linkSources(subjectId, entries.map((source) => ({ service: source.service, profile_link: source.profile_link })), linked);
        book.track(result.sync_run_id);
        const moved = entries.filter((source) => result.changed.includes(source.source_key));
        const back = () => linkSources(subjectId, moved.map((source) => ({ service: source.service, profile_link: source.profile_link })), !linked).then((again) => book.track(again.sync_run_id));
        const text = linked
          ? `Linked ${plural(result.changed.length, "source", "sources")}.${result.unchanged.length ? ` ${groupDigits(result.unchanged.length)} were linked already.` : ""}`
          : `Unlinked ${entries.length === 1 ? entries[0].label : plural(result.changed.length, "source", "sources")}.`;
        return { text, undo: moved.length ? undoWith(back) : null };
      } catch (error) {
        failure = toSourcebookError(error).message;
        throw error;
      }
    });
    return failure;
  }

  /*
   * WP-0363 out-of-reach accounts (decision out-of-reach): linked through sourcebook.source.link like any source. Undo unlinks
   * exactly the accounts this link changed; refused as busy while their book update runs (after the write's own retries), it
   * says so and keeps its Undo.
   */
  async function linkReach(entries: OutOfReachSource[]): Promise<string | null> {
    let failure: string | null = null;
    await save(async () => {
      try {
        const result = await linkSources(subjectId, entries.map((source) => ({ service: source.service, profile_link: source.profile_link })), true);
        book.track(result.sync_run_id);
        const moved = entries.filter((source) => result.changed.includes(source.source_key));
        return { text: linkedOutOfReachText(moved.length), undo: moved.length ? reachUndo(moved) : null };
      } catch (error) {
        failure = toSourcebookError(error).message;
        throw error;
      }
    });
    return failure;
  }
  const reachUndo = (moved: OutOfReachSource[]) => {
    const undo = async () => {
      setBusy(true);
      setSaves((count) => count + 1);
      try {
        const back = await linkSources(subjectId, moved.map((source) => ({ service: source.service, profile_link: source.profile_link })), false);
        book.track(back.sync_run_id);
        setStatus({ text: "Undone.", error: false, undo: null });
      } catch (error) {
        const failure = toSourcebookError(error);
        if (failure.code === "BUSY") setStatus({ text: SOURCE_WORDS.oor_undo_busy, error: false, undo });
        else setStatus({ text: failure.message, error: true, code: failure.code, undo: null });
      } finally {
        setBusy(false);
        void reload();
        void gallery.subjects.refresh();
      }
    };
    return undo;
  };

  /*
   * WP-0373 Unlink of a source of the other-sources list, saved like any unlink (sourcebook.source.link with the stored link).
   * Undo of a listing adds it again through sourcebook.source.add with no note: the backend puts the same row back with who
   * added it, when and its note (sourcebook.source.link would make it count instead). A source that is no listing is linked
   * again as before. A listing whose link cannot be given back has no Undo.
   */
  async function unlinkAdded(source: OtherSource) {
    await save(async () => {
      const result = await linkSources(subjectId, [unlinkEntry(source)], false);
      book.track(result.sync_run_id);
      const again = source.listing === false ? null : readdInput(source);
      const back = again
        ? async () => {
          const added = await addSource(subjectId, again.link, again.kind);
          if (added.source_key !== source.source_key) throw new SourcebookError("UNKNOWN", ADD_WORDS.undo_other);
        }
        : source.listing === false ? () => linkSources(subjectId, [unlinkEntry(source)], true).then((linked) => book.track(linked.sync_run_id)) : null;
      return { text: `Unlinked ${sourceTitle(source)}.`, undo: back && result.changed.includes(source.source_key) ? undoWith(back) : null };
    });
  }

  async function updateNow() {
    try {
      const { run_id: runId } = await startBookSync(subjectId);
      book.track(runId);
    } catch (error) {
      book.fail(error);
    }
  }

  /* Delete and merge: subject_retire runs; Undo is the run's bulk.undo (decision retire-and-undo). */
  const followRetire = (runId: string, what: Retire["what"], target: string, undoing = false) => {
    retirePoll.current?.stop();
    setRetire({ step: undoing ? "undoing" : "running", what, runId, target });
    retirePoll.current = pollRun(runId, {
      onUpdate: (state) => {
        if (state.state === "running") return;
        void gallery.subjects.refresh();
        if (state.state !== "done") {
          setRetire(null);
          setStatus({ text: runErrorText(state.error, undoing ? "The Undo did not finish." : "The subject could not be changed."), error: true, undo: null });
          void reload();
          return;
        }
        if (undoing) { setRetire(null); setStatus({ text: "Undone.", error: false, undo: null }); void reload(); return; }
        setRetire({ step: "done", what, runId, target });
        setStatus({
          text: what === "delete" ? `Deleted ${label}.` : `Merged ${label} into ${target}.`, error: false,
          undo: async () => {
            try {
              const { run_id: undoId } = await startBulkUndo(runId);
              followRetire(undoId, what, target, true);
            } catch (error) {
              const failure = toSourcebookError(error);
              setStatus({ text: failure.message, error: true, code: failure.code, undo: null });
            }
          },
        });
      },
      onError: (error) => { setRetire(null); setStatus({ text: `Could not read the run: ${error.message}`, error: true, code: error.code, undo: null }); },
    }, { intervalMs: pollMs, view: "subjects" });
  };

  async function retireSubject(into: string | null) {
    setMode(null);
    try {
      const { run_id: runId } = await startSubjectRetire(subjectId, into);
      followRetire(runId, into ? "merge" : "delete", into ? labelOf(catalog, into) : "");
    } catch (error) {
      const failure = toSourcebookError(error);
      setStatus({ text: failure.message, error: true, code: failure.code, undo: null });
    }
  }

  const statusLine = <>
    {status ? <span className={`sb-say ${status.error ? "sb-say-stop" : "sb-say-info"}`} role={status.error ? "alert" : "status"} data-testid="sb-subject-status" data-error-code={status.error ? status.code : undefined}>
      {status.text}{!status.error && (book.running || other.running) ? ` ${book.running ? bookUpdateText(book.update) : bookUpdateText(other.update).replace("this book", "the member’s book")}` : ""}
      {status.undo ? <> <button type="button" className="sb-btn-small" disabled={busy || retire?.step === "running" || retire?.step === "undoing"} data-agent-action-id={SB_IDS.subjectUndo} data-agent-effect-class="reversible_state_change" onClick={() => void status.undo?.()}>Undo</button></> : null}
    </span> : null}
    {retire?.step === "running" || retire?.step === "undoing" ? <span className="sb-say sb-say-info" role="status">{retire.step === "undoing" ? "Undoing…" : retire.what === "delete" ? "Deleting…" : "Merging…"}</span> : null}
  </>;

  const head = <div className="sb-subject-head">
    {sourcesOnly ? <button type="button" data-agent-action-id="sb-sources-identity" data-agent-effect-class="read_only" onClick={onBack}>View subject</button> :
      <button type="button" data-agent-action-id={SB_IDS.subjectBack} data-agent-effect-class="read_only" onClick={onBack}>← Subjects</button>}
    {statusLine}
  </div>;

  if (!answer && loadError) {
    return <div className="sb-subjects" data-testid="sb-subject-page">{head}<p className="sb-say sb-say-stop" role="alert">Could not read the subject: {loadError}</p></div>;
  }
  if (retire?.step === "done" || (answer && answer.subject.state !== "active")) {
    const merged = answer?.subject.state === "merged" || retire?.what === "merge";
    return <div className="sb-subjects" data-testid="sb-subject-page">{head}
      <div className="sb-subject-page"><p className="sb-muted" data-testid="sb-subject-retired">{merged ? `${name} is merged; its names, sources and members moved to the other subject. Undo brings both back.` : `${name} is deleted: it left every list, filter, count and update. Its links, members, book and note are kept and come back with Undo.`}</p></div>
    </div>;
  }
  if (!answer || !entry) return <div className="sb-subjects" data-testid="sb-subject-page">{head}<p className="sb-muted">Loading…</p></div>;

  const kind = answer.subject.kind;
  const groups = refsOf(catalog, answer.groups);
  const members = refsOf(catalog, answer.members);
  // WP-0373: one row per source key. A site, page or video and every source only sourcebook.sources.list names go to the list
  // under the table; the others keep their row here, with who added them.
  const sources = splitSources(answer.sources.filter((source) => source.linked !== false), listed?.rows ?? []);
  const allLinked = sources.kept;
  const ownKeys = new Set([...sources.kept, ...sources.other.filter((source) => !source.through_group)].map((source) => source.source_key));
  const groupName = (id: string) => groups.find((group) => group.id === id)?.name ?? subjectById(catalog, id)?.name ?? "";
  // WP-0363: linked out-of-reach accounts leave the table for their block (also when the depth read failed: by service).
  const outOfReach = allLinked.filter((source) => isOutOfReach(source, ownDepth(depths, source.source_key)?.group));
  const linkedSources = allLinked.filter((source) => !outOfReach.includes(source));
  const groupChoices = sortedSubjects(catalog).filter((other) => other.kind === "group" && !groups.some((group) => group.id === other.subject_id));
  const memberChoices = sortedSubjects(catalog).filter((other) => other.kind === "person" && !members.some((person) => person.id === other.subject_id));
  const mergeTargets = sortedSubjects(catalog).filter((other) => other.kind === kind && other.subject_id !== subjectId);
  const disabled = busy || retire !== null;

  const editor = draft ? <div className="sb-names" data-testid="sb-subject-names">
    <p className="sb-names-head"><strong>Names</strong> <span className="sb-muted">{NAMES_HINT}</span></p>
    <ol className="sb-namelist">
      {draft.names.map((n, index) => <li key={index} className="sb-namerow">
        <span className="sb-nameno">{index + 1}</span>
        <input type="text" value={n.name} aria-label={`Name ${index + 1}`} data-agent-action-id={idFor(SB_IDS.subjectNameInput, String(index))} data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" onChange={(event) => editName(index, { name: event.currentTarget.value })} />
        <label className="sb-switch"><input type="checkbox" checked={n.match} data-agent-action-id={idFor(SB_IDS.subjectNameMatch, String(index))} data-agent-effect-class="reversible_state_change" onChange={(event) => editName(index, { match: event.currentTarget.checked })} /><span>Use this name to find titles</span></label>
        <button type="button" disabled={index === 0} data-agent-action-id={idFor(SB_IDS.subjectNameUp, String(index))} data-agent-effect-class="reversible_state_change"
          onClick={() => setDraft((current) => (current ? { ...current, names: current.names.map((x, at) => (at === index - 1 ? current.names[index] : at === index ? current.names[index - 1] : x)) } : current))}>Move up</button>
        <button type="button" disabled={draft.names.length <= 1} data-agent-action-id={idFor(SB_IDS.subjectNameRemove, String(index))} data-agent-effect-class="reversible_state_change"
          onClick={() => setDraft((current) => (current ? { ...current, names: current.names.filter((_, at) => at !== index) } : current))}>Remove</button>
      </li>)}
    </ol>
    <button type="button" disabled={draft.names.length >= MAX_NAMES} data-agent-action-id={SB_IDS.subjectNameAdd} data-agent-effect-class="reversible_state_change" onClick={() => setDraft((current) => (current ? { ...current, names: [...current.names, { name: "", match: true }] } : current))}>Add name</button>
    <div className="sb-namerow sb-kindrow">
      <label className="sb-inline">Kind
        <select value={draft.kind} aria-label="Kind" data-agent-action-id={SB_IDS.subjectKind} data-agent-effect-class="reversible_state_change" data-agent-input-kind="select" onChange={(event) => editDraft({ kind: event.currentTarget.value as SubjectKind })}>
          {SUBJECT_KINDS.map((k) => <option key={k} value={k}>{KIND_WORDS[k]}</option>)}
        </select>
      </label>
      <label className="sb-inline">{BEGIN_WORDS[draft.kind]}
        <input type="text" value={draft.begin} aria-label={BEGIN_WORDS[draft.kind]} placeholder="YYYY" data-agent-action-id={SB_IDS.subjectBegin} data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" onChange={(event) => editDraft({ begin: event.currentTarget.value })} />
      </label>
      <span className="sb-muted">{BEGIN_HINT}</span>
    </div>
    {draft.error ? <p className="sb-say sb-say-stop" role="alert">{draft.error}</p> : null}
    <div className="sb-namerow">
      <button type="button" className="btn-primary" disabled={draft.saving} data-agent-action-id={SB_IDS.subjectSave} data-agent-effect-class="reversible_state_change" onClick={() => void saveDraft()}>{draft.saving ? "Saving…" : "Save"}</button>
      <button type="button" data-agent-action-id={SB_IDS.subjectNamesCancel} data-agent-effect-class="read_only" onClick={() => setDraft(null)}>Cancel</button>
    </div>
  </div> : null;

  const memberRow: ReactNode = kind === "person"
    ? <div className="sb-subject-row" data-testid="sb-subject-groups">
      <span className="sb-lbl">Member of:</span>
      {groups.map((group) => <span key={group.id} className="sb-chip">{group.name}
        <button type="button" className="sb-chip-x" disabled={disabled} aria-label={`Remove ${name} from ${group.name}`} data-agent-action-id={idFor(SB_IDS.subjectGroupRemove, group.id)} data-agent-effect-class="reversible_state_change" onClick={() => void member(group.id, subjectId, false, name, group.name)}>×</button>
      </span>)}
      <select value="" aria-label="Add to a group" disabled={disabled || !groupChoices.length} data-agent-action-id={SB_IDS.subjectGroupAdd} data-agent-effect-class="reversible_state_change" data-agent-input-kind="select"
        onChange={(event) => { const id = event.currentTarget.value; if (id) void member(id, subjectId, true, name, subjectById(catalog, id)?.name ?? ""); }}>
        <option value="">{groupChoices.length ? "+ Add to a group…" : "+ Add to a group… (no groups yet)"}</option>
        {groupChoices.map((group) => <option key={group.subject_id} value={group.subject_id}>{group.name}</option>)}
      </select>
    </div>
    : kind === "group"
      ? <div className="sb-subject-row" data-testid="sb-subject-members">
        <span className="sb-lbl">Members:</span>
        {members.map((person) => <span key={person.id} className="sb-chip">{person.name}
          <button type="button" className="sb-chip-x" disabled={disabled} aria-label={`Remove ${person.name} from ${name}`} data-agent-action-id={idFor(SB_IDS.subjectMemberRemove, person.id)} data-agent-effect-class="reversible_state_change" onClick={() => void member(subjectId, person.id, false, person.name, name)}>×</button>
        </span>)}
        <select value="" aria-label="Add member" disabled={disabled || !memberChoices.length} data-agent-action-id={SB_IDS.subjectMemberAdd} data-agent-effect-class="reversible_state_change" data-agent-input-kind="select"
          onChange={(event) => { const id = event.currentTarget.value; if (id) void member(subjectId, id, true, subjectById(catalog, id)?.name ?? "", name); }}>
          <option value="">{memberChoices.length ? "+ Add member…" : "+ Add member… (no persons yet)"}</option>
          {memberChoices.map((person) => <option key={person.subject_id} value={person.subject_id}>{subjectLabel(catalog, person)}</option>)}
        </select>
        <span className="sb-muted sb-wide-line">A video from the group’s sources enters a member’s book only when its title names that member.</span>
      </div>
      : null;

  const sourceRow = (source: SubjectSource) => {
    const checked = source.subscriptions.map((sub) => sub.last_checked_at_ms ?? 0).filter((ms) => ms > 0);
    return <tr key={source.source_key} className={source.found ? undefined : "sb-row-warn"} data-testid={`sb-subject-source-${source.source_key}`}>
      <td data-label="Source"><strong>{source.label}</strong><span className="sb-mono">{source.profile_link}</span></td>
      <td data-label="Service">{serviceWord(source.service)}</td>
      <td data-label="Subscriptions" className="sb-num">{groupDigits(source.subscriptions.length)}</td>
      <td data-label="In book" className="sb-num">{groupDigits(source.items)}</td>
      <td data-label="Not downloaded yet" className="sb-num">{source.found ? groupDigits(source.not_downloaded) : "–"}</td>
      <td data-label="Last checked">{checked.length ? dayTimeText(Math.max(...checked)) : "–"}</td>
      <td data-label="State"><span className={source.found ? "sb-state sb-state-ok" : "sb-state sb-state-warn"} data-testid="sb-source-state">{source.found ? "Linked" : "Not found in your subscriptions"}</span>{source.found ? <ReadLine depth={ownDepth(depths, source.source_key)} /> : null}{sources.by.has(source.source_key) ? <span className="sb-srcby" data-testid="sb-source-by">{sources.by.get(source.source_key)}</span> : null}</td>
      <td className="sb-rowacts">
        <button type="button" data-agent-action-id={idFor(SB_IDS.subjectSourceView, source.source_key)} data-agent-effect-class="read_only" onClick={() => props.sourcesOnly && props.onOpenSource(source.source_key, source.label)}>Everything from this source</button>
        <button type="button" disabled={disabled} data-agent-action-id={idFor(SB_IDS.subjectUnlink, source.source_key)} data-agent-effect-class="reversible_state_change" onClick={() => void link([source], false)}>Unlink</button>
      </td>
    </tr>;
  };

  const researchLink = <button type="button" data-agent-action-id="sb-dig-toggle" data-agent-effect-class="read_only" onClick={() => props.onResearch(subjectId)}>Sources and leads</button>;
  const counts = answer.book;
  return <div className="sb-subjects" data-testid="sb-subject-page" data-subject-id={subjectId}>
    {head}
    <div className="sb-subject-page" data-agent-scroll-region="true" aria-label={`Subject ${label}`} role="region">
      {sourcesOnly ? <>
        <div className="sb-subject-row sb-sourcehead">
          <h3 className="sb-section">Sources</h3>
          <button type="button" disabled={disabled} data-agent-action-id={SB_IDS.subjectLinkOpen} data-agent-effect-class="read_only" onClick={() => { setReachDrawer(false); setDrawer(true); }}>Link a subscription…</button>
          <button type="button" disabled={disabled} aria-expanded={addOpen} data-agent-action-id={SB_IDS.sourceAddOpen} data-agent-effect-class="read_only" onClick={() => setAddOpen((open) => !open)}>{ADD_WORDS.open}</button>
          {researchLink}
          <span className="sb-muted">Linking starts no download; the archiver keeps fetching as before.</span>
        </div>
        {addOpen ? <AddSourceForm key={`add-${subjectId}`} subjectId={subjectId} disabled={disabled} listedKeys={ownKeys} clearKey={saves} onClose={() => setAddOpen(false)} onAdded={() => { void reload(); void gallery.subjects.refresh(); }} /> : null}
        {linkedSources.length ? <table className="sb-tagtable sb-srctable" data-testid="sb-subject-sources">
          <thead><tr><th scope="col">Source</th><th scope="col">Service</th><th scope="col" className="sb-num">Subscriptions</th><th scope="col" className="sb-num">In book</th><th scope="col" className="sb-num">Not downloaded yet</th><th scope="col">Last checked</th><th scope="col">State</th><th scope="col"><span className="sb-vh">Actions</span></th></tr></thead>
          <tbody>{linkedSources.map(sourceRow)}</tbody>
        </table> : outOfReach.length || sources.other.length ? null : <p className="sb-muted">No sources yet. Link a subscription… lists your YouTube, Instagram, TikTok and Image Archive subscriptions.</p>}
        <OtherSources sources={sources.other} more={listed?.more ?? false} error={listed?.error ?? ""} disabled={disabled} groupName={groupName} onUnlink={(source) => void unlinkAdded(source)} />
        {kind === "person" ? <GroupLine answer={depths} groupName={groupName} /> : null}
        <SubjectReach accounts={outOfReach} disabled={disabled} addedBy={sources.by} onUnlink={(source) => void link([source], false)} onOpen={() => { setDrawer(false); setReachDrawer(true); }} />
      </> : <>
        <div className="sb-nameline">
          <h2 className="sb-subject-name">{name}</h2>
          <span className="sb-muted" data-testid="sb-subject-line">· {draft ? `${entry.kind} · editing` : nameLine(entry)}</span>
          {draft ? null : <button type="button" className="sb-btn-small" disabled={disabled} data-agent-action-id={SB_IDS.subjectEdit} data-agent-effect-class="reversible_state_change" onClick={openEditor}>Edit</button>}
          <button type="button" data-agent-action-id="sb-subject-sources" data-agent-effect-class="read_only" onClick={() => props.onOpenSources(subjectId)}>Manage sources</button>
          {researchLink}
        </div>
        {editor}
        {memberRow}
        <SubjectNoteEditor key={subjectId} subjectId={subjectId} name={name} initial={answer.note} onLostSave={(message) => setStatus({ text: message, error: true, undo: null })} />
        <div className="sb-bookline" data-testid="sb-subject-book-line">
          <strong>{plural(counts.in_book, "item", "items")}</strong>
          <span className="sb-sep" aria-hidden="true">·</span><span>{groupDigits(counts.hidden_in_book)} hidden from this book</span>
          <span className="sb-sep" aria-hidden="true">·</span><span>{groupDigits(counts.undated)} without upload date</span>
          <span className="sb-sep" aria-hidden="true">·</span><span data-testid="sb-book-update" data-update-state={book.update.step}>{book.update.step === "idle" ? updatedText(counts.last_sync_at_ms) : bookUpdateText(book.update)}</span>
          {book.running ? <button type="button" className="sb-btn-small" disabled={book.update.step === "running" && book.update.cancelling} data-agent-action-id={SB_IDS.bookUpdateCancel} data-agent-effect-class="read_only" onClick={book.cancel}>Cancel</button> : null}
          <button type="button" className="sb-btn-small" disabled={book.running || disabled} data-agent-action-id={SB_IDS.subjectSync} data-agent-effect-class="reversible_state_change" onClick={() => void updateNow()}>Update now</button>
        </div>
        <div className="sb-subject-row">
          <button type="button" data-agent-action-id={SB_IDS.subjectOpenBook} data-agent-effect-class="read_only" onClick={() => props.onOpenBook(subjectId)}>Open book</button>
          <button type="button" disabled={disabled} data-agent-action-id={SB_IDS.subjectDelete} data-agent-effect-class="reversible_state_change" onClick={() => setMode({ kind: "delete" })}>Delete…</button>
          <button type="button" disabled={disabled || !mergeTargets.length} data-agent-action-id={SB_IDS.subjectMerge} data-agent-effect-class="reversible_state_change" onClick={() => setMode({ kind: "merge", target: mergeTargets.length === 1 ? mergeTargets[0].subject_id : "" })}>Merge into…</button>
        </div>
        {mode?.kind === "delete" ? <div className="sb-ask" data-testid="sb-subject-delete-ask">
          <span className="sb-say sb-say-warn">{DELETE_QUESTION(name)}</span>
          <button type="button" className="btn-primary" disabled={disabled} data-agent-action-id={SB_IDS.subjectDeleteConfirm} data-agent-effect-class="reversible_state_change" onClick={() => void retireSubject(null)}>Delete</button>
          <button type="button" data-agent-action-id={idFor(SB_IDS.subjectDeleteCancel, subjectId)} data-agent-effect-class="read_only" onClick={() => setMode(null)}>Cancel</button>
        </div> : null}
        {mode?.kind === "merge" ? <div className="sb-ask" data-testid="sb-subject-merge-ask">
          <span>Merge {name} into</span>
          <select value={mode.target} aria-label={`Merge ${name} into`} data-agent-action-id={idFor(SB_IDS.subjectMergeTarget, subjectId)} data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => setMode({ kind: "merge", target: event.currentTarget.value })}>
            <option value="">{`Choose a ${KIND_WORDS[kind].toLowerCase()}`}</option>
            {mergeTargets.map((target) => <option key={target.subject_id} value={target.subject_id}>{subjectLabel(catalog, target)}</option>)}
          </select>
          <button type="button" className="btn-primary" disabled={!mode.target || disabled} data-agent-action-id={SB_IDS.subjectMergeConfirm} data-agent-effect-class="reversible_state_change" onClick={() => void retireSubject(mode.target)}>Merge</button>
          <button type="button" data-agent-action-id={idFor(SB_IDS.subjectMergeCancel, subjectId)} data-agent-effect-class="read_only" onClick={() => setMode(null)}>Cancel</button>
          <span className="sb-muted sb-wide-line">Its names, sources, members and the items you added to or hid from its book move there; {name} is marked merged. Undo brings both back.</span>
        </div> : null}
      </>}
    </div>
    {drawer ? <LinkSubscriptions subjectId={subjectId} onClose={() => setDrawer(false)} onLink={async (entries) => {
      const failure = await link(entries, true);
      if (!failure) setDrawer(false);
      return failure;
    }} /> : null}
    {reachDrawer ? <LinkOutOfReach subjectId={subjectId} onClose={() => setReachDrawer(false)} onLink={async (entries) => {
      const failure = await linkReach(entries);
      if (!failure) setReachDrawer(false);
      return failure;
    }} /> : null}
  </div>;
}
