import { useEffect, useId, useRef, useState } from "react";
import { open as openFolderPicker } from "@tauri-apps/plugin-dialog";
import { SB_IDS, groupDigits, idFor } from "./galleryModel";
import { toSourcebookError } from "./sourcebookApi";
import { sortedSubjects, subjectLabel, type SubjectCatalogState } from "./subjectCatalog";
import type { SetStatus } from "./UnplacedShelf";
import {
  NOTES_FOLDER_HINT,
  awaitRun,
  localClockText,
  matchNotes,
  readNotesStatus,
  setNotesFolder,
  startNotesRefresh,
  type NotesStatus,
} from "./calendarApi";

/**
 * WP-0362 notes line (VV-0362-POLICY-024 to 028, TD-022 to TD-026; decision vault with the lead's amendment: the folder is set only
 * on the Calendar tab; decision s0-gaps 8; mock-up states show-all and notes): "Your notes: not set · Choose folder…" until a folder
 * is chosen, then "Your notes · <folder> · 5 events · 2 planned · read 18:02 · read, never written" with Refresh from your notes and
 * Change folder…, and one line per participant id that matched no subject, "Not matched: odd-youth-maika · Match to… ▾". The
 * folder field takes a typed path or Browse… (the native picker, no agent id); a refusal is the backend's one sentence.
 */
export function notesCounts(status: NotesStatus): string[] {
  const parts = [`${groupDigits(status.events)} ${status.events === 1 ? "event" : "events"}`, `${groupDigits(status.planned)} planned`];
  if (status.gone) parts.push(`${groupDigits(status.gone)} no longer in your notes`);
  if (status.read_at_ms) parts.push(`read ${localClockText(status.read_at_ms)}`);
  parts.push("read, never written");
  return parts;
}

/** "D:\…\Characters": the drive, an ellipsis and the last folder, as the mock-up shortens it; the whole path is the title. */
export function shortFolder(folder: string): string {
  const partsOf = folder.split(/[\\/]+/).filter(Boolean);
  if (partsOf.length <= 3) return folder;
  return `${partsOf[0]}\\${partsOf[1]}\\…\\${partsOf[partsOf.length - 1]}`;
}

export function NotesFolderLine({ subjects, setStatus, onChanged, compact = false, reloadKey = 0 }: {
  subjects: SubjectCatalogState;
  setStatus: SetStatus;
  /** The calendar reads again (the notes changed what it shows). */
  onChanged: () => void;
  /** The default view's held line shows only "Your notes: not set · Choose folder…". */
  compact?: boolean;
  reloadKey?: number;
}) {
  const [status, setStatusState] = useState<{ value: NotesStatus | null; error: string | null }>({ value: null, error: null });
  const [form, setForm] = useState<{ open: boolean; folder: string; refused: string | null; saving: boolean }>({ open: false, folder: "", refused: null, saving: false });
  const [busy, setBusy] = useState(false);
  const [tick, setTick] = useState(0);
  const inputId = useId();
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);

  useEffect(() => {
    let live = true;
    readNotesStatus()
      .then((value) => { if (live) setStatusState({ value, error: null }); })
      .catch((error) => { if (live) setStatusState({ value: null, error: toSourcebookError(error).message }); });
    return () => { live = false; };
  }, [tick, reloadKey]);

  const value = status.value;
  const fail = (error: unknown) => { const failure = toSourcebookError(error); setStatus({ text: failure.message, tone: "stop", code: failure.code }); };

  async function refresh(after?: string) {
    setBusy(true);
    try {
      const answer = await startNotesRefresh(false);
      if (answer.run_id) await awaitRun(answer.run_id);
      setStatus({ text: after ?? (answer.unchanged || !answer.run_id ? "Your notes did not change since the last read." : "Read your notes again; only what changed was saved."), tone: "ok" });
      onChanged();
    } catch (error) { fail(error); } finally {
      if (mounted.current) { setBusy(false); setTick((value) => value + 1); }
    }
  }

  async function saveFolder() {
    const folder = form.folder.trim();
    if (!folder) return;
    const before = value?.folder ?? null;
    setForm((current) => ({ ...current, saving: true, refused: null }));
    try {
      const answer = await setNotesFolder(folder);
      if (answer.state === "refused" || answer.state === "unavailable") {
        setForm((current) => ({ ...current, saving: false, refused: answer.reason ?? "That folder cannot be read as your notes." }));
        return;
      }
      setStatusState({ value: answer, error: null });
      setForm({ open: false, folder: "", refused: null, saving: false });
      setStatus({ text: "Saved: your notes folder. VoxVulgi reads it and never writes there.", tone: "ok", undo: async () => { await setNotesFolder(before); setTick((tickValue) => tickValue + 1); onChanged(); return "Undone."; } });
      void refresh("Saved: your notes folder; your notes were read. VoxVulgi never writes there.");
    } catch (error) {
      setForm((current) => ({ ...current, saving: false, refused: toSourcebookError(error).message }));
    }
  }

  async function browse() {
    try {
      const selected = await openFolderPicker({ directory: true, multiple: false, title: "Choose the timeline project folder of your notes" });
      if (typeof selected === "string" && selected) setForm((current) => ({ ...current, folder: selected }));
    } catch {
      // The picker was closed or is not available; the field keeps its text.
    }
  }

  async function match(vaultId: string, label: string, subjectId: string | null) {
    setBusy(true);
    try {
      const answer = await matchNotes(vaultId, subjectId);
      const who = subjectId ? subjectLabel(subjects, subjects.subjects.find((entry) => entry.subject_id === subjectId)) : "nobody";
      setStatus({ text: `Saved: ${label} is ${who}; ${groupDigits(answer.events_updated)} events updated.`, tone: "ok", undo: async () => { await matchNotes(vaultId, null); setTick((tickValue) => tickValue + 1); onChanged(); return "Undone."; } });
      setTick((tickValue) => tickValue + 1);
      onChanged();
    } catch (error) { fail(error); } finally { if (mounted.current) setBusy(false); }
  }

  const choose = <button type="button" className="sb-btn-small" aria-expanded={form.open} data-agent-action-id={SB_IDS.calNotesFolder} data-agent-effect-class="read_only"
    onClick={() => setForm((current) => ({ open: !current.open, folder: current.open ? "" : value?.folder ?? "", refused: null, saving: false }))}>{value?.folder ? "Change folder…" : "Choose folder…"}</button>;
  const folderForm = form.open ? <div className="sb-srcsub sb-notesform" role="group" aria-label="Your notes folder">
    <label htmlFor={inputId}>Your notes folder</label>
    <input id={inputId} type="text" value={form.folder} spellCheck={false} disabled={form.saving} data-agent-action-id={SB_IDS.calNotesFolderPath} data-agent-effect-class="read_only" data-agent-input-kind="text"
      onChange={(event) => { const next = event.currentTarget.value; setForm((current) => ({ ...current, folder: next })); }}
      onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); void saveFolder(); } }} />
    <button type="button" disabled={form.saving} onClick={() => void browse()}>Browse…</button>
    <button type="button" className="btn-primary" disabled={form.saving || !form.folder.trim()} data-agent-action-id={SB_IDS.calNotesFolderSave} data-agent-effect-class="reversible_state_change" onClick={() => void saveFolder()}>Save</button>
    <button type="button" data-agent-action-id={SB_IDS.calNotesFolderCancel} data-agent-effect-class="read_only" onClick={() => setForm({ open: false, folder: "", refused: null, saving: false })}>Cancel</button>
    {form.refused ? <span className="sb-say sb-say-stop" role="alert" data-testid="sb-cal-notes-refused">{form.refused}</span> : <span className="sb-muted sb-wide-line">{NOTES_FOLDER_HINT}</span>}
  </div> : null;

  if (compact) {
    if (!value || value.folder) return null;
    return <><span className="sb-notesbrief" data-testid="sb-cal-notes-line">Your notes: not set · {choose}</span>{folderForm}</>;
  }
  const listed = sortedSubjects(subjects);
  return <>
    <div className="sb-srcline" role="group" aria-label="Your notes" data-testid="sb-cal-notes-line">
      <span className="sb-srck">Your notes</span>
      {status.error ? <span className="sb-warn">Could not read the notes state: {status.error}</span> : null}
      {value && !value.folder ? <span>not set</span> : null}
      {value?.folder ? <span className="sb-pathv" title={value.folder}>{shortFolder(value.folder)}</span> : null}
      {value?.folder && value.state === "ok" ? notesCounts(value).map((part, index) => <span key={index}>{index ? <span className="sb-sep">· </span> : null}{part}</span>) : null}
      {value?.folder && value.state !== "ok" ? <span className="sb-warn">{value.reason ?? "Your notes cannot be read now."}</span> : null}
      {value?.folder ? <button type="button" className="sb-btn-small" disabled={busy} data-agent-action-id={SB_IDS.calNotesRefresh} data-agent-effect-class="reversible_state_change" onClick={() => void refresh()}>Refresh from your notes</button> : null}
      {choose}
    </div>
    {folderForm}
    {(value?.unmatched ?? []).map((entry, index) => <div key={entry.vault_id} className="sb-srcsub" data-testid="sb-cal-notes-unmatched">
      <span>Not matched:</span><span className="sb-vid">{entry.label}</span>
      <label htmlFor={`${inputId}-m${index}`}>Match to…</label>
      <select id={`${inputId}-m${index}`} value="" disabled={busy} data-agent-action-id={idFor(SB_IDS.calNotesMatch, String(index + 1))} data-agent-effect-class="reversible_state_change" data-agent-input-kind="select"
        onChange={(event) => { const choice = event.currentTarget.value; if (choice) void match(entry.vault_id, entry.label, choice === "-" ? null : choice); }}>
        <option value="">Choose a subject</option>
        {listed.map((subject) => <option key={subject.subject_id} value={subject.subject_id}>{subjectLabel(subjects, subject)}</option>)}
        <option value="-">Nobody</option>
      </select>
    </div>)}
  </>;
}
