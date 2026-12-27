import { useEffect, useState } from "react";
import { SB_IDS, groupDigits, idFor } from "./galleryModel";
import { toSourcebookError } from "./sourcebookApi";
import {
  ADD_KINDS,
  ADD_WORDS,
  MAX_NOTE_CHARS,
  addOutcome,
  addSource,
  knownText,
  listSubjectSources,
  shownLabel,
  shownLink,
  sourceByText,
  sourceKindText,
  throughText,
  type AddKind,
  type ListedSource,
  type OtherSource,
  type SourceAddAnswer,
} from "./sourcesApi";

/**
 * WP-0373 MT-01 subject page parts (VV-0373-POLICY-002 to 005): the read of sourcebook.sources.list behind the other-sources
 * list (again whenever the page reads the subject again, so also after an add), the "Add a source…" form (a row under the
 * Sources head, placed like the event page's Attach… form) and the list of the sources the Sources table and the out-of-reach
 * block do not show: sites, pages, videos and what a group brings. The list is plain lines and nothing in it scrolls. A row the
 * subject itself owns has Unlink (the page saves it like any unlink); a row a group brings has none.
 */
export type SubjectSourcesState = { rows: ListedSource[]; more: boolean; error: string };

export function useSubjectSources(subjectId: string, readKey: unknown): SubjectSourcesState | null {
  const [state, setState] = useState<(SubjectSourcesState & { subjectId: string }) | null>(null);

  useEffect(() => { setState(null); }, [subjectId]);
  useEffect(() => {
    if (readKey === null) return;
    let live = true;
    listSubjectSources(subjectId)
      .then((next) => { if (live) setState({ subjectId, rows: next.rows, more: next.more, error: "" }); })
      .catch((failure: unknown) => {
        // A failed read keeps the rows of the last good one and says so.
        if (live) setState((current) => ({ subjectId, rows: current?.subjectId === subjectId ? current.rows : [], more: false, error: toSourcebookError(failure).message }));
      });
    return () => { live = false; };
  }, [subjectId, readKey]);

  return state && state.subjectId === subjectId ? state : null;
}

/**
 * Kind, Link, Note, Add and Cancel. A refusal shows the backend's sentence under the fields and keeps what was typed; so does
 * an account VoxVulgi already knows from a subscription or an old job, which this save does not link, and a source listed
 * already when a note was typed (the note is not saved then).
 */
export function AddSourceForm({ subjectId, disabled, listedKeys, clearKey, onClose, onAdded }: {
  subjectId: string;
  disabled: boolean;
  /** Changes when the page starts a save of its own (an Unlink, an Undo): the form's line of its last save goes; what was typed stays. */
  clearKey: number;
  /** The source keys of the subject's own sources as the page last read them: a save of one of them says Already listed. */
  listedKeys: ReadonlySet<string>;
  onClose: () => void;
  /** After a save that listed or linked the source: the page reads the subject and its sources again. */
  onAdded: (answer: SourceAddAnswer) => void;
}) {
  const [kind, setKind] = useState<AddKind>("account");
  const [link, setLink] = useState("");
  const [note, setNote] = useState("");
  const [saving, setSaving] = useState(false);
  const [refusal, setRefusal] = useState<{ text: string; code: string } | null>(null);
  const [done, setDone] = useState("");
  const [known, setKnown] = useState("");
  const noteOver = Array.from(note).length > MAX_NOTE_CHARS;
  const canAdd = !disabled && !saving && link.trim() !== "" && !noteOver;

  async function add() {
    if (!canAdd) return;
    setSaving(true);
    setRefusal(null);
    setDone("");
    setKnown("");
    try {
      const answer = await addSource(subjectId, link.trim(), kind, note);
      const outcome = addOutcome(answer, listedKeys);
      if (outcome === "known") {
        setKnown(knownText(answer));
      } else if (outcome === "already" && note.trim()) {
        // The source was listed already, so the typed note was not saved: it stays in the field and the line says so.
        setDone(ADD_WORDS.already_note);
        onAdded(answer);
      } else {
        setDone(outcome === "added" ? ADD_WORDS.added : ADD_WORDS.already);
        setLink("");
        setNote("");
        onAdded(answer);
      }
    } catch (error) {
      const failure = toSourcebookError(error);
      setRefusal({ text: failure.message, code: failure.code });
    } finally {
      setSaving(false);
    }
  }
  const onEnter = (event: { key: string; preventDefault: () => void }) => { if (event.key === "Enter") { event.preventDefault(); void add(); } };
  const edit = () => { setRefusal(null); setDone(""); setKnown(""); };
  useEffect(() => { setRefusal(null); setDone(""); setKnown(""); }, [clearKey]);

  return <div className="sb-srcaddform" role="group" aria-label={ADD_WORDS.title} data-testid="sb-source-add-form">
    <label htmlFor="sb-source-add-kind-input">{ADD_WORDS.kind}</label>
    <select id="sb-source-add-kind-input" value={kind} disabled={saving} data-agent-action-id={SB_IDS.sourceAddKind} data-agent-effect-class="read_only" data-agent-input-kind="select"
      onChange={(event) => { setKind(event.currentTarget.value as AddKind); edit(); }}>
      {ADD_KINDS.map((entry) => <option key={entry.id} value={entry.id}>{entry.label}</option>)}
    </select>
    <label htmlFor="sb-source-add-link-input">{ADD_WORDS.link}</label>
    <input id="sb-source-add-link-input" type="text" className="sb-srcadd-link" value={link} placeholder="https://…" spellCheck={false} disabled={saving}
      data-agent-action-id={SB_IDS.sourceAddLink} data-agent-effect-class="read_only" data-agent-input-kind="text"
      onChange={(event) => { setLink(event.currentTarget.value); edit(); }} onKeyDown={onEnter} />
    <label htmlFor="sb-source-add-note-input">{ADD_WORDS.note}</label>
    <input id="sb-source-add-note-input" type="text" className="sb-srcadd-note" value={note} placeholder={ADD_WORDS.note_hint} maxLength={MAX_NOTE_CHARS} disabled={saving}
      data-agent-action-id={SB_IDS.sourceAddNote} data-agent-effect-class="read_only" data-agent-input-kind="text"
      onChange={(event) => { setNote(event.currentTarget.value); edit(); }} onKeyDown={onEnter} />
    <button type="button" className="btn-primary" disabled={!canAdd} data-agent-action-id={SB_IDS.sourceAddSave} data-agent-effect-class="reversible_state_change" onClick={() => void add()}>{saving ? ADD_WORDS.adding : ADD_WORDS.add}</button>
    <button type="button" data-agent-action-id={SB_IDS.sourceAddCancel} data-agent-effect-class="read_only" onClick={onClose}>{ADD_WORDS.cancel}</button>
    {refusal ? <span className="sb-say sb-say-stop sb-wide-line" role="alert" data-testid="sb-source-add-refusal" data-error-code={refusal.code}>{refusal.text}</span> : null}
    {known ? <span className="sb-say sb-say-warn sb-wide-line" role="status" data-testid="sb-source-add-known">{known}</span> : null}
    {done ? <span className="sb-say sb-say-info sb-wide-line" role="status" data-testid="sb-source-add-done">{done}</span> : null}
    {refusal || done || known ? null : <span className="sb-muted sb-wide-line">{ADD_WORDS.hint}</span>}
  </div>;
}

/**
 * Two parts, each under its heading and absent when empty: "Added sources (N)", the subject's own rows with Unlink, and under it
 * "Through groups (M)", the rows a group brings, without Unlink. One line a source: "Site · label · link · added by you · through
 * ODD YOUTH · out of reach · Unlink", the note under it on at most two lines (the whole note is in the element and in its title).
 */
export function OtherSources({ sources, more, error, disabled, groupName, onUnlink }: {
  sources: readonly OtherSource[];
  more: boolean;
  error: string;
  disabled: boolean;
  groupName: (subjectId: string) => string;
  /** Unlinks a source the subject itself owns; the page saves it and reads the list again. */
  onUnlink: (source: OtherSource) => void;
}) {
  if (!sources.length && !error) return null;
  const own = sources.filter((source) => !source.through_group);
  const viaGroups = sources.filter((source) => source.through_group);
  const part = (rows: readonly OtherSource[], head: string, title: string, headId: string, listId: string, last: boolean) => (rows.length ? <>
    <h3 className="sb-section sb-othersrc-head" data-testid={headId}>{head.replace("{n}", groupDigits(rows.length))}</h3>
    <ul className="sb-othersrc" aria-label={title} data-testid={listId}>
      {rows.map((source) => {
        const by = sourceByText(source);
        const through = throughText(source, groupName);
        const label = shownLabel(source);
        return <li key={source.source_key} data-testid={`sb-other-source-${source.source_key}`} data-source-key={source.source_key}>
          <span className="sb-othersrc-kind">{sourceKindText(source.service, source.link)}</span>
          {label ? <strong>{label}</strong> : null}
          <span className="sb-mono" data-testid="sb-source-link">{shownLink(source)}</span>
          {by ? <span className="sb-srcby" data-testid="sb-source-by">{by}</span> : null}
          {through ? <span className="sb-srcby" data-testid="sb-source-through">{through}</span> : null}
          {source.state === "out_of_reach" ? <span className="sb-state sb-state-warn" data-testid="sb-source-reach">{ADD_WORDS.out_of_reach}</span> : null}
          {source.through_group ? null : <button type="button" disabled={disabled} data-agent-action-id={idFor(SB_IDS.sourceUnlink, source.source_key)} data-agent-effect-class="reversible_state_change" onClick={() => onUnlink(source)}>{ADD_WORDS.unlink}</button>}
          {source.note ? <span className="sb-othersrc-note" title={source.note} data-testid="sb-source-note">{source.note}</span> : null}
        </li>;
      })}
      {more && last ? <li className="sb-muted">{ADD_WORDS.more}</li> : null}
    </ul>
  </> : null);
  return <>
    {part(own, ADD_WORDS.other_head, ADD_WORDS.other_title, "sb-other-sources-head", "sb-other-sources", !viaGroups.length)}
    {part(viaGroups, ADD_WORDS.group_head, ADD_WORDS.group_title, "sb-group-sources-head", "sb-group-sources", true)}
    {error ? <p className="sb-say sb-say-stop" role="alert" data-testid="sb-other-sources-error">{ADD_WORDS.read_failed.replace("{sentence}", error)}</p> : null}
  </>;
}
