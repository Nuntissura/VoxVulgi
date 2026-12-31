import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { newOperationId, toSourcebookError } from "./sourcebookApi";
import { shownLink, type SourcesListAnswer } from "./sourcesApi";
import { JobFaceReview } from "./FaceReviewSearch";
import type { GoalReport } from "./TaskBrief";

type Requirement = {
  revision: number; criterion: string; label: string; target: number; credited: number; bucket_id: string;
  missing: boolean; remaining?: number | null;
};
type Brief = GoalReport & { revision: number; requirements: Requirement[]; sources?: SourcesListAnswer };
export type RequirementTask = {
  id: string; onOpenBucket: (id: string) => void; saving: boolean; setSaving: (value: boolean) => void;
  editing: boolean; isolated: boolean; individual: boolean;
  taskRevision: number; onGoalReport: (report?: GoalReport) => void;
};

export function JobRequirements({ subjectId, task, showEmpty, onSources }: {
  subjectId: string; task?: RequirementTask; showEmpty: boolean; onSources: () => void;
}) {
  const taskId = task?.id;
  const taskRevision = task?.taskRevision;
  const onGoalReport = task?.onGoalReport;
  const [job, setJob] = useState<Brief>();
  const [error, setError] = useState("");
  const [history, setHistory] = useState(false);
  const [adding, setAdding] = useState(false);
  useEffect(() => {
    let active = true;
    setError("");
    onGoalReport?.();
    invoke<Brief>("sourcebook_job_resume", { subjectId, ...(taskId && { taskId }) })
      .then(reply => { if (active) { setJob(reply); onGoalReport?.(reply); } })
      .catch(reason => { if (active) setError(toSourcebookError(reason).message); });
    return () => { active = false; };
  }, [subjectId, taskId, taskRevision, onGoalReport]);
  if (error) return <p role="alert">Could not load requirements. {error}</p>;
  if (!job) return null;
  const rows = job.requirements;
  const earlier = rows.slice(0, -1);
  const shown = !task || history ? rows : rows.slice(-1);
  return <>
    {rows.length > 0 ? <div role="group" aria-label="Job requirements" data-testid="sb-dig-requirements">
      <div className="sb-subject-row">
        <strong>Requirements · revision {job.revision}</strong>
        {task && earlier.length > 0 && <>
          <button type="button" data-agent-action-id="sb-requirement-history" data-agent-effect-class="read_only"
            aria-expanded={history} onClick={() => setHistory(!history)}>{history ? "Hide earlier requirements" : `Earlier requirements (${earlier.length})`}</button>
          {!history && earlier.some(row => row.missing) && <span>Earlier bucket unavailable</span>}
        </>}
      </div>
      {shown.map(({ bucket_id, revision, label, criterion, credited, target, missing, remaining }) =>
        <div key={bucket_id} className="sb-subject-row">
          {history && <strong>Revision {revision}</strong>}
          <span style={{ overflowWrap: "anywhere" }}>
            {label}{criterion && criterion.toLowerCase() !== label.toLowerCase() ? ` (${criterion})` : ""} · {missing
              ? `Bucket unavailable · target ${target}`
              : `${credited} of ${target} credited`}
            {task && !missing && ` · ${remaining ?? Math.max(0, target - credited)} remaining`}
          </span>
          {task && !missing && <button type="button" disabled={task.saving}
            data-agent-action-id={`sb-requirement-open-${bucket_id}`} data-agent-effect-class="read_only"
            onClick={() => task.onOpenBucket(bucket_id)}>Open bucket</button>}
        </div>)}
    </div> : showEmpty && <div className="sb-subject-row">{task ? "No requirements for this task." : "No requirements recorded for this subject."}</div>}
    {task && <>
      <div className="sb-subject-row">
        {!adding && <button type="button" disabled={task.editing} onClick={() => setAdding(true)}
          data-agent-action-id="sb-requirement-add" data-agent-effect-class="read_only">Add requirement</button>}
        <button type="button" onClick={onSources} data-agent-action-id="sb-task-sources" data-agent-effect-class="read_only">View shared leads</button>
        {!!job.sources?.rows.length && <span style={{ overflowWrap: "anywhere" }}>Known sources · {job.sources.rows.slice(0, 3).map(shownLink).join(" · ")}
          {(job.sources.rows.length > 3 || job.sources.next_cursor) && " …"}</span>}
      </div>
      {task.individual && <JobFaceReview key={task.id} subjectId={subjectId} jobId={task.id} />}
      {adding && <AddRequirement task={task} subjectId={subjectId} revision={job.revision} onClose={saved => {
        if (saved) {
          setJob({ ...job, ...saved });
          onGoalReport?.(saved);
        }
        setAdding(false);
      }} />}
    </>}
  </>;
}

function AddRequirement({ task, subjectId, revision, onClose }: {
  task: RequirementTask; subjectId: string; revision: number; onClose: (saved?: Brief) => void;
}) {
  const [draft, setDraft] = useState(() => ({ label: "", criterion: "", target: "", operationId: newOperationId() }));
  const [error, setError] = useState("");
  const label = draft.label.trim(), criterion = draft.criterion.trim(), target = Number(draft.target);
  const valid = label && criterion && /^\d+$/.test(draft.target) && target > 0 && target <= 4294967295;
  async function save() {
    if (!valid || task.saving || task.editing) return;
    task.setSaving(true);
    setError("");
    try {
      const input = { subject_id: subjectId, task_id: task.id, revision, label, criterion, target };
      onClose(await invoke<Brief>("sourcebook_job_amend", { input, operationId: draft.operationId }));
    } catch (reason) {
      setError(toSourcebookError(reason).message);
    } finally { task.setSaving(false); }
  }
  const field = (key: "label" | "criterion" | "target", title: string) =>
    <label className="sb-inline">{title}
      <input type="text" dir="auto" inputMode={key === "target" ? "numeric" : "text"} value={draft[key]} disabled={task.saving}
        data-agent-action-id={`sb-requirement-${key}`} data-agent-input-kind="text" data-agent-effect-class="read_only"
        onChange={event => { setError(""); setDraft({ ...draft, [key]: event.currentTarget.value, operationId: newOperationId() }); }} />
    </label>;
  return <form className="sb-subject-row" onSubmit={event => { event.preventDefault(); void save(); }}>
    <span>Only new unique originals count toward this bucket. Earlier credits stay separate.</span>
    {field("label", "Bucket name")}
    {field("criterion", "Criterion")}
    {field("target", "Additional images")}
    <button type="submit" className="btn-primary" disabled={task.saving || task.editing || !valid}
      data-agent-action-id={task.isolated ? "sb-requirement-save" : undefined} data-agent-effect-class="reversible_state_change">
      {task.saving ? "Saving…" : "Add requirement"}
    </button>
    <button type="button" disabled={task.saving} onClick={() => onClose()} data-agent-action-id="sb-requirement-cancel" data-agent-effect-class="read_only">Cancel</button>
    {error && <span role="alert">{error} Retry unchanged after an interruption. If the brief changed, refresh the report before adding again.</span>}
  </form>;
}
