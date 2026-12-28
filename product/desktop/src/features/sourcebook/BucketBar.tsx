import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { MAX_SELECTION, newOperationId, toSourcebookError } from "./sourcebookApi";
import { labelOf, sortedSubjects, subjectLabel, type SubjectCatalogState } from "./subjectCatalog";

type Bucket = { id: string; label: string; subject_id: string | null; criterion: string; count: number; credited: number; target: number };
export type BucketChoice = Pick<Bucket, "id" | "label" | "subject_id">;
type Snapshot = {
  buckets: Bucket[];
  items: { item_id: string; bucket_id: string | null; revision: number }[];
  can_undo: boolean;
};
type Edit = "create" | "rename" | "duplicate" | "remove";
const control = (id: string, kind?: "select" | "text", effect = "read_only") => ({
  "data-agent-action-id": "sourcebook.buckets." + id, "data-agent-effect-class": effect, "data-agent-input-kind": kind,
});

export function BucketBar({ initialBucketId = "", onSelect, picked, subjects, subjectId, busy, onTag, onChange, onBuckets }: {
  initialBucketId?: string; onSelect?: (id: string) => void; picked: ReadonlySet<string>; subjects: SubjectCatalogState; subjectId: string | null;
  busy: boolean; onTag: (ids: string[], label: string) => void; onChange: () => void;
  onBuckets?: (buckets: readonly BucketChoice[]) => void;
}) {
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [selected, setSelected] = useState(initialBucketId);
  useEffect(() => { onSelect?.(selected); }, [onSelect, selected]);
  useEffect(() => { if (snapshot) onBuckets?.(snapshot.buckets); }, [onBuckets, snapshot]);
  const [edit, setEdit] = useState<Edit>();
  const [label, setLabel] = useState("");
  const [criterion, setCriterion] = useState("");
  const [subject, setSubject] = useState("");
  const [target, setTarget] = useState("0");
  const [destination, setDestination] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");

  const buckets = snapshot?.buckets ?? [];
  const bucket = selected ? buckets.find(b => b.id === selected) : buckets[0];
  const bucketName = (row: Bucket) => buckets.some(b => b.id !== row.id && b.label === row.label)
    ? row.label + " (" + row.id + ")" : row.label;
  const index = bucket ? buckets.indexOf(bucket) : -1;
  const items = snapshot?.items ?? [];
  const members = bucket ? items.filter(row => row.bucket_id === bucket.id) : [];
  const selection = items.filter(row => picked.has(row.item_id));
  const locked = busy || pending;

  async function run(action: string, fields: Record<string, unknown> = {}) {
    setPending(true);
    setError("");
    try {
      const input = action === "list" ? { action } : { action, operation_id: newOperationId(), ...fields };
      const next = await invoke<Snapshot>("sourcebook_buckets", { input });
      setSnapshot(next);
      setEdit(undefined);
      if (action === "create" || action === "duplicate") {
        setSelected(next.buckets.find(b => !buckets.some(prev => prev.id === b.id))?.id ?? "");
      }
      if (action === "remove") setSelected(destination);
      if (["assign", "remove", "undo"].includes(action)) onChange();
    } catch (reason) {
      setError(toSourcebookError(reason).message);
    } finally { setPending(false); }
  }
  useEffect(() => { void run("list"); }, []);

  function start(mode: Edit) {
    setLabel(mode === "rename" && bucket ? bucket.label : "");
    setCriterion("");
    setTarget("0");
    setSubject(subjectId ?? "");
    setDestination("");
    setEdit(mode);
    setError("");
  }
  function save() {
    if (edit === "create") return run(edit, { label: label.trim(), subject_id: subject || null, criterion: criterion.trim(), target: Number(target) });
    if (!bucket) return;
    if (edit === "remove") return run(edit, { bucket_id: bucket.id, destination_id: destination || undefined });
    if (edit) return run(edit, { bucket_id: bucket.id, label: label.trim() });
  }
  function move(delta: number) {
    if (!bucket) return;
    const ids = buckets.map(b => b.id);
    ids.splice(index, 1);
    ids.splice(index + delta, 0, bucket.id);
    void run("reorder", { ids });
  }
  const button = (id: string, text: string, click: () => void, disabled = false, effect = "read_only") =>
    <button type="button" {...control(id, undefined, effect)} disabled={locked || disabled} onClick={click}>{text}</button>;
  const valid = edit === "remove" ? !members.length || destination :
    label.trim() && (edit !== "create" || (criterion.trim() && /^\d+$/.test(target) && Number.isSafeInteger(Number(target))));

  return <div className="sb-runline sb-buckets" role="group" aria-label="Buckets" aria-busy={pending}>
    {edit ? <>
      <strong>{edit === "create" ? "New bucket" : `${edit === "duplicate" ? "Copy settings from" : edit === "remove" ? "Remove" : "Rename"} ${bucket?.label}`}</strong>
      {edit === "remove" ? members.length > 0 && <>
        <label>Move all {members.length} images to <select {...control("destination", "select")} value={destination} disabled={pending} onChange={e => setDestination(e.target.value)}>
          <option value="">Choose destination</option>
          {buckets.filter(b => b.id !== bucket?.id).map(b => <option key={b.id} value={b.id}>{bucketName(b)}</option>)}
        </select></label>
        {buckets.length === 1 && <span>Create another bucket first.</span>}
      </> : <label>Name <input {...control("label", "text")} value={label} disabled={pending} onChange={e => setLabel(e.target.value)} /></label>}
      {edit === "create" && <>
        <label>Subject <select {...control("subject", "select")} value={subject} disabled={pending} onChange={e => setSubject(e.target.value)}>
          <option value="">Any subject</option>
          {sortedSubjects(subjects).map(s => <option value={s.subject_id} key={s.subject_id}>{subjectLabel(subjects, s)}</option>)}
        </select></label>
        <label>Criterion <input {...control("criterion", "text")} value={criterion} disabled={pending} placeholder="e.g. Fansign" onChange={e => setCriterion(e.target.value)} /></label>
        <label>Target <input {...control("target", "text")} inputMode="numeric" value={target} disabled={pending} onChange={e => setTarget(e.target.value)} /></label>
      </>}
      {button("confirm", edit === "remove" ? "Confirm removal" : edit === "create" ? "Create" : "Save", save, !valid, "reversible_state_change")}
      {button("cancel", "Cancel", () => { setEdit(undefined); setError(""); })}
    </> : <>
      {snapshot && selected && !bucket && <span role="alert">Bucket unavailable. Choose another bucket or refresh.</span>}
      {buckets.length > 0 &&
        <select aria-label="Bucket" {...control("pick", "select")} value={bucket?.id ?? ""} disabled={pending} onChange={e => setSelected(e.target.value)}>
          {!bucket && <option value="" disabled>Choose a bucket</option>}
          {buckets.map(b => <option key={b.id} value={b.id}>{bucketName(b)}</option>)}
        </select>}
      {bucket && <>
        <span role="status">{bucket.subject_id && labelOf(subjects, bucket.subject_id) + " · "}{bucket.criterion} · {bucket.count} filed · {bucket.credited}{bucket.target > 0 && ` / ${bucket.target}`} credited</span>
        <code aria-label="Folder ID">{bucket.id}</code>
        {button("open", "Open folder", () => run("open", { bucket_id: bucket.id }), false, "external_open")}
        {picked.size > 0 && (selection.length === picked.size
          ? button("assign", `Move ${selection.length} here`, () => run("assign", { bucket_id: bucket.id, items: selection.map(({ item_id, revision }) => ({ item_id, revision })) }), false, "reversible_state_change")
          : <span>Pick only managed Sourcebook images or refresh the buckets.</span>)}
        {members.length > MAX_SELECTION ? <span>Pick up to {MAX_SELECTION} images at a time to tag.</span>
          : button("tag", "Tag bucket…", () => onTag(members.map(item => item.item_id), bucket.label), !members.length)}
        {button("rename", "Rename…", () => start("rename"))}
        {button("duplicate", "Duplicate…", () => start("duplicate"))}
        {button("up", "Move up", () => move(-1), index === 0, "reversible_state_change")}
        {button("down", "Move down", () => move(1), index === buckets.length - 1, "reversible_state_change")}
        {button("remove", "Remove…", () => start("remove"))}
      </>}
      {snapshot && button("new", "New bucket", () => start("create"))}
      {snapshot?.can_undo && button("undo", "Undo filing", () => run("undo"), false, "reversible_state_change")}
      {button("refresh", "Refresh buckets", () => run("list"))}
    </>}
    {pending && <span role="status">Updating buckets…</span>}
    {error && <span role="alert">{error}</span>}
  </div>;
}
