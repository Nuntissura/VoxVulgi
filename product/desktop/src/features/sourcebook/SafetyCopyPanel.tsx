import { memo, useCallback, useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { SB_IDS, formatDay, groupDigits } from "./galleryModel";
import {
  RUN_POLL_MS,
  SourcebookError,
  cancelRun,
  isTerminalRun,
  pollRun,
  previewRestore,
  readJournalStatus,
  readRuns,
  runErrorCode,
  runErrorText,
  startNewSafetyCopy,
  startPictureHashing,
  startRemovedCheck,
  startRestore,
  toSourcebookError,
  verifyJournal,
  type JournalStatusAnswer,
  type JournalVerifyAnswer,
  type PathPrefix,
  type RestoreInput,
  type RestoreReport,
  type RunPoll,
  type RunStatus,
  type SourcebookDataDirStatus,
  type SourcebookErrorCode,
} from "./sourcebookApi";
import "./sourcebook.css";

/**
 * WP-0364 SafetyCopyPanel (VV-0364-POLICY-001 to 018, 031; VV-0364-TD-034, TD-038): Check now, Upkeep and
 * "Restore from a safety copy…" inside Options > Diagnostics > Sourcebook safety copy. Rules and an inline
 * disclosure, no modal and no boxed panels. Folder pickers and "Start new safety copy…" are not agent actions;
 * agents give folders through the commands' inputs.
 */
export const FOREIGN_SENTENCE = "This safety copy belongs to another library. Start a new safety copy; then you can restore from the old folder.";
export const MAX_PATH_PREFIXES = 8;
/** Report rows in the order of VV-0364-POLICY-011; kinds the copy holds beyond these follow under their wire name. */
export const REPORT_KINDS: ReadonlyArray<[string, string]> = [
  ["note.text", "Note"],
  ["item.hidden_everywhere", "Hidden"],
  ["item.hash", "Scrape id"],
  ["item.removed", "Removed"],
];
const PHASES: ReadonlyArray<[string, string]> = [
  ["check", "checking the copy"],
  ["fold", "reading the facts"],
  ["hash", "giving pictures their scrape id"],
  ["map", "finding the items"],
  ["regist", "adding pictures"],
  ["write", "writing facts"],
  ["report", "making the report"],
];
const RESTORE_RUN = /restore|preview/;

/**
 * WP-0361 (VV-0361-POLICY-034, decision restore): the eight subject kinds report as three rows, each the sum of its
 * kinds' counts, and subject notes ("note.text (subjects)") as a row of their own after Note.
 */
export const SUBJECT_REPORT_GROUPS: ReadonlyArray<{ key: string; label: string; kinds: readonly string[] }> = [
  { key: "subjects", label: "Subjects", kinds: ["subject.names", "subject.info", "subject.state"] },
  { key: "members-and-sources", label: "Members and sources", kinds: ["subject.member", "source.def", "source.link"] },
  { key: "books", label: "Books", kinds: ["book.member", "book.hidden"] },
];
export const SUBJECT_NOTES_KIND = "note.text (subjects)";
export type ReportRow = { key: string; label: string; kinds: string[]; inCopy: number; restored: number; already: number; kept: number; notMatched: number };

/** The report table's rows: Note, Note on subjects, Hidden, Scrape id, Removed, other kinds by wire name, then the subject groups. */
export function reportRows(report: RestoreReport): ReportRow[] {
  const perKind = report.per_kind ?? {};
  const grouped = new Set<string>([SUBJECT_NOTES_KIND, ...SUBJECT_REPORT_GROUPS.flatMap((group) => group.kinds)]);
  const row = (key: string, label: string, kinds: readonly string[]): ReportRow => {
    const sum = { inCopy: 0, restored: 0, already: 0, kept: 0, notMatched: 0 };
    for (const kind of kinds) {
      const counts = perKind[kind];
      sum.inCopy += counts?.in_copy ?? report.source?.lines_per_kind?.[kind] ?? 0;
      sum.restored += counts?.restored ?? 0;
      sum.already += counts?.already ?? 0;
      sum.kept += counts?.kept ?? 0;
      sum.notMatched += counts?.not_matched ?? 0;
    }
    return { key, label, kinds: [...kinds], ...sum };
  };
  const [note, ...restOfItems] = REPORT_KINDS;
  const others = Object.keys(perKind).filter((kind) => !REPORT_KINDS.some(([known]) => known === kind) && !grouped.has(kind));
  return [
    row(note[0], note[1], [note[0]]),
    row("subject-notes", "Note on subjects", [SUBJECT_NOTES_KIND]),
    ...restOfItems.map(([kind, label]) => row(kind, label, [kind])),
    ...others.map((kind) => row(kind, kind, [kind])),
    ...SUBJECT_REPORT_GROUPS.map((group) => row(group.key, group.label, group.kinds)),
  ];
}

/** "Subjects found by: same subject 3 · name 1 · made new 2 · ambiguous, made new 0; book items not found: 4." or null for a report without them. */
export function subjectsSummaryText(report: RestoreReport): string | null {
  const mapped = report.subjects_mapped_by;
  if (!mapped && report.book_items_not_found === undefined && !report.unknown_kind_lines) return null;
  const head = `Subjects found by: same subject ${n(mapped?.id)} · name ${n(mapped?.name)} · made new ${n(mapped?.created)} · ambiguous, made new ${n(mapped?.ambiguous)}; book items not found: ${n(report.book_items_not_found)}.`;
  return report.unknown_kind_lines ? `${head} Lines of a later version not understood: ${n(report.unknown_kind_lines)}.` : head;
}

type Mode = "preview" | "restore" | "partial";
type RestoreRun = { runId: string; mode: Mode; sourceDir: string; status: RunStatus<RestoreReport> | null; error: string | null };
type Shown = { report: RestoreReport; mode: Mode; sourceDir: string };

const n = groupDigits;
const pad = (value: number) => String(value).padStart(2, "0");

export function whenText(ms: number | null | undefined, now = Date.now()): string {
  if (!ms || !Number.isFinite(ms)) return "not yet";
  const date = new Date(ms);
  const time = `${pad(date.getHours())}:${pad(date.getMinutes())}`;
  return new Date(now).toDateString() === date.toDateString() ? `today ${time}` : `${formatDay(ms)} ${time}`;
}

export function phaseText(status: RunStatus | null): string {
  const phase = status?.phase ?? status?.progress?.phase ?? "";
  const index = PHASES.findIndex(([key]) => phase.toLowerCase().includes(key));
  const words = index >= 0 ? `Step ${index + 1} of ${PHASES.length}, ${PHASES[index][1]}` : phase || "Starting";
  const progress = status?.progress;
  return progress && progress.total > 0 ? `${words}: ${n(progress.done)} of ${n(progress.total)}` : `${words}…`;
}

export function damageText(report: RestoreReport | null | undefined): string | null {
  const damage = report?.source?.damage;
  if (!damage) return null;
  return `This safety copy is damaged at save ${n(damage.seq)}: file ${damage.segment}, line ${n(damage.line_in_segment)} (${damage.reason}). Restore stops at the first damage and writes nothing. Choose another copy, such as the mirror, or restore only the part before the damage.`;
}

function totals(report: RestoreReport) {
  const sum = { restored: 0, already: 0, kept: 0, not_matched: 0 };
  for (const counts of Object.values(report.per_kind ?? {})) {
    sum.restored += counts.restored ?? 0;
    sum.already += counts.already ?? 0;
    sum.kept += counts.kept ?? 0;
    sum.not_matched += counts.not_matched ?? 0;
  }
  return sum;
}

function identityText(identity: RestoreReport["unmatched_sample"][number]): string {
  const parts = [`item ${identity.item_id}`];
  if (identity.hash) parts.push(`scrape id ${identity.hash}`);
  if (identity.service || identity.media_id) parts.push(`source ${identity.service ?? "?"} ${identity.media_id ?? "?"}`);
  if (identity.media_path) parts.push(`path ${identity.media_path}`);
  return parts.join("; ");
}

/** Runs `callback` once after the next paint; the timer also fires in a hidden window, where frames may not come. */
export function afterPaint(callback: () => void, backupMs = 100): () => void {
  let done = false;
  const once = () => { if (!done) { done = true; callback(); } };
  let inner: ReturnType<typeof setTimeout> | null = null;
  const frame = typeof requestAnimationFrame === "function" ? requestAnimationFrame(() => { inner = setTimeout(once, 0); }) : null;
  const backup = setTimeout(once, backupMs);
  return () => {
    done = true;
    if (frame !== null && typeof cancelAnimationFrame === "function") cancelAnimationFrame(frame);
    if (inner !== null) clearTimeout(inner);
    clearTimeout(backup);
  };
}

/** Runs `callback` when the window is idle, at the latest after `timeoutMs` (requestIdleCallback, else a timer). */
export function whenIdle(callback: () => void, timeoutMs = 1_500): () => void {
  const idle = window as Window & { requestIdleCallback?: (cb: () => void, options?: { timeout: number }) => number; cancelIdleCallback?: (id: number) => void };
  if (typeof idle.requestIdleCallback === "function") {
    const id = idle.requestIdleCallback(callback, { timeout: timeoutMs });
    return () => idle.cancelIdleCallback?.(id);
  }
  const timer = setTimeout(callback, 250);
  return () => clearTimeout(timer);
}

/** Two polls of a running run that show the same phase and progress. */
export function sameOnScreen(before: RunStatus | null, after: RunStatus): boolean {
  return before !== null && before.state === "running" && after.state === "running" && before.phase === after.phase
    && before.progress?.phase === after.progress?.phase && before.progress?.done === after.progress?.done && before.progress?.total === after.progress?.total;
}

/** A failed run's {code, message} as a SourcebookError, so the code reaches data-error-code. */
function runFailure(error: unknown, fallback: string): SourcebookError {
  return new SourcebookError((runErrorCode(error) ?? "UNKNOWN") as SourcebookErrorCode, runErrorText(error, fallback));
}

/** Memoised: a poll that only moves the progress line does not re-render the table (decision d1-d2-f3, F3). */
export const ReportTable = memo(function ReportTable({ shown, running }: { shown: Shown; running: boolean }) {
  const { report, mode, sourceDir } = shown;
  const [showMissing, setShowMissing] = useState(false);
  const damaged = Boolean(report.source?.damage) && mode !== "partial";
  const rows = reportRows(report);
  const subjects = damaged ? null : subjectsSummaryText(report);
  const caption = damaged
    ? `Saves read before the damage: ${n(report.source.last_good_seq)}`
    : `${mode === "preview" ? "Preview of the safety copy from" : "Restored from"} ${sourceDir || "the chosen folder"}${running ? " (the table fills in when the restore ends)" : ""}`;
  const cell = (value: number | undefined) => (damaged ? "–" : n(value));
  const mapped = report.mapped_by ?? {};
  const notes = [
    report.dry_run && report.needs_hashing ? `pictures that get their scrape id first: ${n(report.needs_hashing)}` : "",
    report.ambiguous ? `found on more than one item (the first was used): ${n(report.ambiguous)}` : "",
    report.ladder_disagreements ? `items the keys placed differently: ${n(report.ladder_disagreements)}` : "",
    report.collided ? `copy items that met on one item: ${n(report.collided)}` : "",
    report.removed_not_registered ? `removed pictures not added: ${n(report.removed_not_registered)}` : "",
    report.busy_chunks ? `chunks that stayed busy (Restore again writes them): ${n(report.busy_chunks)}` : "",
    report.source?.torn_tail ? "the copy's last line was unfinished (a crash during a save) and was not used" : "",
  ].filter(Boolean);
  const sample = report.unmatched_sample ?? [];
  return <>
    <table className="sb-report" data-testid="sb-safety-report">
      <caption>{caption}</caption>
      <thead><tr><th scope="col">Kind</th><th scope="col">In the safety copy</th><th scope="col">Restored</th><th scope="col">Already there</th><th scope="col">Kept</th><th scope="col">Not found</th></tr></thead>
      <tbody>
        {rows.map(({ key: kind, ...row }) => <tr key={kind} data-testid={`sb-safety-report-${kind}`} data-kinds={row.kinds.join(" ")}>
          <th scope="row" title={row.kinds.length > 1 || kind !== row.kinds[0] ? row.kinds.join(", ") : undefined}>{row.label}</th>
          <td>{n(row.inCopy)}</td>
          <td>{cell(row.restored)}</td>
          <td>{cell(row.already)}</td>
          <td>{cell(row.kept)}</td>
          <td>{cell(row.notMatched)}</td>
        </tr>)}
      </tbody>
    </table>
    {subjects ? <p className="sb-sumline" data-testid="sb-safety-report-subjects-summary">{subjects}</p> : null}
    {damaged ? null : <p className="sb-sumline" data-testid="sb-safety-report-summary">
      Found by: same item <strong>{n(mapped.item_id)}</strong> · scrape id <strong>{n(mapped.hash)}</strong> · source <strong>{n(mapped.source)}</strong> · path <strong>{n(mapped.path)}</strong>.{" "}
      {mode === "preview" ? "Pictures the pictures folder would add" : "Pictures added"}: <strong>{n(report.registered)}</strong>; files missing: <strong>{n(report.file_missing)}</strong>; files that {mode === "preview" ? "do" : "did"} not match their name: <strong>{n(report.hash_mismatch)}</strong>.
      {notes.length ? ` Also: ${notes.join("; ")}.` : ""}
      {sample.length ? <> <button type="button" className="sb-btn-small" aria-expanded={showMissing} onClick={() => setShowMissing((value) => !value)}>{showMissing ? "Hide not found" : `Show not found (${sample.length})`}</button></> : null}
    </p>}
    {showMissing && sample.length && !damaged ? <ul className="sb-notfound" aria-label="Not found (first 50, by their keys)">
      {sample.map((identity) => <li key={identity.item_id}>{identityText(identity)}</li>)}
    </ul> : null}
  </>;
});

export function SafetyCopyPanel({ onDataDirChanged, pollMs = RUN_POLL_MS }: { onDataDirChanged?: (status: SourcebookDataDirStatus) => void; pollMs?: number }) {
  const [journal, setJournal] = useState<JournalStatusAnswer | null>(null);
  const [journalError, setJournalError] = useState("");
  const [check, setCheck] = useState<{ busy: boolean; answer: JournalVerifyAnswer | null; error: string }>({ busy: false, answer: null, error: "" });
  const [upkeep, setUpkeep] = useState<{ busy: boolean; message: string; code?: string }>({ busy: false, message: "" });
  const [startNew, setStartNew] = useState({ busy: false, message: "" });
  const [expanded, setExpanded] = useState(false);
  const [more, setMore] = useState(false);
  const [sourceDir, setSourceDir] = useState("");
  const [picturesDir, setPicturesDir] = useState<string | null>(null);
  const [prefixes, setPrefixes] = useState<PathPrefix[]>([]);
  const [run, setRun] = useState<RestoreRun | null>(null);
  const [shown, setShown] = useState<Shown | null>(null);
  const [message, setMessage] = useState("");
  const polls = useRef(new Set<RunPoll<unknown>>());

  useEffect(() => () => { for (const poll of polls.current) poll.stop(); polls.current.clear(); }, []);

  const refreshJournal = useCallback(async () => {
    try {
      setJournal(await readJournalStatus());
      setJournalError("");
    } catch (error) {
      setJournalError(toSourcebookError(error).message);
    }
  }, []);

  const follow = useCallback(<R,>(runId: string, onUpdate: (status: RunStatus<R>) => void): Promise<RunStatus<R> | null> => {
    const poll = pollRun<R>(runId, { onUpdate, onError: (error) => setMessage(error.code === "NOT_FOUND" ? "That run is no longer known (VoxVulgi restarted). Run it again; what was written stays." : `Could not read the run: ${error.message}`) }, { intervalMs: pollMs, view: "options" });
    polls.current.add(poll as RunPoll<unknown>);
    return poll.finished.finally(() => polls.current.delete(poll as RunPoll<unknown>));
  }, [pollMs]);

  const watchRestore = useCallback((next: RestoreRun) => {
    setRun(next);
    void follow<RestoreReport>(next.runId, (status) => {
      // A poll that changed nothing on screen keeps the same state object, so the panel does not re-render.
      setRun((current) => (current && current.runId === next.runId && !sameOnScreen(current.status, status) ? { ...current, status } : current));
      if (isTerminalRun(status.state) && status.report) setShown({ report: status.report, mode: next.mode, sourceDir: next.sourceDir });
    }).then(() => void refreshJournal());
  }, [follow, refreshJournal]);

  // Nothing is read in the Options mount task (F3): the status after the first paint, and the pickup of a restore or
  // preview still running (started by an agent, or before Options was reopened; its answer carries up to 20 run
  // reports) when the window is idle, so neither lands in the mount's long task.
  useEffect(() => {
    let live = true;
    const cancelPaint = afterPaint(() => { if (live) void refreshJournal(); });
    const cancelIdle = whenIdle(() => {
      if (!live) return;
      readRuns("options").then((answer) => {
        if (!live) return;
        const running = (answer.runs ?? []).find((entry) => entry.state === "running" && RESTORE_RUN.test(entry.kind));
        if (running) watchRestore({ runId: running.run_id, mode: /preview/.test(running.kind) ? "preview" : "restore", sourceDir: "", status: running as RunStatus<RestoreReport>, error: null });
      }).catch(() => undefined);
    });
    return () => { live = false; cancelPaint(); cancelIdle(); };
  }, [refreshJournal, watchRestore]);

  const savesOn = journal?.saves_enabled === true;
  const foreign = journal?.binding === "foreign";
  const unavailable = journal?.binding === "unavailable";
  const running = run !== null && (run.status === null || !isTerminalRun(run.status.state));
  const lastStatus = run?.status ?? null;
  const lastReport = lastStatus && isTerminalRun(lastStatus.state) ? lastStatus.report : null;
  const damage = run && run.mode !== "partial" && !running ? damageText(lastReport) : null;
  const filledPrefixes = prefixes.filter((prefix) => prefix.from.trim() && prefix.to.trim());
  const halfPrefix = prefixes.some((prefix) => Boolean(prefix.from.trim()) !== Boolean(prefix.to.trim()));
  const formReady = Boolean(sourceDir) && !halfPrefix;
  const upkeepInfo = journal?.upkeep;

  async function runCheck() {
    setCheck({ busy: true, answer: null, error: "" });
    void refreshJournal();
    try {
      setCheck({ busy: false, answer: await verifyJournal(), error: "" });
    } catch (error) {
      setCheck({ busy: false, answer: null, error: toSourcebookError(error).message });
    }
  }

  async function runUpkeep() {
    setUpkeep({ busy: true, message: "Checking removed items…" });
    try {
      const removed = await follow<{ checked?: number; marked_removed?: number; marked_present?: number }>((await startRemovedCheck()).run_id, () => undefined);
      // null: the panel closed or the run could not be read; the picture run then does not start.
      if (!removed) throw new Error("the removal check could not be followed");
      if (removed.state === "failed") throw runFailure(removed.error, "the removal check failed");
      setUpkeep({ busy: true, message: "Giving pictures their scrape id…" });
      const hashed = await follow<{ hashed?: number; skipped_large?: number; unreadable?: number }>((await startPictureHashing()).run_id, () => undefined);
      if (hashed?.state === "failed") throw runFailure(hashed.error, "the picture run failed");
      const r = removed?.report;
      const h = hashed?.report;
      setUpkeep({ busy: false, message: `Upkeep done: ${n(r?.checked)} items checked, ${n(r?.marked_removed)} marked removed, ${n(r?.marked_present)} present again; ${n(h?.hashed)} pictures got their scrape id${h?.skipped_large ? `, ${n(h.skipped_large)} too large` : ""}${h?.unreadable ? `, ${n(h.unreadable)} unreadable` : ""}.` });
    } catch (error) {
      const failure = toSourcebookError(error);
      setUpkeep({ busy: false, message: `Upkeep stopped: ${failure.message}`, code: failure.code });
    } finally {
      void refreshJournal();
    }
  }

  async function chooseStartNew() {
    const oldFolder = journal?.primary_dir ?? "";
    const selected = await open({ directory: true, multiple: false, title: "Choose an empty or new folder for the new safety copy" });
    if (!selected || typeof selected !== "string") return;
    setStartNew({ busy: true, message: "Starting a new safety copy…" });
    try {
      const status = await startNewSafetyCopy(selected);
      onDataDirChanged?.(status);
      setStartNew({ busy: false, message: `New safety copy started in ${status.current_dir}. The old folder and its mirror were left as they are; restore from the old folder to bring its notes and hides back.` });
      if (oldFolder) { setSourceDir(oldFolder); setShown(null); setRun(null); setExpanded(true); }
    } catch (error) {
      setStartNew({ busy: false, message: `Could not start a new safety copy: ${error instanceof Error ? error.message : String(error)}` });
    } finally {
      void refreshJournal();
    }
  }

  async function chooseFolder(kind: "source" | "pictures") {
    const selected = await open({ directory: true, multiple: false, title: kind === "source" ? "Choose the safety copy to restore from" : "Choose a folder of pictures named by their scrape id" });
    if (!selected || typeof selected !== "string") return;
    if (kind === "source") { setSourceDir(selected); setShown(null); setRun(null); } else setPicturesDir(selected);
  }

  async function begin(mode: Mode) {
    const input: RestoreInput = { source_dir: sourceDir, pictures_dir: picturesDir, path_prefixes: filledPrefixes.map((prefix) => ({ from: prefix.from.trim(), to: prefix.to.trim() })), allow_partial: mode === "partial" };
    setMessage("");
    try {
      const started = mode === "preview" ? await previewRestore(input) : await startRestore(input);
      watchRestore({ runId: started.run_id, mode, sourceDir, status: null, error: null });
    } catch (error) {
      const failure = toSourcebookError(error);
      setMessage(failure.code === "BUSY" ? `Another restore, preview or Facial folder run is running: ${failure.message}` : failure.message);
    }
  }

  function setPrefix(index: number, side: keyof PathPrefix, value: string) {
    setPrefixes((current) => {
      const next = [...current];
      next[index] = { ...(next[index] ?? { from: "", to: "" }), [side]: value };
      return next.slice(0, MAX_PATH_PREFIXES);
    });
  }
  const prefixRows = prefixes.length < MAX_PATH_PREFIXES ? [...prefixes, { from: "", to: "" }] : prefixes;

  let outcome: { tone: "ok" | "info" | "warn" | "stop"; text: string; code?: string } | null = null;
  if (damage) outcome = { tone: "stop", text: damage };
  else if (run && lastStatus && !running) {
    const report = lastStatus.report;
    if (lastStatus.state === "done" && report && run.mode === "preview") {
      outcome = { tone: "info", text: `Preview: nothing was written. Restore would write the Restored column. Saves read: ${n(report.source?.last_good_seq)} of ${n(report.source?.lines)}; the copy is intact.` };
    } else if (lastStatus.state === "done" && report) {
      const sum = totals(report);
      const head = run.mode === "partial" ? `Restored the part before the damage (saves up to ${n(report.last_seq_used)}): ` : "Restore finished: ";
      outcome = { tone: "ok", text: `${head}${n(sum.restored)} facts restored, ${n(sum.already)} already there, ${n(sum.kept)} kept, ${n(sum.not_matched)} not found. ${n(report.registered)} pictures added from the pictures folder. Running it again changes nothing.` };
    } else if (lastStatus.state === "cancelled") {
      outcome = { tone: "warn", text: "Restore cancelled. What was written stays; Restore again completes the rest." };
    } else if (lastStatus.state === "failed") {
      outcome = { tone: "stop", text: `Restore stopped: ${runErrorText(lastStatus.error, "unknown error")}`, code: runErrorCode(lastStatus.error) };
    }
  }
  const restoreState = running ? (run?.mode === "preview" ? "previewing" : "restoring") : damage ? "damaged" : lastStatus?.state === "done" ? (run?.mode === "preview" ? "preview" : "done") : lastStatus?.state ?? "idle";

  return <div className="sb-safety" data-testid="sb-safety-panel" data-binding={journal?.binding ?? "unknown"} data-restore-state={restoreState}>
    {journalError ? <p className="sb-say sb-say-warn" role="status">Safety copy status is not available: {journalError}</p> : null}
    {foreign || unavailable ? <>
      <div className="sb-pline"><span className="sb-say sb-say-warn" role="status" data-testid="sb-safety-foreign">{foreign ? FOREIGN_SENTENCE : `The safety copy is not available${journal?.reason ? `: ${journal.reason}` : "."}`}</span></div>
      <div className="sb-pline">
        <button type="button" className="btn-primary" disabled={startNew.busy || running} onClick={() => void chooseStartNew()}>Start new safety copy…</button>
        <span className="sb-muted">Pick an empty or new folder. This folder and its mirror are left as they are.</span>
      </div>
    </> : null}
    {startNew.message ? <p className="sb-say sb-say-info" role="status">{startNew.message}</p> : null}
    <div className="sb-pline">
      <button type="button" data-agent-action-id={SB_IDS.safetyCheck} data-agent-effect-class="read_only" disabled={check.busy} onClick={() => void runCheck()}>Check now</button>
      {check.busy ? <span className="sb-muted" role="status">Comparing…</span>
        : check.error ? <span className="sb-say sb-say-stop" role="status">Could not check: {check.error}</span>
        : check.answer ? <span className={`sb-say ${check.answer.equal && check.answer.chain_ok ? "sb-say-ok" : "sb-say-stop"}`} role="status" data-testid="sb-safety-check-result">{verifyText(check.answer)}</span>
        : <span className="sb-muted">Compares the safety copy with Sourcebook's records; changes nothing.</span>}
    </div>
    <div className="sb-pline" data-testid="sb-safety-upkeep">
      <span className="sb-lbl">Upkeep</span>
      <span>{upkeepInfo
        ? <>Removed items last checked {whenText(upkeepInfo.removed_last_run_ms)}. Pictures with a scrape id: <strong>{n(upkeepInfo.pictures_hashed)} of {n(upkeepInfo.pictures_total)}</strong>.</>
        : journal || journalError ? "Upkeep status is not available." : "Reading the safety copy status…"}</span>
      <button type="button" data-agent-action-id={SB_IDS.safetyUpkeepRun} data-agent-effect-class="reversible_state_change" disabled={upkeep.busy || !savesOn || running} onClick={() => void runUpkeep()}>Run now</button>
      {!savesOn && journal ? <span className="sb-muted">Off while saves are off.</span> : running ? <span className="sb-muted">Waits while a restore runs.</span> : null}
      {upkeep.message ? <span className="sb-muted" role="status" data-testid="sb-safety-upkeep-message" data-error-code={upkeep.code}>{upkeep.message}</span> : null}
    </div>
    <div className="sb-pline">
      <button type="button" className="sb-disc" aria-expanded={expanded} data-agent-action-id={SB_IDS.safetyRestoreOpen} data-agent-effect-class="read_only" onClick={() => setExpanded((value) => !value)}>{expanded ? "▾" : "▸"} Restore from a safety copy…</button>
      {expanded ? null : <span className="sb-muted">Preview first. Restore never overwrites what this profile already has and can be run again.</span>}
    </div>
    {expanded ? <div className="sb-disc-body" data-testid="sb-safety-restore">
      <div className="sb-formgrid">
        <span>Safety copy to restore from</span>
        <span className="sb-pathbox" data-testid="sb-safety-source">{sourceDir || "No folder chosen"}</span>
        <button type="button" disabled={running} onClick={() => void chooseFolder("source")}>Choose folder…</button>
        <span>Pictures folder <span className="sb-muted">(optional)</span></span>
        <span className="sb-pathbox" data-testid="sb-safety-pictures">{picturesDir || "None"}</span>
        <button type="button" disabled={running} onClick={() => void chooseFolder("pictures")}>Pictures folder…</button>
      </div>
      <div className="sb-pline sb-tight">
        <button type="button" className="sb-disc sb-btn-small" aria-expanded={more} data-agent-action-id={SB_IDS.safetyRestoreMore} data-agent-effect-class="read_only" disabled={running} onClick={() => setMore((value) => !value)}>{more ? "▾" : "▸"} More: path changes{filledPrefixes.length ? ` (${filledPrefixes.length})` : ""}</button>
        <span className="sb-muted">For a library that moved to another drive or share.</span>
      </div>
      {more ? <div className="sb-pc-rows" data-testid="sb-safety-prefixes">
        <span className="sb-muted">From</span><span className="sb-muted">To</span><span />
        {prefixRows.map((prefix, index) => <PrefixRow key={index} index={index} prefix={prefix} blank={index >= prefixes.length} disabled={running}
          onChange={setPrefix} onRemove={() => setPrefixes((current) => current.filter((_, at) => at !== index))} />)}
      </div> : null}
      {halfPrefix ? <p className="sb-say sb-say-warn" role="status">Fill both From and To of each path change, or remove the row.</p> : null}
      <div className="sb-pline sb-tight">
        <button type="button" data-agent-action-id={SB_IDS.safetyRestorePreview} data-agent-effect-class="read_only" disabled={running || !formReady || foreign} onClick={() => void begin("preview")}>Preview</button>
        <button type="button" className="btn-primary" data-agent-action-id={SB_IDS.safetyRestoreRun} data-agent-effect-class="reversible_state_change" disabled={running || !formReady || !savesOn || Boolean(damage)} onClick={() => void begin("restore")}>Restore</button>
        {damage && savesOn ? <button type="button" data-agent-action-id={SB_IDS.safetyRestorePartial} data-agent-effect-class="reversible_state_change" disabled={running || !formReady} onClick={() => void begin("partial")}>Restore the part before the damage</button> : null}
        {running ? <button type="button" data-agent-action-id={SB_IDS.safetyRestoreCancel} data-agent-effect-class="read_only" onClick={() => run && void cancelRun(run.runId, "options").catch((error) => setMessage(toSourcebookError(error).message))}>Cancel</button> : null}
        {!sourceDir ? <span className="sb-muted">Choose the safety copy to restore from.</span>
          : journal && !savesOn ? <span className="sb-muted">{foreign ? `Restore needs saves on: start a new safety copy first, then restore from ${journal.primary_dir ?? "the old folder"}.` : `Restore needs saves on${journal.reason ? `: ${journal.reason}` : "."}`}</span> : null}
      </div>
      {running ? <div className="sb-pline" role="status" data-testid="sb-safety-progress">
        <span className="sb-lbl">{run?.mode === "preview" ? "Previewing" : "Restoring"}</span>
        <span>{phaseText(lastStatus)}</span>
        <span className="sb-progress" aria-hidden="true"><span style={{ width: `${lastStatus?.progress?.total ? Math.min(100, Math.round((lastStatus.progress.done / lastStatus.progress.total) * 100)) : 0}%` }} /></span>
        <span className="sb-muted">Cancel keeps what is written; running it again completes the rest.</span>
      </div> : null}
      {message ? <p className="sb-say sb-say-stop" role="alert">{message}</p> : null}
      {outcome ? <p className={`sb-say sb-say-${outcome.tone}`} role="status" data-testid="sb-safety-outcome" data-error-code={outcome.code}>{outcome.text}</p> : null}
      {shown ? <ReportTable key={`${shown.mode}-${shown.sourceDir}-${run?.runId ?? ""}`} shown={damage ? { ...shown, mode: "preview" } : shown} running={running} /> : null}
    </div> : null}
  </div>;
}

function PrefixRow({ index, prefix, blank, disabled, onChange, onRemove }: {
  index: number; prefix: PathPrefix; blank: boolean; disabled: boolean;
  onChange: (index: number, side: keyof PathPrefix, value: string) => void; onRemove: () => void;
}) {
  return <>
    <input type="text" value={prefix.from} placeholder="from" aria-label={`Path change ${index + 1} from`} disabled={disabled} onChange={(event) => onChange(index, "from", event.currentTarget.value)} />
    <input type="text" value={prefix.to} placeholder="to" aria-label={`Path change ${index + 1} to`} disabled={disabled} onChange={(event) => onChange(index, "to", event.currentTarget.value)} />
    {blank ? <span className="sb-muted">up to {MAX_PATH_PREFIXES}</span> : <button type="button" className="sb-btn-small" disabled={disabled} onClick={onRemove}>Remove</button>}
  </>;
}

export function verifyText(answer: JournalVerifyAnswer): string {
  if (answer.equal && answer.chain_ok) return `Safety copy matches the records: ${n(answer.folded_fields)} facts.`;
  const count = answer.mismatches?.length ?? 0;
  const first = (answer.mismatches ?? []).slice(0, 3).map((entry) => `${entry.kind} on item ${entry.item_id}`).join("; ");
  const chain = answer.chain_ok ? "" : "The safety copy's chain is broken. ";
  return `${chain}${count >= 20 ? "20 or more" : n(count)} differences${first ? `, first: ${first}` : ""}.`;
}
