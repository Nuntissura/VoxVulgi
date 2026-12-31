import { useState } from "react";
import { newOperationId } from "./sourcebookApi";

const frameRates = [0.5, 1, 4, 5] as const;
const defaultFrameRate = 4;
const kinds = { originals: "Verified original photos", frames: "Video frames" };
const scopeLabel = { base: "Base target", additional: "Additional target" };
const localVideoFirst = "Check configured local and NAS videos first.";

type FrameRate = typeof frameRates[number];
export type TaskGoal = {
  label: string;
  criterion: string;
  target: number;
  kind: keyof typeof kinds;
  additional: boolean;
  fps?: FrameRate | null;
  goal_id?: string;
};
type GoalCredit = {
  credited: number | null;
  credit_status: "tracked" | "unbound" | "ambiguous" | "missing_bucket" | "unavailable";
};
export type GoalReport = { task_id?: string; task_revision?: number; goals?: GoalCredit[] };
export type TaskBriefChanges = { instructions?: string; goals?: TaskGoal[] };
type TaskBriefDetails = { instructions: string; goals: TaskGoal[] };

export function TaskBrief({ instructions, goals, credits, revision, canEdit, onEdit }: TaskBriefDetails & {
  credits?: GoalCredit[]; revision: number; canEdit: boolean; onEdit: () => void;
}) {
  return <section aria-label="Task brief" className="sb-task-brief">
    <div className="sb-subject-row">
      <strong>Task brief · revision {revision}</strong>
      <button type="button" disabled={!canEdit} data-agent-action-id="sb-task-brief-edit"
        data-agent-effect-class="read_only" onClick={onEdit}>Edit instructions and goals</button>
    </div>
    {instructions && <p className="sb-task-instructions" dir="auto">{instructions}</p>}
    {goals.length > 0 && <>
      <ul className="sb-task-goals">
        {goals.map((goal, index) => <li key={goal.goal_id ?? index}>
          <strong dir="auto">{goal.label}</strong>{" · "}{goal.additional ? scopeLabel.additional : scopeLabel.base}{" · "}
          {goal.target.toLocaleString()} {kinds[goal.kind].toLowerCase()}
          {goal.kind === "frames" && <> at {goal.fps ?? defaultFrameRate} fps. {localVideoFirst}</>}
          {goal.criterion !== goal.label && <div dir="auto">{goal.criterion}</div>}
          <GoalProgress goal={goal} credit={credits?.[index]} />
        </li>)}
      </ul>
    </>}
  </section>;
}

function GoalProgress({ goal, credit }: { goal: TaskGoal; credit?: GoalCredit }) {
  if (credit?.credit_status === "tracked" && credit.credited != null) {
    const unit = goal.kind === "frames" ? "frames" : "original photos";
    return <div>{credit.credited.toLocaleString()} of {goal.target.toLocaleString()} {unit} credited</div>;
  }
  if (credit?.credit_status === "unbound" && goal.kind === "originals") {
    return <div>No linked bucket. For an authorized target, choose Add requirement and use this goal’s exact name and criterion.</div>;
  }
  if (credit?.credit_status === "ambiguous") return <div>Credits unavailable because more than one goal or requirement matches.</div>;
  if (credit?.credit_status === "missing_bucket") return <div>The matching requirement’s bucket is unavailable.</div>;
  return <div>Credit count unavailable{goal.kind === "frames" ? " for these frames" : ""}.</div>;
}

type GoalDraft = Omit<TaskGoal, "target"> & { id: number; target: string };

function normalizedGoal({ label, criterion, target, kind, additional, fps, goal_id }: Omit<TaskGoal, "target"> & { target: number | string }): TaskGoal {
  return { label: label.trim(), criterion: criterion.trim(), target: Number(target), kind, additional,
    ...(kind === "frames" && { fps: fps ?? defaultFrameRate, ...(goal_id && { goal_id }) }) };
}

function validText(value: string, maximumBytes: number) {
  return value.trim().length > 0 && new TextEncoder().encode(value).length <= maximumBytes;
}

export function TaskBriefEditor({ instructions, goals, saving, onSave, onChange, onCancel }: TaskBriefDetails & {
  saving: boolean; onSave: (changes: TaskBriefChanges, operationId: string) => Promise<void>;
  onChange: () => void; onCancel: () => void;
}) {
  const [draftInstructions, setDraftInstructions] = useState(instructions);
  const [rows, setRows] = useState<GoalDraft[]>(() => goals.map((goal, index) => ({
    ...goal, id: index + 1, target: String(goal.target),
  })));
  const [nextId, setNextId] = useState(goals.length + 1);
  const [operationId, setOperationId] = useState(newOperationId);
  const draftGoals = rows.map(normalizedGoal);
  const changes: TaskBriefChanges = {};
  if (draftInstructions !== instructions) changes.instructions = draftInstructions;
  if (JSON.stringify(draftGoals) !== JSON.stringify(goals.map(normalizedGoal))) changes.goals = draftGoals;
  const valid = (changes.instructions === undefined || validText(draftInstructions, 8192)) && rows.every(row =>
    validText(row.label.trim(), 256) && validText(row.criterion.trim(), 256) && /^\d+$/.test(row.target) &&
    Number(row.target) > 0 && Number(row.target) <= 4294967295);
  const changed = Object.keys(changes).length > 0;

  function didChange() {
    setOperationId(newOperationId());
    onChange();
  }
  function updateGoal(id: number, patch: Partial<GoalDraft>) {
    setRows(previous => previous.map(row => row.id === id ? { ...row, ...patch } : row));
    didChange();
  }
  function addGoal() {
    setRows(previous => [...previous, { id: nextId, label: "", criterion: "", target: "", kind: "originals", additional: false }]);
    setNextId(nextId + 1);
    didChange();
  }

  return <form className="sb-task-brief" aria-label="Edit task brief" onSubmit={event => {
    event.preventDefault();
    if (valid && changed && !saving) void onSave(changes, operationId);
  }}>
    <label className="sb-task-instruction-field">Task instructions
      <textarea dir="auto" rows={5} value={draftInstructions} disabled={saving}
        data-agent-action-id="sb-task-instructions" data-agent-input-kind="text" data-agent-effect-class="read_only"
        onChange={event => { setDraftInstructions(event.currentTarget.value); didChange(); }} />
    </label>
    {rows.map(row => <div key={row.id} className="sb-subject-row sb-task-goal-fields" role="group" aria-label={`Goal ${row.id}`}>
      <label className="sb-inline">Goal name
        <input type="text" dir="auto" value={row.label} disabled={saving}
          data-agent-action-id={`sb-task-goal-label-${row.id}`} data-agent-input-kind="text" data-agent-effect-class="read_only"
          onChange={event => updateGoal(row.id, { label: event.currentTarget.value })} />
      </label>
      <label className="sb-inline">Criterion
        <input type="text" dir="auto" value={row.criterion} disabled={saving}
          data-agent-action-id={`sb-task-goal-criterion-${row.id}`} data-agent-input-kind="text" data-agent-effect-class="read_only"
          onChange={event => updateGoal(row.id, { criterion: event.currentTarget.value })} />
      </label>
      <label className="sb-inline">Media
        <select value={row.kind} disabled={saving} data-agent-action-id={`sb-task-goal-kind-${row.id}`}
          data-agent-input-kind="select" data-agent-effect-class="read_only"
          onChange={event => updateGoal(row.id, { kind: event.currentTarget.value as TaskGoal["kind"] })}>
          <option value="originals">{kinds.originals}</option>
          <option value="frames">{kinds.frames}</option>
        </select>
      </label>
      <label className="sb-inline">Target count
        <input type="text" inputMode="numeric" value={row.target} disabled={saving}
          data-agent-action-id={`sb-task-goal-target-${row.id}`} data-agent-input-kind="text" data-agent-effect-class="read_only"
          onChange={event => updateGoal(row.id, { target: event.currentTarget.value })} />
      </label>
      <label className="sb-inline">Target type
        <select value={row.additional ? "additional" : "base"} disabled={saving} data-agent-action-id={`sb-task-goal-scope-${row.id}`}
          data-agent-input-kind="select" data-agent-effect-class="read_only"
          onChange={event => updateGoal(row.id, { additional: event.currentTarget.value === "additional" })}>
          <option value="base">{scopeLabel.base}</option>
          <option value="additional">{scopeLabel.additional}</option>
        </select>
      </label>
      {row.kind === "frames" && <label className="sb-inline">Sampling rate
        <select value={row.fps ?? defaultFrameRate} disabled={saving} data-agent-action-id={`sb-task-goal-fps-${row.id}`}
          data-agent-input-kind="select" data-agent-effect-class="read_only"
          onChange={event => updateGoal(row.id, { fps: Number(event.currentTarget.value) as FrameRate })}>
          {frameRates.map(rate => <option key={rate} value={rate}>{rate} fps</option>)}
        </select>
      </label>}
      <button type="button" disabled={saving} data-agent-action-id={`sb-task-goal-remove-${row.id}`} data-agent-effect-class="read_only"
        onClick={() => { setRows(previous => previous.filter(goal => goal.id !== row.id)); didChange(); }}>Remove goal</button>
      {row.kind === "frames" && <span className="sb-task-goal-note">{localVideoFirst}</span>}
    </div>)}
    <div className="sb-subject-row">
      <button type="button" disabled={saving} data-agent-action-id="sb-task-goal-add" data-agent-effect-class="read_only" onClick={addGoal}>Add goal</button>
      <button type="submit" className="btn-primary" disabled={saving || !valid || !changed} data-agent-action-id="sb-task-brief-save"
        data-agent-effect-class="reversible_state_change">{saving ? "Saving…" : "Save task brief"}</button>
      <button type="button" disabled={saving} data-agent-action-id="sb-task-brief-cancel" data-agent-effect-class="read_only" onClick={onCancel}>Cancel</button>
      {!valid && <span role="status">Enter instructions, goal names, criteria and positive whole-number targets within their size limits.</span>}
    </div>
  </form>;
}
