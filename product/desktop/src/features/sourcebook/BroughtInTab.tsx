import { useCallback, useEffect, useId, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { open as openFolderPicker } from "@tauri-apps/plugin-dialog";
import type { GalleryState } from "./Gallery";
import { NoEventYetShelf } from "./NoEventYetShelf";
import { SB_IDS, groupDigits, idFor } from "./galleryModel";
import { RUN_POLL_MS, cancelRun, pollRun, runErrorCode, runErrorText, toSourcebookError } from "./sourcebookApi";
import { sortedSubjects, subjectLabel } from "./subjectCatalog";
import { awaitRun, dayText, previewAttachBatch, startAttachBatch, undoRun, type AttachPreview, type AttachResult } from "./calendarApi";
import {
  ACCOUNTS_HINT,
  BASIS_WORDS,
  accountsLinkedHint,
  FOLDER_HINT,
  LANE_WORDS,
  OUT_OF_REACH,
  accountsText,
  adoptProgressOf,
  batchCountsText,
  batchStateText,
  batchStopped,
  bringingText,
  broughtInText,
  bytesText,
  checkingText,
  copyTickText,
  diskOf,
  diskText,
  filesNoListText,
  minutesText,
  nothingNewText,
  otherDiskText,
  previewAdopt,
  previewReportOf,
  readAdoptBatches,
  readIsolatedHeadless,
  sampleLaneText,
  sampleRowText,
  startAdopt,
  startButtonText,
  startCount,
  unlistedTickText,
  type AdoptBatch,
  type AdoptLane,
  type AdoptProgress,
  type AdoptReport,
  type AdoptRunReport,
  type AdoptSample,
  type BridgeProbe,
  type DayBasis,
} from "./adoptApi";
import { readOutOfReach } from "./coloursApi";

/**
 * WP-0365 Brought in tab (VV-0365-POLICY-003 to 009, 014, 015, 019 to 025, 042; TD-039, TD-048): "Bring pictures in from an
 * old job…", then the folder field with Browse… and Check (a preview that writes nothing; "Checking 1,240 of 5,303
 * pictures…" with Stop), the report as a table and lines in one scroller with the Bring in bar under it (ticks only when
 * they apply, "Also add to the book of", "Bring in N pictures"), the progress line with Stop, and one batch line per old job
 * above its "No event yet" shelf. No modal and no boxed panels. The flow lives in this module, so switching tabs keeps a
 * running check, its report and a running bring-in.
 */
type Say = { message: string; code?: string };
export type AdoptFlow =
  | { step: "closed" }
  | { step: "folder"; refused: Say | null }
  | { step: "checking"; runId: string; progress: AdoptProgress | null; cancelling: boolean }
  | { step: "report"; runId: string; report: AdoptReport };
export type AdoptRun = {
  runId: string; batchId: string | null; label: string; state: "running" | "done" | "failed" | "cancelled" | "lost";
  progress: AdoptProgress | null; result: AdoptRunReport | null; error: Say | null; cancelling: boolean;
};
export type AdoptSession = {
  folder: string; flow: AdoptFlow; copy: boolean; unlisted: boolean; book: string; starting: boolean; startError: Say | null; run: AdoptRun | null;
  /** The folder each batch was brought in from in this session (Check again checks it at once). */
  paths: Record<string, string>;
  shelfBatch: string | null;
};
const INITIAL: AdoptSession = { folder: "", flow: { step: "closed" }, copy: false, unlisted: false, book: "", starting: false, startError: null, run: null, paths: {}, shelfBatch: null };
let session: AdoptSession = INITIAL;
let isolatedKnown: boolean | null = null;
const listeners = new Set<() => void>();
function setSession(update: (current: AdoptSession) => AdoptSession) {
  const next = update(session);
  if (next === session) return;
  session = next;
  for (const listener of [...listeners]) listener();
}
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
const snapshot = () => session;
/** Tests start each case from the closed flow (the module keeps the flow across tab switches in the app). */
export function resetAdoptSession() {
  isolatedKnown = null;
  setSession(() => INITIAL);
}

/** The start button's agent id exists only on an isolated --agent-headless profile (VV-0365-TD-048). */
function useIsolatedHeadless(probe: BridgeProbe | undefined): boolean {
  const [value, setValue] = useState(isolatedKnown === true);
  useEffect(() => {
    if (isolatedKnown !== null) { setValue(isolatedKnown); return; }
    let live = true;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let tries = 0;
    const ask = async () => {
      const answer = await readIsolatedHeadless(probe);
      if (!live) return;
      if (answer === null) {
        tries += 1;
        if (tries < 15) timer = setTimeout(() => void ask(), 2_000);
        return;
      }
      isolatedKnown = answer;
      setValue(answer);
    };
    void ask();
    return () => { live = false; if (timer) clearTimeout(timer); };
  }, [probe]);
  return value;
}

const handleText = (handle: string) => (handle.startsWith("@") ? handle : `@${handle}`);

export function BroughtInTab({ gallery: g, visible, headSlot, onShowGallery, renderViewer, pollMs = RUN_POLL_MS, batchesPollMs = 5_000, probe }: {
  gallery: GalleryState;
  visible: boolean;
  /** The page head's slot for "Bring pictures in from an old job…" once old jobs are listed. */
  headSlot: HTMLElement | null;
  onShowGallery: () => void;
  renderViewer: (gallery: GalleryState, scope: string) => ReactNode;
  pollMs?: number;
  batchesPollMs?: number;
  probe?: BridgeProbe;
}) {
  const s = useSyncExternalStore(subscribe, snapshot);
  const isolated = useIsolatedHeadless(probe);
  const [batches, setBatches] = useState<{ list: AdoptBatch[]; loaded: boolean; error: string | null }>({ list: [], loaded: false, error: null });
  const [accountsOpen, setAccountsOpen] = useState<string | null>(null);
  const [refreshKey, setRefreshKey] = useState(0);
  const [countsKey, setCountsKey] = useState(0);
  // WP-0362 (VV-0362-POLICY-036): the batch whose "Attach to events…" preview shows in place of its shelf.
  const [attachFor, setAttachFor] = useState<string | null>(null);
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);

  const refreshBatches = useCallback(async () => {
    try {
      const answer = await readAdoptBatches();
      if (!mounted.current) return;
      const list = [...(answer.batches ?? [])].sort((a, b) => (b.started_at_ms ?? 0) - (a.started_at_ms ?? 0));
      setBatches({ list, loaded: true, error: null });
      // After the window was reloaded, a bring-in that still runs is followed again.
      const live = list.find((batch) => batch.state === "running" && batch.run_id);
      if (live?.run_id) {
        const runId = live.run_id;
        setSession((current) => (current.run && (current.run.state === "running" || current.run.runId === runId) ? current
          : { ...current, run: { runId, batchId: live.batch_id, label: live.label, state: "running", progress: null, result: null, error: null, cancelling: false } }));
      }
    } catch (error) {
      if (mounted.current) setBatches((current) => ({ ...current, loaded: true, error: toSourcebookError(error).message }));
    }
  }, []);

  useEffect(() => {
    if (!visible) return;
    void refreshBatches();
    void g.subjects.refresh();
    void g.catalog.refresh();
  }, [visible]);

  // The check: its progress, then its report (run.status report {report}); a refusal or stop goes back to the folder.
  const checkingRun = s.flow.step === "checking" && s.flow.runId ? s.flow.runId : null;
  useEffect(() => {
    if (!checkingRun || !visible) return;
    const runId = checkingRun;
    const poll = pollRun<unknown>(runId, {
      onUpdate: (status) => {
        const progress = adoptProgressOf(status.progress);
        setSession((current) => {
          if (current.flow.step !== "checking" || current.flow.runId !== runId) return current;
          if (status.state === "running") return { ...current, flow: { ...current.flow, progress: progress ?? current.flow.progress } };
          if (status.state === "done") {
            const report = previewReportOf(status.report);
            return report ? { ...current, flow: { step: "report", runId, report } } : { ...current, flow: { step: "folder", refused: { message: "The check ended without a report; check again." } } };
          }
          if (status.state === "cancelled") return { ...current, flow: { step: "folder", refused: null } };
          return { ...current, flow: { step: "folder", refused: { message: runErrorText(status.error, "The check did not finish; check again."), code: runErrorCode(status.error) } } };
        });
      },
      onError: (error) => setSession((current) => (current.flow.step === "checking" && current.flow.runId === runId
        ? { ...current, flow: { step: "folder", refused: { message: `Could not read the check: ${error.message}`, code: error.code } } } : current)),
    }, { intervalMs: pollMs, view: "brought_in" });
    return () => poll.stop();
  }, [checkingRun, visible]);

  // The bring-in: progress until it ends; then the batch lines and the shelf are read again.
  const runId = s.run?.state === "running" ? s.run.runId : null;
  useEffect(() => {
    if (!runId || !visible) return;
    const poll = pollRun<AdoptRunReport>(runId, {
      onUpdate: (status) => {
        const progress = adoptProgressOf(status.progress);
        if (status.state === "running") {
          setSession((current) => (current.run?.runId === runId ? { ...current, run: { ...current.run, progress: progress ?? current.run.progress } } : current));
          return;
        }
        const state = status.state === "done" ? "done" : status.state === "cancelled" ? "cancelled" : "failed";
        setSession((current) => (current.run?.runId === runId ? {
          ...current,
          run: {
            ...current.run, state, progress: progress ?? current.run.progress, result: status.report ?? null, cancelling: false,
            error: state === "failed" ? { message: runErrorText(status.error, "The bring-in did not finish."), code: runErrorCode(status.error) } : null,
          },
        } : current));
        void refreshBatches();
        setRefreshKey((value) => value + 1);
      },
      onError: (error) => {
        setSession((current) => (current.run?.runId === runId ? { ...current, run: { ...current.run, state: "lost", error: { message: `Could not read the bring-in: ${error.message}`, code: error.code } } } : current));
        void refreshBatches();
      },
    }, { intervalMs: pollMs, view: "brought_in" });
    const counts = setInterval(() => { void refreshBatches(); setCountsKey((value) => value + 1); }, batchesPollMs);
    return () => { poll.stop(); clearInterval(counts); };
  }, [runId, visible]);

  const openFlow = () => setSession((current) => ({ ...current, flow: { step: "folder", refused: null }, startError: null }));
  const closeFlow = () => setSession((current) => ({ ...current, flow: { step: "closed" }, startError: null }));

  async function check(folderOverride?: string) {
    const folder = (folderOverride ?? snapshot().folder).trim();
    if (!folder) return;
    setSession((current) => ({ ...current, folder, copy: false, unlisted: false, book: "", startError: null, flow: { step: "checking", runId: "", progress: null, cancelling: false } }));
    try {
      const { run_id: started } = await previewAdopt(folder);
      setSession((current) => (current.flow.step === "checking" && current.flow.runId === "" ? { ...current, flow: { ...current.flow, runId: started } } : current));
    } catch (error) {
      const failure = toSourcebookError(error);
      setSession((current) => ({ ...current, flow: { step: "folder", refused: { message: failure.message, code: failure.code } } }));
    }
  }

  async function stopCheck() {
    const flow = snapshot().flow;
    if (flow.step !== "checking" || !flow.runId || flow.cancelling) return;
    setSession((current) => (current.flow.step === "checking" ? { ...current, flow: { ...current.flow, cancelling: true } } : current));
    try {
      await cancelRun(flow.runId, "brought_in");
    } catch (error) {
      const failure = toSourcebookError(error);
      setSession((current) => ({ ...current, flow: { step: "folder", refused: { message: failure.message, code: failure.code } } }));
    }
  }

  /** The operator's press is the approval of this exact report (VV-0365-POLICY-007). */
  async function bringIn() {
    const current = snapshot();
    if (current.flow.step !== "report" || current.starting) return;
    const { report, runId: previewRunId } = current.flow;
    setSession((now) => ({ ...now, starting: true, startError: null }));
    try {
      const started = await startAdopt({
        preview_run_id: previewRunId,
        report_hash: report.report_hash,
        copy_allowed: !report.same_disk && current.copy,
        include_unlisted: current.unlisted && report.pictures.not_listed > 0,
        book_subject_id: current.book || null,
      });
      setSession((now) => ({
        ...now, starting: false, flow: { step: "closed" }, shelfBatch: started.batch_id, paths: { ...now.paths, [started.batch_id]: now.folder },
        run: { runId: started.run_id, batchId: started.batch_id, label: report.job.label, state: "running", progress: null, result: null, error: null, cancelling: false },
      }));
      void refreshBatches();
    } catch (error) {
      const failure = toSourcebookError(error);
      setSession((now) => ({ ...now, starting: false, startError: { message: failure.message, code: failure.code } }));
    }
  }

  async function stopRun() {
    const run = snapshot().run;
    if (!run || run.state !== "running" || run.cancelling) return;
    setSession((current) => (current.run?.runId === run.runId ? { ...current, run: { ...current.run, cancelling: true } } : current));
    try {
      await cancelRun(run.runId, "brought_in");
    } catch (error) {
      const failure = toSourcebookError(error);
      setSession((current) => (current.run?.runId === run.runId ? { ...current, run: { ...current.run, cancelling: false, error: { message: failure.message, code: failure.code } } } : current));
    }
  }

  /**
   * Check again (the batch line only, VV-0365-POLICY-042 b): the folder of this session, else the batch's root_display (also after
   * a restart; decision mt05-points 3), checked at once; the folder field only when neither is known.
   */
  function checkAgain(batch: AdoptBatch) {
    const path = snapshot().paths[batch.batch_id] || (batch.root_display ?? "").trim();
    if (path) { void check(path); return; }
    openFlow();
  }

  async function browse() {
    try {
      const selected = await openFolderPicker({ directory: true, multiple: false, title: "Choose the old job’s task folder" });
      if (typeof selected === "string" && selected) setSession((current) => ({ ...current, folder: selected }));
    } catch {
      // The picker was closed or is not available; the field keeps its text.
    }
  }

  const flowOpen = s.flow.step !== "closed";
  const runLive = s.run?.state === "running";
  const shelfBatch = batches.list.find((batch) => batch.batch_id === s.shelfBatch) ?? batches.list[0] ?? null;
  const openButton = <button type="button" data-agent-action-id={SB_IDS.adoptOpen} data-agent-effect-class="read_only" onClick={openFlow}>Bring pictures in from an old job…</button>;
  const showHeadOpen = !flowOpen && !runLive && batches.loaded && batches.list.length > 0;

  return <div className="sb-brought" data-testid="sb-brought-in" data-flow={s.flow.step}>
    {headSlot && showHeadOpen ? createPortal(openButton, headSlot) : null}
    {flowOpen
      ? <AdoptFlowView session={s} gallery={g} isolated={isolated} onCheck={() => void check()} onStop={() => void stopCheck()} onCancel={closeFlow} onBrowse={() => void browse()} onBringIn={() => void bringIn()} />
      : <>
        {!batches.loaded ? <p className="sb-notice" role="status">Loading…</p> : null}
        {batches.loaded && !batches.list.length && !runLive ? <div className="sb-strip" data-testid="sb-adopt-empty">{openButton}</div> : null}
        {batches.error ? <p className="sb-notice" role="alert">Could not read the old jobs brought in: {batches.error}</p> : null}
        <AdoptRunLine run={s.run} onStop={() => void stopRun()} />
        {batches.list.map((batch) => {
          const live = batch.state === "running" && !batchStopped(batch);
          const stopped = batchStopped(batch);
          const tone = live ? "sb-state-warn" : stopped ? "sb-state-grey" : "sb-state-ok";
          return <div key={batch.batch_id} className="sb-adopt-batchrow">
            <div className="sb-bline" role="group" aria-label={`Old job ${batch.label}`} data-testid={`sb-adopt-batch-${batch.batch_id}`}>
              <button type="button" className="sb-rowbtn sb-blabel" title={batch.label} aria-pressed={shelfBatch?.batch_id === batch.batch_id} data-agent-action-id={idFor(SB_IDS.adoptBatch, batch.batch_id)} data-agent-effect-class="read_only"
                onClick={() => setSession((current) => ({ ...current, shelfBatch: batch.batch_id }))}>{batch.label}</button>
              <span className={`sb-state ${tone}`} data-testid="sb-adopt-batch-state">{batchStateText(batch)}</span>
              <span className="sb-bcounts">{batchCountsText(batch)}</span>
              {batch.accounts.length ? <details className="sb-acc" open={accountsOpen === batch.batch_id}>
                <summary data-agent-action-id={SB_IDS.adoptAccounts} data-agent-effect-class="read_only" aria-expanded={accountsOpen === batch.batch_id}
                  onClick={(event) => { event.preventDefault(); setAccountsOpen((current) => (current === batch.batch_id ? null : batch.batch_id)); }}>
                  {accountsText(batch.accounts.length)} <span className="sb-oor">{OUT_OF_REACH}</span>
                </summary>
              </details> : null}
              {!live && !runLive && batch.state === "done" && shelfBatch?.batch_id === batch.batch_id ? <button type="button" className="sb-btn-small" aria-expanded={attachFor === batch.batch_id} data-agent-action-id={SB_IDS.adoptAttachEvents} data-agent-effect-class="read_only"
                onClick={() => setAttachFor((current) => (current === batch.batch_id ? null : batch.batch_id))}>Attach to events…</button> : null}
              {!live && !runLive ? <button type="button" className="sb-btn-small" data-agent-action-id={idFor(SB_IDS.adoptBatchCheck, batch.batch_id)} data-agent-effect-class="read_only" onClick={() => checkAgain(batch)}>
                {stopped ? "Check again and continue" : "Check again"}
              </button> : null}
            </div>
            {accountsOpen === batch.batch_id ? <div className="sb-accwrap" data-testid="sb-adopt-accounts-list">
              <AccountsHint />
              <ul className="sb-accs" aria-label="Accounts named in the old job">
                {batch.accounts.map((account) => <li key={account.handle}><span className="sb-acch">{handleText(account.handle)}</span><span className="sb-muted">{account.kind}</span><span className="sb-state sb-state-grey">Out of reach</span></li>)}
              </ul>
            </div> : null}
          </div>;
        })}
        {shelfBatch && attachFor === shelfBatch.batch_id ? <AttachToEvents gallery={g} batch={shelfBatch} onClose={() => { setAttachFor(null); setRefreshKey((value) => value + 1); }} /> : null}
        {shelfBatch && attachFor !== shelfBatch.batch_id ? <NoEventYetShelf
          key={shelfBatch.batch_id}
          gallery={g}
          batch={shelfBatch}
          running={Boolean(runLive && s.run?.batchId === shelfBatch.batch_id) || (shelfBatch.state === "running" && !batchStopped(shelfBatch))}
          visible={visible}
          refreshKey={refreshKey}
          countsKey={countsKey}
          onShowGallery={onShowGallery}
          renderViewer={renderViewer}
        /> : null}
      </>}
  </div>;
}

/**
 * WP-0362 attach from batch (VV-0362-POLICY-036, TD-035; decision attach-from-batch; mock-up state attach-preview): what
 * sourcebook.calendar.attach_batch.preview counts by the date from the old list (only confirmed events, no two-day window), then
 * "Attach N pictures by date" (a run with Undo) for the subject chosen (the batch's book subject when active, else the only
 * subject, else picked). Repeatable: a rerun adds
 * only days of events confirmed since.
 */
/**
 * WP-0363 (decision out-of-reach; VV-0363-POLICY-015): the accounts list reads sourcebook.depth.out_of_reach once when it opens;
 * with linked_total above 0 the linked sentence replaces the hint, else (and when the read fails) ACCOUNTS_HINT stays word for word.
 */
function AccountsHint() {
  const [linked, setLinked] = useState(0);
  useEffect(() => {
    let live = true;
    readOutOfReach(null, null, "brought_in").then((answer) => { if (live) setLinked(answer.linked_total); }).catch(() => undefined);
    return () => { live = false; };
  }, []);
  return linked > 0 ? <p className="sb-acchint" data-testid="sb-acchint-linked">{accountsLinkedHint(linked)}</p> : <p className="sb-acchint">{ACCOUNTS_HINT}</p>;
}

export function attachDefaultSubject(batch: Pick<AdoptBatch, "book_subject_id">, subjects: readonly { subject_id: string }[]): string {
  if (batch.book_subject_id && subjects.some((entry) => entry.subject_id === batch.book_subject_id)) return batch.book_subject_id;
  return subjects.length === 1 ? subjects[0].subject_id : "";
}

function AttachToEvents({ gallery: g, batch, onClose }: { gallery: GalleryState; batch: AdoptBatch; onClose: () => void }) {
  const subjects = sortedSubjects(g.subjectsState);
  // The batch's book subject when it is active, else the only subject, else asked (decision attach-from-batch; D4). Follows the
  // catalog until the operator picks.
  const [picked, setSubject] = useState<string | null>(null);
  const subject = picked ?? attachDefaultSubject(batch, subjects);
  const [preview, setPreview] = useState<{ key: string; value: AttachPreview | null; error: string | null }>({ key: "", value: null, error: null });
  const [daysOpen, setDaysOpen] = useState(false);
  const [running, setRunning] = useState(false);
  const [result, setResult] = useState<{ text: string; ok: boolean; runId: string | null } | null>(null);
  const [tick, setTick] = useState(0);
  const selectId = useId();
  const key = `${batch.batch_id}|${subject}|${tick}`;
  useEffect(() => {
    if (!subject) return;
    let live = true;
    previewAttachBatch(batch.batch_id, subject)
      .then((value) => { if (live) setPreview({ key, value, error: null }); })
      .catch((error) => { if (live) setPreview({ key, value: null, error: toSourcebookError(error).message }); });
    return () => { live = false; };
  }, [key]);
  const value = preview.key === key ? preview.value : null;
  async function start() {
    if (!value || !subject) return;
    setRunning(true);
    try {
      const { run_id: runId } = await startAttachBatch(batch.batch_id, subject, value.preview_hash);
      const done = await awaitRun<AttachResult>(runId, undefined, RUN_POLL_MS, "brought_in");
      setResult({ ok: true, runId, text: `Saved: ${groupDigits(done.report?.placed ?? 0)} pictures placed by date on their events; they stay By date until you say yes.` });
      setTick((now) => now + 1);
    } catch (error) {
      setResult({ ok: false, runId: null, text: toSourcebookError(error).message });
    } finally {
      setRunning(false);
    }
  }
  async function undo(runId: string) {
    setResult(null);
    try {
      await undoRun(runId, "brought_in");
      setResult({ ok: true, runId: null, text: "Undone." });
      setTick((now) => now + 1);
    } catch (error) {
      setResult({ ok: false, runId: null, text: toSourcebookError(error).message });
    }
  }
  const unconfirmed = value?.days_unconfirmed_only ?? [];
  return <>
    <div className="sb-shelfhead" data-testid="sb-adopt-attach">
      <span className="sb-shelftitle">Attach to events</span>
      <span className="sb-muted">by the date from the old list; only confirmed events</span>
    </div>
    <div className="sb-report" role="region" aria-label="Attach to events" data-agent-scroll-region="true" data-testid="sb-adopt-attach-report">
      {!subject ? <p className="sb-notice">Choose whose events below.</p> : null}
      {preview.key === key && preview.error ? <p className="sb-say sb-say-stop" role="alert">{preview.error}</p> : null}
      {subject && !value && !preview.error ? <p className="sb-notice" role="status">Counting…</p> : null}
      {value ? <>
        <div className="sb-rl"><span className="sb-rl-k">Days with one confirmed event</span><strong>{groupDigits(value.days_one_event)} days</strong><span className="sb-sep">·</span><strong>{groupDigits(value.pictures_to_place)} pictures to place by date</strong></div>
        {unconfirmed.length ? <details className="sb-prob" open={daysOpen}>
          <summary data-agent-action-id={SB_IDS.adoptAttachDays} data-agent-effect-class="read_only" aria-expanded={daysOpen} onClick={(event) => { event.preventDefault(); setDaysOpen(!daysOpen); }}>
            <span className="sb-rl-k">Only an unconfirmed event</span><span>{groupDigits(unconfirmed.length)} days, {groupDigits(unconfirmed.reduce((sum, day) => sum + day.pictures, 0))} pictures: confirm the event first</span><span className="sb-show">Show days</span>
          </summary>
          {daysOpen ? <ul className="sb-snames">{unconfirmed.map((day) => <li key={`${day.day}.${day.event_id}`}>{dayText(day.day)} · {day.name} · {groupDigits(day.pictures)} pictures</li>)}</ul> : null}
        </details> : <div className="sb-rl"><span className="sb-rl-k">Only an unconfirmed event</span>0 days</div>}
        <div className="sb-rl"><span className="sb-rl-k">Days with no event</span>{groupDigits(value.days_no_event)} days<span className="sb-sep"> · </span>{groupDigits(value.pictures_no_event)} pictures</div>
        <div className="sb-rl"><span className="sb-rl-k">No date from the old list</span>{groupDigits(value.pictures_no_day)} pictures</div>
        <div className="sb-rl"><span className="sb-rl-k">Already placed</span>{groupDigits(value.already_placed)}</div>
        <div className="sb-rl"><span className="sb-rl-k">Not counted</span>{groupDigits(batch.counts.rejects_hidden)} of your rejects (hidden)</div>
      </> : null}
    </div>
    <div className="sb-approve" role="group" aria-label="Attach to events" data-testid="sb-adopt-attach-approve">
      <label htmlFor={selectId}>Events of</label>
      <select id={selectId} value={subject} disabled={running} data-agent-action-id={SB_IDS.adoptAttachSubject} data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => setSubject(event.currentTarget.value)}>
        <option value="">Choose a subject</option>
        {subjects.map((entry) => <option key={entry.subject_id} value={entry.subject_id}>{subjectLabel(g.subjectsState, entry)}</option>)}
      </select>
      <button type="button" className="btn-primary" disabled={running || !value || value.pictures_to_place <= 0} data-agent-action-id={SB_IDS.adoptAttachStart} data-agent-effect-class="reversible_state_change" onClick={() => void start()}>
        {running ? "Attaching…" : `Attach ${groupDigits(value?.pictures_to_place ?? 0)} pictures by date`}</button>
      <button type="button" data-agent-action-id={SB_IDS.adoptAttachCancel} data-agent-effect-class="read_only" onClick={onClose}>{result?.ok ? "Close" : "Cancel"}</button>
      {result ? <span className={result.ok ? "sb-say sb-say-ok" : "sb-say sb-say-stop"} role={result.ok ? "status" : "alert"} data-testid="sb-adopt-attach-result">{result.text}
        {result.runId ? <> <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.statusUndo} data-agent-effect-class="reversible_state_change" onClick={() => void undo(result.runId!)}>Undo</button></> : null}</span>
        : <span className="sb-approve-counts">marked By date until you say yes · Undo</span>}
    </div>
  </>;
}

/** The running line, or the result of the last bring-in (VV-0365-POLICY-020, 022; Check again sits on the batch line). */
function AdoptRunLine({ run, onStop }: { run: AdoptRun | null; onStop: () => void }) {
  const [open, setOpen] = useState(false);
  if (!run) return null;
  if (run.state === "running") {
    return <div className="sb-runline" role="status" data-testid="sb-adopt-progress">
      <span className="sb-spin" aria-hidden="true" />
      <span>{bringingText(run.progress)}</span>
      <button type="button" className="sb-btn-small" disabled={run.cancelling} data-agent-action-id={SB_IDS.adoptStop} data-agent-effect-class="read_only" onClick={onStop}>{run.cancelling ? "Stopping…" : "Stop"}</button>
      {run.error ? <span className="sb-say sb-say-stop" data-error-code={run.error.code}>{run.error.message}</span> : null}
    </div>;
  }
  if (run.state === "failed") {
    return <div className="sb-runline" role="alert" data-testid="sb-adopt-done" data-error-code={run.error?.code}><span className="sb-say sb-say-stop">{run.error?.message ?? "The bring-in did not finish."}</span></div>;
  }
  if (run.state === "lost") return null;
  const failures = run.result?.failed ?? [];
  const failedTotal = Math.max(run.result?.failed_total ?? 0, failures.length);
  return <div className="sb-runline" role="status" data-testid="sb-adopt-done">
    <span className="sb-say sb-say-ok">{run.state === "cancelled" ? "Stopped. " : ""}{broughtInText(run.result)} <span className="sb-batchname" title={run.label}>{run.label}</span></span>
    {failedTotal ? <details className="sb-prob sb-inline-prob" open={open}>
      <summary data-agent-action-id={idFor(SB_IDS.adoptShowNames, "failed")} data-agent-effect-class="read_only" aria-expanded={open} onClick={(event) => { event.preventDefault(); setOpen(!open); }}>
        <span>{groupDigits(failedTotal)} failed</span>{failures.length ? <span className="sb-show">Show names</span> : null}
      </summary>
      {open ? <ul className="sb-snames">{failures.map((failure, index) => <li key={`${index}-${failure.name}`}>{failure.name} <span className="sb-ln">{failure.reason}</span></li>)}</ul> : null}
    </details> : null}
  </div>;
}

function AdoptFlowView({ session: s, gallery: g, isolated, onCheck, onStop, onCancel, onBrowse, onBringIn }: {
  session: AdoptSession; gallery: GalleryState; isolated: boolean; onCheck: () => void; onStop: () => void; onCancel: () => void; onBrowse: () => void; onBringIn: () => void;
}) {
  const inputId = useId();
  const flow = s.flow;
  const checking = flow.step === "checking";
  return <>
    <div className="sb-strip sb-folder">
      <label htmlFor={inputId}>Old job folder</label>
      <input id={inputId} type="text" value={s.folder} spellCheck={false} disabled={checking} data-agent-action-id={SB_IDS.adoptFolder} data-agent-effect-class="read_only" data-agent-input-kind="text"
        onChange={(event) => { const value = event.currentTarget.value; setSession((current) => ({ ...current, folder: value })); }}
        onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); onCheck(); } }} />
      {/* Decision mt05-points (4): Browse… opens the native folder picker, so like the WP-0364 pickers it carries no agent id; agents set sb-adopt-folder. */}
      <button type="button" disabled={checking} onClick={onBrowse}>Browse…</button>
      <button type="button" className="btn-primary" disabled={checking || !s.folder.trim()} data-agent-action-id={SB_IDS.adoptCheck} data-agent-effect-class="read_only" onClick={onCheck}>Check</button>
      {!checking ? <button type="button" data-agent-action-id={SB_IDS.adoptCancel} data-agent-effect-class="read_only" onClick={onCancel}>Cancel</button> : null}
    </div>
    {flow.step === "folder" ? <>
      {flow.refused ? <p className="sb-say sb-say-stop" role="alert" data-testid="sb-adopt-refused" data-error-code={flow.refused.code}>{flow.refused.message}</p> : null}
      <p className="sb-flowhint">{FOLDER_HINT}</p>
    </> : null}
    {flow.step === "checking" ? <div className="sb-runline" role="status" data-testid="sb-adopt-checking">
      <span className="sb-spin" aria-hidden="true" />
      <span>{checkingText(flow.progress)}</span>
      <button type="button" className="sb-btn-small" disabled={!flow.runId || flow.cancelling} data-agent-action-id={SB_IDS.adoptStop} data-agent-effect-class="read_only" onClick={onStop}>{flow.cancelling ? "Stopping…" : "Stop"}</button>
    </div> : null}
    {flow.step === "report" ? <>
      <AdoptReportView report={flow.report} unlisted={s.unlisted} />
      <AdoptApproveBar session={s} report={flow.report} gallery={g} isolated={isolated} onBringIn={onBringIn} />
    </> : null}
  </>;
}

const sum = (values: number[]) => values.reduce((total, value) => total + (Number(value) || 0), 0);

/** "media items 5,302 rows, 0 unreadable", with the line numbers when the answer gives them. */
export function listText(word: string, stats: { rows: number; unreadable_lines: number | number[] }): string {
  const lines = Array.isArray(stats.unreadable_lines) ? stats.unreadable_lines : null;
  const unreadable = lines ? lines.length : Number(stats.unreadable_lines) || 0;
  const where = lines && lines.length ? ` (line${lines.length === 1 ? "" : "s"} ${lines.slice(0, 5).map((line) => groupDigits(line)).join(", ")}${lines.length > 5 ? ", …" : ""})` : "";
  return `${word} ${groupDigits(stats.rows)} rows, ${groupDigits(unreadable)} unreadable${where}`;
}

/** The report's Pictures line, in the order of VV-0365-POLICY-006. */
export function picturesLine(report: AdoptReport): string[] {
  const p = report.pictures;
  const parts = [
    `${groupDigits(p.total)} in total`, `${groupDigits(p.distinct)} distinct`, `${groupDigits(p.listed_equal)} listed with the same scrape id`,
    `${groupDigits(p.known)} already in VoxVulgi`, `${groupDigits(p.removed_before)} removed earlier, not brought back`, `${groupDigits(p.in_store)} already in the store`,
    `${groupDigits(p.to_register)} to register`, `${groupDigits(p.rejects_hidden)} your rejects arrive hidden`, `${groupDigits(p.small)} small`,
  ];
  if (report.changed_since_brought_in > 0) parts.push(`${groupDigits(report.changed_since_brought_in)} changed since brought in`);
  return parts;
}

/**
 * The counts beside the button (decision approval; decision mt05-points 3, as the mock-up): what this run brings in by folder,
 * "4,104 kept · 543 your rejects arrive hidden · 654 small · hard links on D:". Check asks without the tick, so with the tick
 * the files no list names are added by their own folder from the samples when the samples name them all, else counted apart.
 */
export function approveCountsText(report: AdoptReport, unlisted: boolean): string {
  const p = report.pictures;
  const disk = diskText(report.data_folder_disk);
  if (startCount(report, unlisted) === 0) return `0 to register · ${groupDigits(p.known)} already in VoxVulgi · a second bring-in adds nothing`;
  const by = { kept: report.to_register_by_lane?.kept ?? 0, rejects: report.to_register_by_lane?.rejects ?? 0, small: report.to_register_by_lane?.small ?? 0 };
  const apart: string[] = [];
  if (unlisted && p.not_listed > 0) {
    const lanes = (report.samples?.not_listed ?? []).map((sample) => sample.lane);
    if (lanes.length === p.not_listed && lanes.every((lane) => lane === "kept" || lane === "rejects" || lane === "small")) for (const lane of lanes) by[lane as AdoptLane] += 1;
    else apart.push(filesNoListText(p.not_listed));
  }
  const parts = [`${groupDigits(by.kept)} kept`, `${groupDigits(by.rejects)} your rejects arrive hidden`, `${groupDigits(by.small)} small`, ...apart];
  parts.push(report.same_disk ? `hard links on ${disk}` : `copied onto ${disk}`);
  return parts.join(" · ");
}

function Problem({ list, label, count, names }: { list: string; label: string; count: string; names: ReactNode[] }) {
  const [open, setOpen] = useState(false);
  if (!names.length) return <div className="sb-rl" data-testid={`sb-adopt-problem-${list}`}><span className="sb-rl-k">{label}</span><span className="sb-num">{count}</span></div>;
  return <details className="sb-prob" open={open} data-testid={`sb-adopt-problem-${list}`}>
    <summary data-agent-action-id={idFor(SB_IDS.adoptShowNames, list)} data-agent-effect-class="read_only" aria-expanded={open} onClick={(event) => { event.preventDefault(); setOpen(!open); }}>
      <span className="sb-rl-k">{label}</span><span className="sb-num">{count}</span><span className="sb-show">Show names</span>
    </summary>
    {open ? <ul className="sb-snames">{names.map((name, index) => <li key={index}>{name}</li>)}</ul> : null}
  </details>;
}

/** A sample line: the name, then "media items line 412" when a list row names it, else its folder "(kept)" (decision mt05-points 3). */
function sampleLine(sample: AdoptSample): ReactNode {
  const row = sampleRowText(sample);
  if (row) return <>{sample.name} <span className="sb-ln">{row}</span></>;
  const lane = sampleLaneText(sample.lane);
  return lane ? <>{sample.name} <span className="sb-ln">{lane}</span></> : sample.name;
}

export function AdoptReportView({ report, unlisted }: { report: AdoptReport; unlisted: boolean }) {
  const p = report.pictures;
  const job = report.job;
  const dataDisk = diskText(report.data_folder_disk);
  const jobDisk = diskOf(job.folder_read);
  const folders = report.folders ?? [];
  const missing = report.listed_missing;
  const samples = report.samples;
  const accounts = report.accounts?.length || report.lists.roster?.accounts || 0;
  const dates = report.dates;
  return <div className="sb-report" role="region" aria-label="Report" data-agent-scroll-region="true" data-testid="sb-adopt-report">
    {startCount(report, unlisted) === 0 && p.known > 0 ? <div className="sb-rl"><span className="sb-say sb-say-ok" data-testid="sb-adopt-nothing-new">{nothingNewText(p.known)}</span></div> : null}
    <div className="sb-rjob" title={job.folder_read}>
      <strong>{job.label}</strong>
      <span className="sb-muted"> {job.format} · read <span className="sb-pathv">{job.folder_read}</span>{job.task_id && job.task_id.toLowerCase() !== job.label.toLowerCase() ? ` · task ${job.task_id}` : ""}</span>
    </div>
    <div className="sb-rl" data-testid="sb-adopt-pictures"><span className="sb-rl-k">Pictures</span>
      {picturesLine(report).map((part, index) => <span key={index} className={part.endsWith("to register") ? "sb-strong" : undefined}>{index ? <span className="sb-sep">· </span> : null}{part}</span>)}
    </div>
    <div className="sb-rl" data-testid="sb-adopt-disk"><span className="sb-rl-k">Disk</span>
      {report.same_disk
        ? <span><span className="sb-ok">One disk</span> ({dataDisk}): pictures come in as hard links and use no extra space.</span>
        : <span><span className="sb-warn">Not on one disk</span>: the job is on {jobDisk}, the Sourcebook data folder on {dataDisk}.</span>}
    </div>
    <table className="sb-reptable" data-testid="sb-adopt-folders">
      <thead><tr><th>Folder</th><th className="sb-num">Files</th><th className="sb-num">Pictures</th><th className="sb-num">Bytes</th><th className="sb-num">Not pictures</th><th className="sb-num">Subfolders not read</th></tr></thead>
      <tbody>
        {folders.map((folder) => <tr key={folder.lane}>
          <td>{LANE_WORDS[folder.lane] ?? folder.lane}<span className="sb-fpath">{folder.folder}</span></td>
          <td className="sb-num">{groupDigits(folder.files)}</td><td className="sb-num">{groupDigits(folder.pictures)}</td><td className="sb-num">{bytesText(folder.bytes)}</td>
          <td className="sb-num">{groupDigits(folder.not_pictures)}</td><td className="sb-num">{groupDigits(folder.subfolders_not_read)}</td>
        </tr>)}
        <tr className="sb-total">
          <td>Total</td><td className="sb-num">{groupDigits(sum(folders.map((f) => f.files)))}</td><td className="sb-num">{groupDigits(sum(folders.map((f) => f.pictures)))}</td>
          <td className="sb-num">{bytesText(sum(folders.map((f) => f.bytes)))}</td><td className="sb-num">{groupDigits(sum(folders.map((f) => f.not_pictures)))}</td>
          <td className="sb-num">{groupDigits(sum(folders.map((f) => f.subfolders_not_read)))}</td>
        </tr>
      </tbody>
    </table>
    <div className="sb-rl" data-testid="sb-adopt-lists"><span className="sb-rl-k">Lists</span>
      {[listText("media items", report.lists.media_items), report.lists.sub1080 ? listText("small pictures", report.lists.sub1080) : "", report.lists.roster ? `roster ${groupDigits(report.lists.roster.accounts)} accounts` : ""]
        .filter(Boolean).map((part, index) => <span key={index}>{index ? <span className="sb-sep">· </span> : null}{part}</span>)}
    </div>
    <Problem list="listed_other_hash" label="Listed with another hash" count={groupDigits(p.listed_other_hash)} names={(samples?.listed_other_hash ?? []).map(sampleLine)} />
    <Problem list="not_listed" label="Not in any list" count={groupDigits(p.not_listed)} names={(samples?.not_listed ?? []).map(sampleLine)} />
    <Problem list="listed_missing" label="Listed, file missing" count={`kept ${groupDigits(missing.kept)} · your rejects ${groupDigits(missing.rejects)} · small ${groupDigits(missing.small)}`}
      names={(samples?.listed_missing ?? []).map(sampleLine)} />
    <Problem list="not_pictures" label="Not pictures" count={groupDigits(sum(folders.map((f) => f.not_pictures)))} names={(samples?.not_pictures ?? []).map(sampleLine)} />
    <div className="sb-rl"><span className="sb-rl-k">Same picture twice</span>{groupDigits(p.same_picture_twice)} (a picture in two folders becomes one item; your rejects wins Hidden)</div>
    <div className="sb-rl" data-testid="sb-adopt-dates"><span className="sb-rl-k">Date from the old list</span>
      {(Object.keys(BASIS_WORDS) as DayBasis[]).map((basis) => <span key={basis}>{BASIS_WORDS[basis]} {groupDigits(dates[basis])}<span className="sb-sep"> · </span></span>)}
      <span>no date {groupDigits(dates.undated)}</span>
    </div>
    <div className="sb-rl"><span className="sb-rl-k">Bytes</span>
      {report.same_disk
        ? `${bytesText(report.bytes.total)} in total · to link ${bytesText(report.bytes.to_link)}, to copy ${bytesText(report.bytes.to_copy)}`
        : `${bytesText(report.bytes.total)} in total · to copy ${bytesText(report.bytes.to_copy)}`}
    </div>
    <div className="sb-rl"><span className="sb-rl-k">Estimate</span>about {minutesText(report.estimate_ms)} ({groupDigits(p.to_register)} × 1.2 s, an estimate)</div>
    {report.library_pictures_without_scrape_id > 0 ? <div className="sb-rl" data-testid="sb-adopt-scrape-hint"><span className="sb-rl-k">Library pictures without a scrape id</span>{groupDigits(report.library_pictures_without_scrape_id)}
      <span className="sb-muted">first give them their scrape id with Run now on the Upkeep line in Options &gt; Diagnostics &gt; Sourcebook safety copy, so pictures you already have are found</span></div> : null}
    {accounts ? <div className="sb-rl"><span className="sb-rl-k">Accounts named in the old job</span>{groupDigits(accounts)} {OUT_OF_REACH}</div> : null}
  </div>;
}

function AdoptApproveBar({ session: s, report, gallery: g, isolated, onBringIn }: { session: AdoptSession; report: AdoptReport; gallery: GalleryState; isolated: boolean; onBringIn: () => void }) {
  const bookId = useId();
  const dataDisk = diskText(report.data_folder_disk);
  const jobDisk = diskOf(report.job.folder_read);
  const count = startCount(report, s.unlisted);
  // VV-0365-POLICY-042 (a, h): nothing new disables the button; another disk keeps it disabled until Copy instead is ticked.
  const disabled = s.starting || count === 0 || (!report.same_disk && !s.copy);
  // VV-0365-TD-048: an agent action id only on an isolated --agent-headless profile; the installed app's start stays the operator's.
  const startAgent = isolated ? { "data-agent-action-id": SB_IDS.adoptStart, "data-agent-effect-class": "reversible_state_change" } : {};
  const subjects = sortedSubjects(g.subjectsState);
  return <div className="sb-approve" role="group" aria-label="Bring in" data-testid="sb-adopt-approve">
    {!report.same_disk ? <div className="sb-warnline" role="status" data-testid="sb-adopt-other-disk">
      <span>{otherDiskText(jobDisk, dataDisk)}</span>
      <label className="sb-switch">
        <input type="checkbox" checked={s.copy} data-agent-action-id={SB_IDS.adoptCopy} data-agent-effect-class="read_only" onChange={(event) => { const value = event.currentTarget.checked; setSession((current) => ({ ...current, copy: value })); }} />
        <span>{copyTickText(report.bytes.to_copy || report.bytes.total, dataDisk)}</span>
      </label>
    </div> : null}
    {report.pictures.not_listed > 0 ? <label className="sb-switch">
      <input type="checkbox" checked={s.unlisted} data-agent-action-id={SB_IDS.adoptUnlisted} data-agent-effect-class="read_only" onChange={(event) => { const value = event.currentTarget.checked; setSession((current) => ({ ...current, unlisted: value })); }} />
      <span>{unlistedTickText(report.pictures.not_listed)}</span>
    </label> : null}
    <span className="sb-anchor sb-bookbox">
      <label htmlFor={bookId}>Also add to the book of</label>
      <select id={bookId} value={s.book} data-agent-action-id={SB_IDS.adoptBook} data-agent-effect-class="read_only" data-agent-input-kind="select" onChange={(event) => { const value = event.currentTarget.value; setSession((current) => ({ ...current, book: value })); }}>
        <option value="">No book</option>
        {subjects.map((entry) => <option key={entry.subject_id} value={entry.subject_id}>{subjectLabel(g.subjectsState, entry)}</option>)}
      </select>
    </span>
    <button type="button" className="btn-primary" disabled={disabled} data-testid="sb-adopt-start" {...startAgent} onClick={onBringIn}>{s.starting ? "Starting…" : startButtonText(count)}</button>
    <span className="sb-approve-counts" data-testid="sb-adopt-counts">{approveCountsText(report, s.unlisted)}</span>
    {s.startError ? <span className="sb-say sb-say-stop" role="alert" data-testid="sb-adopt-start-error" data-error-code={s.startError.code}>{s.startError.message}</span> : null}
  </div>;
}
