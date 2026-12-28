import { useEffect, useState } from "react";
import type { GalleryState } from "./Gallery";
import type { ResearchPosition } from "./SubjectDig";
import { SubjectPage } from "./SubjectPage";
import { TaskManager } from "./TaskManager";
import { sortedSubjects, subjectById, subjectLabel } from "./subjectCatalog";
import { toSourcebookError } from "./sourcebookApi";
import { listSourcesPage, shownLabel, shownLink, sourceKindText, sourceTitle, type SourcesListAnswer } from "./sourcesApi";

export function TasksTab({ onOpenSources, onOpenBucket, gallery, visible, subjectId, taskId, onChange, position, onPosition }: {
  onOpenSources: (id: string) => void;
  onOpenBucket: (id: string) => void; gallery: GalleryState; visible: boolean; subjectId: string; taskId: string; onChange: (subject: string, task: string) => void;
  position: ResearchPosition; onPosition: (next: ResearchPosition) => void;
}) {
  const { subjects, subjectsState: catalog } = gallery;
  const [saving, setSaving] = useState(false);
  useEffect(() => { if (visible) void subjects.refresh(); }, [visible, subjects]);
  const selected = subjectById(catalog, subjectId);
  return <div className="sb-subjects-scroll sb-research" data-agent-scroll-region="true" role="region" aria-label="Task research">
    <div className="sb-subject-row">
      <label htmlFor="sb-task-subject">Subject</label>
      <select id="sb-task-subject" disabled={saving} value={selected?.subject_id ?? ""} onChange={e => onChange(e.currentTarget.value, "")}
        data-agent-action-id="sb-task-subject" data-agent-input-kind="select" data-agent-effect-class="read_only">
        <option value="">Choose a subject</option>
        {sortedSubjects(catalog).map(entry => <option key={entry.subject_id} value={entry.subject_id}>{subjectLabel(catalog, entry)}</option>)}
      </select>
      {selected && <button type="button" data-agent-action-id="sb-task-open-sources" data-agent-effect-class="read_only"
        onClick={() => onOpenSources(subjectId)}>Manage sources</button>}
      {catalog.error && <><span role="alert">Could not refresh subjects. {catalog.error}</span>
        <button type="button" data-agent-action-id="sb-task-retry" data-agent-effect-class="read_only" onClick={() => void subjects.refresh()}>Retry</button></>}
    </div>
    {selected
      ? <TaskManager onOpenBucket={onOpenBucket} key={subjectId} subjectId={subjectId} individual={selected.kind === "person"} taskId={taskId} onSelect={id => onChange(subjectId, id)} saving={saving} setSaving={setSaving}
          position={position} onPosition={onPosition} />
      : !catalog.error && <p role="status">{!catalog.loaded ? "Reading subjects…" : !catalog.subjects.length ?
        "No subjects yet. Open Subjects to add one." : "Choose a subject to see its requirements, timeline and research leads."}</p>}
  </div>;
}

type SourceListProps = {
  onOpenSource: (key: string, label: string) => void;
  pages: string[];
  setPages: (pages: string[]) => void;
};

export function SourcesTab({ gallery, visible, subjectId, onChange, onOpenIdentity, onResearch, ...list }: SourceListProps & {
  gallery: GalleryState; visible: boolean; subjectId: string; onChange: (id: string) => void;
  onOpenIdentity: () => void; onResearch: (id: string) => void;
}) {
  const { subjects, subjectsState: catalog } = gallery;
  useEffect(() => { if (visible) void subjects.refresh(); }, [visible, subjects]);
  const selected = subjectById(catalog, subjectId);
  return <div className="sb-subjects">
    <div className="sb-subject-row">
      <label htmlFor="sb-sources-subject">Subject</label>
      <select id="sb-sources-subject" value={subjectId} onChange={event => onChange(event.currentTarget.value)}
        data-agent-action-id="sb-sources-subject" data-agent-input-kind="select" data-agent-effect-class="read_only">
        <option value="">All subjects</option>
        {subjectId && !selected && <option value={subjectId} disabled>{catalog.loaded ? "Unavailable subject" : "Reading subject…"}</option>}
        {sortedSubjects(catalog).map(entry => <option key={entry.subject_id} value={entry.subject_id}>{subjectLabel(catalog, entry)}</option>)}
      </select>
      {catalog.error && <><span role="alert">Could not refresh subjects. {catalog.error}</span>
        <button type="button" data-agent-action-id="sb-sources-retry" data-agent-effect-class="read_only" onClick={() => void subjects.refresh()}>Retry</button></>}
    </div>
    {subjectId ? <SubjectPage sourcesOnly key={subjectId} subjectId={subjectId} gallery={gallery}
      onBack={onOpenIdentity} onOpenSource={list.onOpenSource} onResearch={onResearch} /> : <AllSources {...list} />}
  </div>;
}

function AllSources({ onOpenSource, pages, setPages }: SourceListProps) {
  const [answer, setAnswer] = useState<SourcesListAnswer>();
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    setError("");
    setAnswer(undefined);
    listSourcesPage(null, pages[pages.length - 1], 25)
      .then(reply => { if (active) setAnswer(reply); })
      .catch(reason => { if (active) setError(toSourcebookError(reason).message); });
    return () => { active = false; };
  }, [pages]);
  const next = answer?.next_cursor;
  return <div className="sb-subjects-scroll sb-research" data-agent-scroll-region="true" role="region" aria-label="Shared sources">
    <div className="sb-subject-row">
      <span>Choose a subject to manage its links.</span>
      <button type="button" data-agent-action-id="sb-sources-refresh" data-agent-effect-class="read_only" onClick={() => setPages([...pages])}>{error ? "Retry" : "Refresh"}</button>
      {(pages.length > 0 || next) && <>
        <button type="button" data-agent-action-id="sb-sources-prev" data-agent-effect-class="read_only" disabled={!pages.length} onClick={() => setPages(pages.slice(0, -1))}>Previous</button>
        <span>Page {pages.length + 1}</span>
        <button type="button" data-agent-action-id="sb-sources-next" data-agent-effect-class="read_only" disabled={!next} onClick={() => next && setPages([...pages, next])}>Next</button>
      </>}
    </div>
    {error ? <p role="alert">{error}</p> : !answer ? <p role="status">Reading sources…</p> : !answer.rows.length ?
      <p>No sources listed. Choose a subject to add a source.</p> :
      <table className="sb-tagtable sb-srctable" aria-label="Sources">
        <thead><tr><th>Source</th><th>Type</th><th>Subjects</th><th>Notes</th></tr></thead>
        <tbody>{answer.rows.map(row => <tr key={row.source_key}>
          <td><strong dir="auto">{shownLabel(row)}</strong><div>{shownLink(row)}</div>
            <button type="button" className="sb-linkbtn" data-agent-action-id={`sb-sources-gallery-${row.source_key}`} data-agent-effect-class="read_only"
              onClick={() => onOpenSource(row.source_key, sourceTitle(row))}>Open in Gallery</button></td>
          <td data-label="Type">{sourceKindText(row.service, row.link)}</td>
          <td data-label="Subjects">{row.subjects.map(s => s.name).join(", ") || "Unassigned"}</td>
          <td data-label="Notes" dir="auto">{row.note || "—"}</td>
        </tr>)}</tbody>
      </table>}
  </div>;
}
