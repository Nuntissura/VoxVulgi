import { useEffect, useState, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent } from "react";
import type { GalleryState } from "./Gallery";
import { SubjectPage } from "./SubjectPage";
import { SB_IDS, groupDigits, idFor } from "./galleryModel";
import { SUBJECT_KINDS, defineSubject, isSimilarAnswer, toSourcebookError, type SubjectEntry, type SubjectKind } from "./sourcebookApi";
import { KIND_WORDS, duplicateQuestion, refIds, sortedSubjects, sourceCount, subjectById, subjectLabel, subjectsText } from "./subjectCatalog";
import { listedCount, sourcesCellText, type WithListed } from "./sourcesApi";
import { tidyTagName } from "./tagCatalog";

/**
 * WP-0361 Subjects tab (VV-0361-POLICY-019; mock-up states subjects, subject-new): one table (Name, Kind, Groups or
 * Members, Sources, Items in book) with a filter field and "New subject…", an inline row with name, kind and Save. A
 * create whose display name an active subject of the kind holds asks "Make another?" (VV-0361-POLICY-002). Clicking
 * a row opens that subject's page inside the tab, with "← Subjects"; no modal, no boxed panel.
 */
type NewRow = { name: string; kind: SubjectKind; similar: SubjectEntry[] | null; error: string; saving: boolean };

export function SubjectsTab({ gallery, visible, openId, onOpenSubject, onOpenBook, onOpenSources, onResearch }: {
  gallery: GalleryState;
  visible: boolean;
  /** The subject whose page shows, or null for the list. */
  openId: string | null;
  onOpenSubject: (subjectId: string | null) => void;
  onOpenBook: (subjectId: string) => void;
  onResearch: (id: string) => void;
  onOpenSources: (subjectId: string) => void;
}) {
  const catalog = gallery.subjectsState;
  const [text, setText] = useState("");
  const [row, setRow] = useState<NewRow | null>(null);
  useEffect(() => { if (visible) void gallery.subjects.refresh(); }, [visible, gallery.subjects]);

  if (openId) {
    return <SubjectPage key={openId} subjectId={openId} gallery={gallery} onBack={() => { onOpenSubject(null); void gallery.subjects.refresh(); }} onOpenBook={onOpenBook} onOpenSources={onOpenSources} onResearch={onResearch} />;
  }

  const entries = sortedSubjects(catalog, text);
  const editRow = (patch: Partial<NewRow>) => setRow((current) => (current ? { ...current, ...patch } : current));

  async function make() {
    if (!row || row.saving) return;
    const name = tidyTagName(row.name);
    if (!name) { editRow({ error: "Type a name." }); return; }
    editRow({ saving: true, error: "" });
    try {
      const answer = await defineSubject({ subject_id: null, kind: row.kind, names: [{ name, match: true }], begin_date: null, expected_rev: 0, confirm_duplicate: row.similar !== null });
      if (isSimilarAnswer(answer)) { editRow({ similar: answer.similar, saving: false }); return; }
      setRow(null);
      await gallery.subjects.refresh();
      onOpenSubject(answer.subject_id);
    } catch (error) {
      editRow({ error: toSourcebookError(error).message, saving: false });
    }
  }

  /** Groups of a person, members of a group, by name; "–" for other kinds or none. */
  const related = (entry: SubjectEntry) => {
    const ids = entry.kind === "person" ? refIds(entry.groups) : entry.kind === "group" ? refIds(entry.members) : [];
    const names = ids.map((id) => subjectById(catalog, id)?.name).filter((name): name is string => Boolean(name));
    return names.length ? names.join(", ") : "–";
  };
  const open = (entry: SubjectEntry) => onOpenSubject(entry.subject_id);
  const rowClick = (entry: SubjectEntry) => (event: ReactMouseEvent<HTMLTableRowElement>) => {
    if ((event.target as Element).closest("button, input, select")) return;
    open(entry);
  };

  return <div className="sb-subjects" data-testid="sb-subjects-tab">
    <div className="sb-strip">
      <input
        type="search"
        className="sb-subjects-filter"
        value={text}
        placeholder="Filter subjects…"
        aria-label="Filter subjects"
        data-agent-action-id={SB_IDS.subjectsFilter}
        data-agent-effect-class="read_only"
        data-agent-input-kind="text"
        onChange={(event) => setText(event.currentTarget.value)}
      />
      <button type="button" className={row ? "btn-primary" : undefined} disabled={row !== null} data-agent-action-id={SB_IDS.subjectsNew} data-agent-effect-class="reversible_state_change"
        onClick={() => setRow({ name: "", kind: "person", similar: null, error: "", saving: false })}>New subject…</button>
      <span className="sb-count" data-testid="sb-subjects-count">{text.trim() ? `${groupDigits(entries.length)} of ${subjectsText(catalog.subjects.length)}` : subjectsText(catalog.subjects.length)}</span>
      <span className="sb-spacer" />
      <span className="sb-muted">Click a row to open the subject.</span>
    </div>
    {catalog.error && !catalog.loaded ? <p className="sb-say sb-say-stop" role="alert">Could not read the subjects: {catalog.error}</p> : null}
    <div className="sb-subjects-scroll" data-agent-scroll-region="true" aria-label="Subjects" role="region">
      <table className="sb-tagtable sb-subjtable" data-testid="sb-subjects-table">
        <thead><tr><th scope="col">Name</th><th scope="col">Kind</th><th scope="col">Groups or Members</th><th scope="col" className="sb-num">Sources</th><th scope="col" className="sb-num">Items in book</th></tr></thead>
        <tbody>
          {row ? <tr className="sb-row-on sb-rowx" data-testid="sb-subjects-new-row"><td colSpan={5}>
            <span className="sb-newline">
              <label className="sb-inline">Name
                <input type="text" value={row.name} aria-label="Name of the new subject" data-agent-action-id={SB_IDS.subjectNewName} data-agent-effect-class="read_only" data-agent-input-kind="text"
                  onChange={(event) => editRow({ name: event.currentTarget.value, similar: null, error: "" })}
                  onKeyDown={(event: ReactKeyboardEvent<HTMLInputElement>) => { if (event.key === "Enter") { event.preventDefault(); void make(); } }} />
              </label>
              <label className="sb-inline">Kind
                <select value={row.kind} aria-label="Kind of the new subject" data-agent-action-id={SB_IDS.subjectNewKind} data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => editRow({ kind: event.currentTarget.value as SubjectKind, similar: null })}>
                  {SUBJECT_KINDS.map((kind) => <option key={kind} value={kind}>{KIND_WORDS[kind]}</option>)}
                </select>
              </label>
              <button type="button" className="btn-primary" disabled={row.saving} data-agent-action-id={SB_IDS.subjectsNewSave} data-agent-effect-class="reversible_state_change" onClick={() => void make()}>{row.similar ? "Make another" : "Save"}</button>
              <button type="button" data-agent-action-id={SB_IDS.subjectNewCancel} data-agent-effect-class="read_only" onClick={() => setRow(null)}>Cancel</button>
            </span>
            {row.similar ? <p className="sb-say sb-say-warn" role="status" data-testid="sb-subjects-similar">{duplicateQuestion(catalog, row.kind, row.similar)}</p> : null}
            {row.error ? <p className="sb-say sb-say-stop" role="alert">{row.error}</p> : null}
          </td></tr> : null}
          {entries.map((entry) => <tr key={entry.subject_id} className="sb-subjrow" data-testid={`sb-subjects-row-${entry.subject_id}`} onClick={rowClick(entry)}>
            <td><button type="button" className="sb-rowbtn" data-agent-action-id={idFor(SB_IDS.subjectsRow, entry.subject_id)} data-agent-effect-class="read_only" onClick={() => open(entry)}>{subjectLabel(catalog, entry)}</button></td>
            <td>{KIND_WORDS[entry.kind] ?? entry.kind}</td>
            <td>{related(entry)}</td>
            <td className="sb-num">{sourcesCellText(sourceCount(entry), listedCount(entry as WithListed))}</td>
            <td className="sb-num">{entry.items == null ? "–" : groupDigits(entry.items)}</td>
          </tr>)}
          {!entries.length && !row ? <tr><td colSpan={5} className="sb-muted">{!catalog.loaded ? "Loading…" : text.trim() ? "Nothing matches." : "No subjects yet. New subject… makes the first one: a person, a group, a brand or anything else."}</td></tr> : null}
        </tbody>
      </table>
    </div>
  </div>;
}
