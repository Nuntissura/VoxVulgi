import { useEffect, useId, useState, useSyncExternalStore } from "react";
import { open as openFolderPicker } from "@tauri-apps/plugin-dialog";
import { SB_IDS, groupDigits } from "./galleryModel";
import { RUN_POLL_MS, cancelRun, pollRun, runErrorCode, runErrorText, toSourcebookError } from "./sourcebookApi";
import { readIsolatedHeadless, type BridgeProbe } from "./adoptApi";
import { sortedSubjects, subjectLabel, type SubjectCatalogState } from "./subjectCatalog";
import type { SetStatus } from "./UnplacedShelf";
import {
  IMPORT_HINT,
  awaitRun,
  confirmAuthorityText,
  confirmEvents,
  countText,
  dayText,
  importReportOf,
  previewImport,
  startImport,
  startImportRetire,
  undoRun,
  type ImportLine,
  type ImportReport,
  type ImportResult,
} from "./calendarApi";

/**
 * WP-0362 events from an old job (VV-0362-POLICY-018 to 023, TD-017 to TD-021; decisions job-import, confirm; mock-up states
 * show-all, import, import-report): under Show all the old job's line ("Old job · <task folder> · 456 events · 418 unconfirmed")
 * with the one bulk confirm "Confirm the N from the authority list" (N counts those still unconfirmed), "Remove these events from
 * the calendar" (a run with Undo) and "Bring in events from an old job…"; the flow is the folder field with Browse… and Check (a
 * read run that writes nothing), the report in one scroller and the bar "About ▾ · Bring in events" (the start has its agent id only
 * on an isolated --agent-headless profile, as WP-0365's). The flow lives in this module, so switching tabs keeps it.
 */
type Say = { message: string; code?: string };
export type ImportFlow =
  | { step: "closed" }
  | { step: "folder"; refused: Say | null }
  | { step: "checking"; runId: string; cancelling: boolean }
  | { step: "report"; runId: string; report: ImportReport }
  | { step: "starting"; runId: string; report: ImportReport }
  | { step: "bringing"; runId: string; label: string };
export type ImportSession = { folder: string; subject: string; flow: ImportFlow; startError: Say | null };
const INITIAL: ImportSession = { folder: "", subject: "", flow: { step: "closed" }, startError: null };
let session: ImportSession = INITIAL;
let isolatedKnown: boolean | null = null;
const listeners = new Set<() => void>();
function setSession(update: (current: ImportSession) => ImportSession) {
  const next = update(session);
  if (next === session) return;
  session = next;
  for (const listener of [...listeners]) listener();
}
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
const snapshot = () => session;
export const importFlowOpen = () => session.flow.step !== "closed";
export function openImportFlow(subjectId: string | null) {
  setSession((current) => ({ ...current, subject: current.subject || subjectId || "", flow: current.flow.step === "closed" ? { step: "folder", refused: null } : current.flow, startError: null }));
}
/** Tests start each case from the closed flow. */
export function resetCalendarImport() {
  isolatedKnown = null;
  setSession(() => INITIAL);
}
export const useImportSession = () => useSyncExternalStore(subscribe, snapshot);

function useIsolated(probe: BridgeProbe | undefined): boolean {
  const [value, setValue] = useState(isolatedKnown === true);
  useEffect(() => {
    if (isolatedKnown !== null) { setValue(isolatedKnown); return; }
    let live = true;
    void readIsolatedHeadless(probe).then((answer) => { if (live && answer !== null) { isolatedKnown = answer; setValue(answer); } });
    return () => { live = false; };
  }, [probe]);
  return value;
}

/** "456 · 182 from the authority list · 184 from captions · 90 date clusters without a name (folded)". */
export function eventsLine(report: ImportReport): string[] {
  const r = report.registry;
  return [groupDigits(r.rows), `${groupDigits(r.authority)} from the authority list`, `${groupDigits(r.caption)} from captions`, `${groupDigits(r.unlabelled)} date clusters without a name (folded)`];
}
export function datesLine(report: ImportReport): string[] {
  const r = report.registry;
  return [`${groupDigits(r.day)} days`, `${groupDigits(r.month)} months`, `first ${dayText(r.first_day, { weekday: false })}`, `last ${dayText(r.last_day, { weekday: false })}`];
}
export function indexLine(report: ImportReport): string[] {
  const i = report.index;
  return [`${groupDigits(i.rows)} rows`, `${groupDigits(i.folded_by_date)} joined to an event of the same day`, `${groupDigits(i.folded_by_label)} joined by the date in their label`];
}
export const notEventsText = (count: number) => `${groupDigits(count)} ${count === 1 ? "row that is not an event" : "rows that are not events"}: kept with the import, not on the calendar`;
export const importCountsText = (report: ImportReport) => `${groupDigits(report.registry.new + report.registry.changed)} events arrive unconfirmed · nothing is written in the job`;

/** The old job lines under Show all, with the one bulk confirm, Remove and the flow's opener. */
export function ImportLines({ imports, subjectId, setStatus, onChanged }: { imports: readonly ImportLine[]; subjectId: string | null; setStatus: SetStatus; onChanged: () => void }) {
  const [busy, setBusy] = useState(false);
  const fail = (error: unknown) => { const failure = toSourcebookError(error); setStatus({ text: failure.message, tone: "stop", code: failure.code }); };
  async function confirmAuthority(line: ImportLine) {
    setBusy(true);
    try {
      const answer = await confirmEvents({ import_id: line.import_id, label_basis: "authority", confirmed: true });
      const runId = answer.run_id;
      // D2: the import_id path answers changed null at once; the count is the finished run's report.changed.
      const finished = runId ? await awaitRun<{ changed?: number | null }>(runId) : null;
      const changed = finished?.report?.changed ?? answer.changed ?? 0;
      setStatus({ text: `Saved: ${countText(changed, "event", "events")} from the authority list confirmed.`, tone: "ok", undo: runId ? async () => { await undoRun(runId); onChanged(); return "Undone."; } : undefined });
      onChanged();
    } catch (error) { fail(error); } finally { setBusy(false); }
  }
  async function remove(line: ImportLine) {
    setBusy(true);
    try {
      const { run_id: runId } = await startImportRetire(line.import_id, false);
      await awaitRun(runId);
      setStatus({ text: `Saved: the events of ${line.label} you never confirmed or edited are off the calendar; nothing is deleted.`, tone: "ok", undo: async () => { await undoRun(runId); onChanged(); return "Undone."; } });
      onChanged();
    } catch (error) { fail(error); } finally { setBusy(false); }
  }
  const open = <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.calImportOpen} data-agent-effect-class="read_only" onClick={() => openImportFlow(subjectId)}>Bring in events from an old job…</button>;
  if (!imports.length) return <div className="sb-srcline" role="group" aria-label="Old job events" data-testid="sb-cal-import-line"><span className="sb-srck">Old jobs</span><span className="sb-muted">none brought in</span>{open}</div>;
  return <>{imports.map((line, index) => <div key={line.import_id} className="sb-srcline" role="group" aria-label="Old job events" data-testid="sb-cal-import-line">
    <span className="sb-srck">Old job</span>
    <span className="sb-srclbl" title={line.label}>{line.label}</span>
    <span>{groupDigits(line.events)} events<span className="sb-sep"> · </span>{groupDigits(line.unconfirmed)} unconfirmed{line.state && line.state !== "active" ? <><span className="sb-sep"> · </span>{line.state}</> : null}</span>
    {index === 0 && line.authority_unconfirmed > 0 ? <button type="button" className="sb-btn-small" disabled={busy} data-agent-action-id={SB_IDS.calImportConfirmAuthority} data-agent-effect-class="reversible_state_change" onClick={() => void confirmAuthority(line)}>{confirmAuthorityText(line.authority_unconfirmed)}</button> : null}
    {index === 0 && line.unconfirmed > 0 ? <button type="button" className="sb-btn-small" disabled={busy} data-agent-action-id={SB_IDS.calImportRemove} data-agent-effect-class="reversible_state_change" onClick={() => void remove(line)}>Remove these events from the calendar</button> : null}
    {index === imports.length - 1 ? open : null}
  </div>)}</>;
}

/** The flow: folder, Check, report and the bar; it replaces the list while it is open. */
export function CalendarImportFlow({ subjects, setStatus, onDone, visible, pollMs = RUN_POLL_MS, probe }: {
  subjects: SubjectCatalogState; setStatus: SetStatus; onDone: () => void; visible: boolean; pollMs?: number; probe?: BridgeProbe;
}) {
  const s = useImportSession();
  const isolated = useIsolated(probe);
  const inputId = useId();
  const subjectSelect = useId();
  const [notEventsOpen, setNotEventsOpen] = useState(false);

  const checkingRun = s.flow.step === "checking" && s.flow.runId ? s.flow.runId : null;
  useEffect(() => {
    if (!checkingRun || !visible) return;
    const runId = checkingRun;
    const poll = pollRun<unknown>(runId, {
      onUpdate: (status) => {
        if (status.state === "running") return;
        setSession((current) => {
          if (current.flow.step !== "checking" || current.flow.runId !== runId) return current;
          if (status.state === "done") {
            const report = importReportOf(status.report);
            return report ? { ...current, flow: { step: "report", runId, report } } : { ...current, flow: { step: "folder", refused: { message: "The check ended without a report; check again." } } };
          }
          if (status.state === "cancelled") return { ...current, flow: { step: "folder", refused: null } };
          return { ...current, flow: { step: "folder", refused: { message: runErrorText(status.error, "The check did not finish; check again."), code: runErrorCode(status.error) } } };
        });
      },
      onError: (error) => setSession((current) => (current.flow.step === "checking" && current.flow.runId === runId ? { ...current, flow: { step: "folder", refused: { message: `Could not read the check: ${error.message}`, code: error.code } } } : current)),
    }, { intervalMs: pollMs, view: "calendar" });
    return () => poll.stop();
  }, [checkingRun, visible]);

  const bringingRun = s.flow.step === "bringing" ? s.flow.runId : null;
  useEffect(() => {
    if (!bringingRun || !visible) return;
    const runId = bringingRun;
    const label = s.flow.step === "bringing" ? s.flow.label : "";
    const poll = pollRun<ImportResult>(runId, {
      onUpdate: (status) => {
        if (status.state === "running") return;
        if (status.state === "done") {
          const result = status.report;
          setStatus({ text: `Brought in ${groupDigits(result?.written.events ?? 0)} events from ${label}, all unconfirmed${result?.changed_kept_edits ? `; ${groupDigits(result.changed_kept_edits)} changed in the old list, your edits kept` : ""}.`, tone: "ok" });
        } else {
          setStatus({ text: runErrorText(status.error, "Bringing in the events did not finish."), tone: "stop", code: runErrorCode(status.error) });
        }
        setSession((current) => ({ ...current, flow: { step: "closed" } }));
        onDone();
      },
      onError: (error) => { setStatus({ text: `Could not read the bring-in: ${error.message}`, tone: "stop", code: error.code }); setSession((current) => ({ ...current, flow: { step: "closed" } })); },
    }, { intervalMs: pollMs, view: "calendar" });
    return () => poll.stop();
  }, [bringingRun, visible]);

  async function check(subjectOverride?: string) {
    const folder = snapshot().folder.trim();
    if (!folder) return;
    const subject = subjectOverride ?? snapshot().subject;
    setSession((current) => ({ ...current, subject, startError: null, flow: { step: "checking", runId: "", cancelling: false } }));
    try {
      const { run_id: started } = await previewImport(folder, subject || null);
      setSession((current) => (current.flow.step === "checking" && current.flow.runId === "" ? { ...current, flow: { ...current.flow, runId: started } } : current));
    } catch (error) {
      const failure = toSourcebookError(error);
      setSession((current) => ({ ...current, flow: { step: "folder", refused: { message: failure.message, code: failure.code } } }));
    }
  }

  async function stop() {
    const flow = snapshot().flow;
    if (flow.step !== "checking" || !flow.runId || flow.cancelling) return;
    setSession((current) => (current.flow.step === "checking" ? { ...current, flow: { ...current.flow, cancelling: true } } : current));
    try { await cancelRun(flow.runId, "calendar"); } catch (error) {
      const failure = toSourcebookError(error);
      setSession((current) => ({ ...current, flow: { step: "folder", refused: { message: failure.message, code: failure.code } } }));
    }
  }

  /** The operator's press is the approval of this exact report. */
  async function bringIn() {
    const current = snapshot();
    if (current.flow.step !== "report") return;
    const { report, runId } = current.flow;
    setSession((now) => ({ ...now, startError: null, flow: { step: "starting", runId, report } }));
    try {
      const started = await startImport({ preview_run_id: runId, report_hash: report.report_hash, subject_id: current.subject || null });
      setSession((now) => ({ ...now, flow: { step: "bringing", runId: started.run_id, label: report.job.label } }));
    } catch (error) {
      const failure = toSourcebookError(error);
      setSession((now) => ({ ...now, startError: { message: failure.message, code: failure.code }, flow: { step: "report", runId, report } }));
    }
  }

  async function browse() {
    try {
      const selected = await openFolderPicker({ directory: true, multiple: false, title: "Choose the old job’s task folder" });
      if (typeof selected === "string" && selected) setSession((current) => ({ ...current, folder: selected }));
    } catch {
      // The picker was closed or is not available; the field keeps its text.
    }
  }

  const flow = s.flow;
  const checking = flow.step === "checking" || flow.step === "starting" || flow.step === "bringing";
  const report = flow.step === "report" || flow.step === "starting" ? flow.report : null;
  const startAgent = isolated ? { "data-agent-action-id": SB_IDS.calImportStart, "data-agent-effect-class": "reversible_state_change" } : {};
  return <div className="sb-cflow" data-testid="sb-cal-import" data-flow={flow.step}>
    <div className="sb-strip sb-folder">
      <label htmlFor={inputId}>Old job folder</label>
      <input id={inputId} type="text" value={s.folder} spellCheck={false} disabled={checking} data-agent-action-id={SB_IDS.calImportFolder} data-agent-effect-class="read_only" data-agent-input-kind="text"
        onChange={(event) => { const value = event.currentTarget.value; setSession((current) => ({ ...current, folder: value })); }}
        onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); void check(); } }} />
      <button type="button" disabled={checking} onClick={() => void browse()}>Browse…</button>
      <button type="button" className="btn-primary" disabled={checking || !s.folder.trim()} data-agent-action-id={SB_IDS.calImportCheck} data-agent-effect-class="read_only" onClick={() => void check()}>Check</button>
      {flow.step !== "bringing" ? <button type="button" data-agent-action-id={SB_IDS.calImportCancel} data-agent-effect-class="read_only" onClick={() => setSession((current) => ({ ...current, flow: { step: "closed" }, startError: null }))}>Cancel</button> : null}
    </div>
    {flow.step === "folder" ? <>
      {flow.refused ? <p className="sb-say sb-say-stop" role="alert" data-testid="sb-cal-import-refused" data-error-code={flow.refused.code}>{flow.refused.message}</p> : null}
      <p className="sb-flowhint">{IMPORT_HINT}</p>
    </> : null}
    {flow.step === "checking" ? <div className="sb-runline" role="status" data-testid="sb-cal-import-checking"><span className="sb-spin" aria-hidden="true" /><span>Checking the event list…</span>
      <button type="button" className="sb-btn-small" disabled={!flow.runId || flow.cancelling} data-agent-action-id={SB_IDS.calImportStop} data-agent-effect-class="read_only" onClick={() => void stop()}>{flow.cancelling ? "Stopping…" : "Stop"}</button></div> : null}
    {flow.step === "bringing" ? <div className="sb-runline" role="status" data-testid="sb-cal-import-bringing"><span className="sb-spin" aria-hidden="true" /><span>Bringing in the events of {flow.label}…</span></div> : null}
    {report ? <>
      <div className="sb-report" role="region" aria-label="Report" data-agent-scroll-region="true" data-testid="sb-cal-import-report">
        <div className="sb-rl"><span className="sb-rl-k">Job</span><strong className="sb-rjob" title={report.job.folder_read}>{report.job.label}</strong></div>
        <table className="sb-reptable">
          <thead><tr><th>File</th><th className="sb-num">Rows</th><th className="sb-num">Unreadable</th><th>SHA-256</th></tr></thead>
          <tbody>{report.files.map((file) => <tr key={file.name}><td className="sb-pathv sb-fpath" title={file.name}>{file.name}</td><td className="sb-num">{groupDigits(file.rows)}</td><td className="sb-num">{groupDigits(file.unreadable_lines)}</td><td className="sb-pathv">{file.sha256.slice(0, 16)}…</td></tr>)}</tbody>
        </table>
        <div className="sb-rl" data-testid="sb-cal-import-events"><span className="sb-rl-k">Events</span>{eventsLine(report).map((part, index) => <span key={index}>{index ? <><span className="sb-sep">· </span>{part}</> : <strong>{part}</strong>}</span>)}</div>
        <div className="sb-rl"><span className="sb-rl-k">Dates</span>{datesLine(report).map((part, index) => <span key={index}>{index ? <span className="sb-sep">· </span> : null}{part}</span>)}</div>
        <div className="sb-rl"><span className="sb-rl-k">Already in VoxVulgi</span><span>{groupDigits(report.registry.unchanged + report.registry.changed)}<span className="sb-sep"> · </span>changed {groupDigits(report.registry.changed)}<span className="sb-sep"> · </span><strong>new {groupDigits(report.registry.new)}</strong></span></div>
        <div className="sb-rl"><span className="sb-rl-k">Event index</span>{indexLine(report).map((part, index) => <span key={index}>{index ? <span className="sb-sep">· </span> : null}{part}</span>)}</div>
        {report.index.kept_not_events > 0 ? <details className="sb-prob" open={notEventsOpen} data-testid="sb-cal-import-not-events">
          <summary data-agent-action-id={SB_IDS.calImportNotEvents} data-agent-effect-class="read_only" aria-expanded={notEventsOpen} onClick={(event) => { event.preventDefault(); setNotEventsOpen(!notEventsOpen); }}>
            <span className="sb-rl-k">Not events</span><span>{notEventsText(report.index.kept_not_events)}</span>{report.samples.kept_not_events.length ? <span className="sb-show">Show labels</span> : null}
          </summary>
          {notEventsOpen ? <ul className="sb-snames">{report.samples.kept_not_events.map((label, index) => <li key={index}>{label}</li>)}</ul> : null}
        </details> : null}
        {report.samples.unreadable.length || report.files.some((file) => file.unreadable_lines > 0) ? <div className="sb-rl"><span className="sb-rl-k">Unreadable lines</span>
          {report.samples.unreadable.length ? `lines ${report.samples.unreadable.slice(0, 10).map((line) => groupDigits(line)).join(", ")}${report.samples.unreadable.length > 10 ? ", …" : ""}` : groupDigits(report.files.reduce((sum, file) => sum + file.unreadable_lines, 0))}</div> : null}
        <div className="sb-rl"><span className="sb-rl-k">About</span>{report.subject.name ?? "nobody (choose below)"}</div>
      </div>
      <div className="sb-approve" role="group" aria-label="Bring in events" data-testid="sb-cal-import-approve">
        <label htmlFor={subjectSelect}>About</label>
        <select id={subjectSelect} value={s.subject} disabled={flow.step === "starting"} data-agent-action-id={SB_IDS.calImportSubject} data-agent-effect-class="read_only" data-agent-input-kind="select"
          onChange={(event) => { const value = event.currentTarget.value; void check(value); }}>
          {sortedSubjects(subjects).map((entry) => <option key={entry.subject_id} value={entry.subject_id}>{subjectLabel(subjects, entry)}</option>)}
          <option value="">Nobody</option>
        </select>
        <button type="button" className="btn-primary" disabled={flow.step === "starting"} data-testid="sb-cal-import-start" {...startAgent} onClick={() => void bringIn()}>{flow.step === "starting" ? "Starting…" : "Bring in events"}</button>
        <span className="sb-approve-counts">{importCountsText(report)}</span>
        {s.startError ? <span className="sb-say sb-say-stop" role="alert" data-testid="sb-cal-import-start-error" data-error-code={s.startError.code}>{s.startError.message}</span> : null}
      </div>
    </> : null}
  </div>;
}
