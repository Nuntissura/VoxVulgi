import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { newOperationId, toSourcebookError } from "./sourcebookApi";
import { SubjectDig, type ResearchPosition } from "./SubjectDig";
import { useIsolatedHeadless } from "./BroughtInTab";

type Task = { task_id: string; subject_id: string; title: string; revision: number; adopted: boolean };
type TaskList = { tasks: Task[]; brief_revision: number };
type Edit = { action: "create" | "rename" | "adopt"; title: string; operationId: string };
const submitLabels = { create: "Create task", rename: "Save name", adopt: "Link brief" };

export function TaskManager({ onOpenBucket, subjectId, individual, taskId, onSelect, position, onPosition, saving, setSaving }: {
  onOpenBucket: (id: string) => void; subjectId: string; individual: boolean; taskId: string; onSelect: (id: string) => void;
  position: ResearchPosition; onPosition: (next: ResearchPosition) => void;
  saving: boolean; setSaving: (value: boolean) => void;
}) {
  const [list, setList] = useState<TaskList>();
  const [refresh, setRefresh] = useState(0);
  const [edit, setEdit] = useState<Edit>();
  const isolated = useIsolatedHeadless();
  const [error, setError] = useState("");
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    let active = true;
    invoke<TaskList>("sourcebook_task_list", { subjectId })
      .then(reply => { if (active) setList(reply); })
      .catch(reason => { if (active) setError(toSourcebookError(reason).message); });
    return () => { active = false; mounted.current = false; };
  }, [subjectId, refresh]);

  const tasks = list?.tasks ?? [];
  const selected = tasks.find(task => task.task_id === taskId);
  const canAdopt = list && list.brief_revision > 0 && !tasks.some(task => task.adopted);
  const start = (action: Edit["action"]) => {
    setError("");
    setEdit({ action, title: action === "rename" ? selected!.title : "", operationId: newOperationId() });
  };
  async function save() {
    if (!edit || !list || saving || !edit.title.trim()) return;
    const { action, title, operationId } = edit;
    const input = {
      action, subject_id: subjectId, title: title.trim(),
      ...(action === "rename" ? { task_id: selected!.task_id, revision: selected!.revision } : { revision: 0 }),
      ...(action === "adopt" ? { brief_revision: list.brief_revision } : {}),
    };
    setSaving(true);
    setError("");
    try {
      const saved = await invoke<Task>("sourcebook_task_save", { input, operationId });
      if (!mounted.current) return;
      setList({ ...list, tasks: [saved, ...tasks.filter(task => task.task_id !== saved.task_id)] });
      setEdit(undefined);
      onSelect(saved.task_id);
    } catch (reason) {
      setError(toSourcebookError(reason).message);
    } finally {
      setSaving(false);
    }
  }

  const grouped = new Map<string, string[]>();
  for (const task of tasks) {
    const title = task.adopted ? task.title + " · Existing brief" : task.title;
    const ids = grouped.get(title) ?? [];
    ids.push(task.task_id);
    grouped.set(title, ids);
  }
  const labels = new Map<string, string>();
  for (const [title, ids] of grouped) {
    let number = 0;
    for (const id of ids.sort()) {
      let label = title;
      if (ids.length > 1 || title === "Subject overview") {
        do { label = title + " (" + ++number + ")"; } while (grouped.has(label));
      }
      labels.set(id, label);
    }
  }
  return <>
    <div className="sb-subject-row">
      {list ? <>
        <label htmlFor="sb-task-select">Task</label>
        <select id="sb-task-select" value={taskId} disabled={saving || !!edit} onChange={event => onSelect(event.currentTarget.value)}
          data-agent-action-id="sb-task-select" data-agent-input-kind="select" data-agent-effect-class="read_only">
          <option value="">Subject overview</option>
          {taskId && !selected && <option value={taskId} disabled>Task unavailable</option>}
          {tasks.map(task => <option key={task.task_id} value={task.task_id} dir="auto" title={task.task_id}>
            {labels.get(task.task_id)}
          </option>)}
        </select>
        {!edit && !saving && <>
          <button type="button" data-agent-action-id="sb-task-new" data-agent-effect-class="read_only" onClick={() => start("create")}>New task</button>
          {selected && <button type="button" data-agent-action-id="sb-task-rename" data-agent-effect-class="read_only" onClick={() => start("rename")}>Rename</button>}
          {!taskId && canAdopt && <button type="button" data-agent-action-id="sb-task-adopt" data-agent-effect-class="read_only" onClick={() => start("adopt")}>Use existing brief</button>}
        </>}
      </> : !error && <span role="status">Reading tasks…</span>}
      {(list || error) && !saving && (!edit || error) && <button type="button" data-agent-action-id="sb-task-refresh" data-agent-effect-class="read_only"
        onClick={() => { setList(undefined); setEdit(undefined); setError(""); setRefresh(n => n + 1); }}>Refresh tasks</button>}
    </div>
    {edit && <form className="sb-subject-row" onSubmit={event => { event.preventDefault(); void save(); }}>
      {edit.action === "adopt" && <span>Link this subject’s existing requirements and credits to one new task. This can only be done once.</span>}
      <label className="sb-inline">Task name
        <input type="text" dir="auto" value={edit.title} disabled={saving} data-agent-action-id="sb-task-title" data-agent-input-kind="text" data-agent-effect-class="read_only"
          onChange={event => { setError(""); setEdit({ ...edit, title: event.currentTarget.value, operationId: newOperationId() }); }} />
      </label>
      <button type="submit" className="btn-primary" disabled={saving || !edit.title.trim() || (edit.action === "rename" && edit.title.trim() === selected?.title)}
        data-agent-action-id={edit.action !== "adopt" || isolated ? "sb-task-save" : undefined}
        data-agent-effect-class="reversible_state_change">{saving ? "Saving…" : submitLabels[edit.action]}</button>
      <button type="button" disabled={saving} data-agent-action-id="sb-task-cancel" data-agent-effect-class="read_only"
        onClick={() => { setEdit(undefined); setError(""); }}>Cancel</button>
    </form>}
    {error && <p role="alert">{error} Refresh tasks to see the latest saved names.</p>}
    {(!taskId || selected) && <SubjectDig taskLabels={labels} key={taskId} subjectId={subjectId} task={selected ? { id: taskId, onOpenBucket, saving, setSaving, editing: !!edit, isolated, individual } : undefined}
      position={position} onPosition={onPosition} />}
  </>;
}
