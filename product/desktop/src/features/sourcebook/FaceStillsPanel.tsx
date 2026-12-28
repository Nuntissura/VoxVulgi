import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { faceReadAction } from "./FaceReview";
import { controlStills, MAX_STILL_JOB_IDS, readStills, startStills, type StillAction,
  type StillControl, type StillRun, type StillScope } from "./faceStillsApi";
import { newOperationId, RUN_POLL_MS, toSourcebookError, type SourcebookErrorCode } from "./sourcebookApi";

const RUN_STATES: Record<StillRun["state"], string> = {
  queued: "Queued", enumerating: "Finding stills", running: "Analyzing", paused: "Paused",
  completed: "Completed", canceled: "Canceled", held: "On hold",
};
const ACTION_LABELS: Record<StillAction, string> = { pause: "Pause", resume: "Resume", cancel: "Cancel run" };
const RETRYABLE_FAILURES = new Set<SourcebookErrorCode>([
  "BUSY", "JOURNAL_FAILED", "JOURNAL_UNAVAILABLE", "STORE_REFUSED", "STORE_SLOW", "STORE_UNAVAILABLE", "UNKNOWN",
]);
const UUID = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i;
const JOB_ID = /^[a-z0-9_-]{1,128}$/i;

type Pending = { operationId: string } & (
  { kind: "start"; scope: StillScope } | { kind: "control"; input: StillControl }
);

const readAction = (name: string) => faceReadAction(`stills-${name}`);
const writeAction = (name: string) => ({
  ...readAction(name), "data-agent-effect-class": "reversible_state_change" as const,
});

function isActive(state: StillRun["state"]) {
  return state === "queued" || state === "enumerating" || state === "running";
}

function StillProgress({ run }: { run: StillRun }) {
  const { counts } = run;
  const progress = run.manifest_complete
    ? `${counts.settled} of ${counts.included} checked · ${counts.included - counts.settled} remaining`
    : `${counts.included} included so far · ${counts.settled} checked`;
  return <>
    <div role="status">{RUN_STATES[run.state]} · {progress}</div>
    <div className="sb-muted">{counts.analyzed} analyzed · {counts.reused} reused · {counts.unavailable} unavailable
      {" · "}{counts.changed} changed · {counts.unverified} unverified · {counts.failed} failed</div>
    {run.message && <div role={run.state === "held" ? "alert" : undefined}>{run.message}</div>}
    <div className="sb-muted">Run ID <code>{run.run_id}</code></div>
  </>;
}

export function FaceStillsPanel({ visible }: { visible: boolean }) {
  const [scopeKind, setScopeKind] = useState<StillScope["kind"]>("sourcebook");
  const [jobText, setJobText] = useState("");
  const [savedId, setSavedId] = useState("");
  const [readId, setReadId] = useState<string>();
  const [run, setRun] = useState<StillRun | null>();
  const [readError, setReadError] = useState("");
  const [writeError, setWriteError] = useState("");
  const [working, setWorking] = useState(false);
  const [refresh, setRefresh] = useState(0);
  const [pending, setPending] = useState<Pending>();
  const [confirmCancel, setConfirmCancel] = useState(false);
  const mutation = useRef(false);
  const panelRef = useRef<HTMLElement>(null);

  useLayoutEffect(() => {
    const panel = panelRef.current;
    const gallery = panel?.parentElement;
    if (!visible || !panel || !gallery?.classList.contains("sb-panel") || gallery.scrollHeight <= gallery.clientHeight) return;
    const panelBounds = panel.getBoundingClientRect();
    const galleryBounds = gallery.getBoundingClientRect();
    if (panelBounds.top < galleryBounds.top || panelBounds.bottom > galleryBounds.bottom) {
      gallery.scrollTop += panelBounds.top - galleryBounds.top;
    }
  }, [visible]);

  const pendingStartId = pending?.kind === "start" ? pending.operationId : undefined;
  useEffect(() => {
    if (!visible || working) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function read(id?: string) {
      try {
        const answer = await readStills(id);
        if (!active || mutation.current) return;
        if (answer.run && id && answer.run.run_id !== id) throw new Error("Status returned a different run ID.");
        setReadError("");
        setRun(answer.run);
        if (!answer.run) return;
        const scope = answer.run.scope;
        if (scope && answer.run.state !== "completed" && answer.run.state !== "canceled") {
          setScopeKind(scope.kind);
          setJobText(scope.kind === "acquisition_jobs" ? scope.job_ids.join(", ") : "");
        }
        if (answer.run.run_id === pendingStartId) {
          setReadId(answer.run.run_id);
          setPending(undefined);
          setWriteError("");
        }
        if (isActive(answer.run.state)) {
          const runId = answer.run.run_id;
          timer = setTimeout(() => { void read(runId); }, RUN_POLL_MS);
        }
      } catch (reason) {
        if (active && !mutation.current) setReadError(toSourcebookError(reason).message);
      }
    }
    void read(pendingStartId ?? readId);
    return () => { active = false; clearTimeout(timer); };
  }, [pendingStartId, readId, refresh, visible, working]);

  async function send(operation: Pending) {
    if (mutation.current) return;
    mutation.current = true;
    setWorking(true);
    setWriteError("");
    const expectedId = operation.kind === "start" ? operation.operationId : operation.input.run_id;
    try {
      const answer = operation.kind === "start"
        ? await startStills(operation.scope, operation.operationId)
        : await controlStills(operation.input, operation.operationId);
      if (answer.run?.run_id !== expectedId) throw new Error("The result did not match the requested run ID.");
      setRun(answer.run);
      setReadId(expectedId);
      setPending(undefined);
      setConfirmCancel(false);
    } catch (reason) {
      const failure = toSourcebookError(reason);
      setPending(RETRYABLE_FAILURES.has(failure.code) ? operation : undefined);
      if (operation.kind === "control") setReadId(expectedId);
      setConfirmCancel(false);
      setWriteError(failure.message);
    } finally {
      mutation.current = false;
      setWorking(false);
    }
  }

  const jobIds = jobText.trim().split(/[\s,]+/).filter(Boolean);
  const validJobs = jobIds.length > 0 && jobIds.length <= MAX_STILL_JOB_IDS
    && new Set(jobIds).size === jobIds.length && jobIds.every(id => JOB_ID.test(id));
  const scopeReady = scopeKind === "sourcebook" || validJobs;
  const terminal = run?.state === "completed" || run?.state === "canceled";
  const canStart = !working && !pending && !readError && scopeReady && (run === null || terminal);
  const canControl = !working && !pending && !readError;
  const showCancel = confirmCancel && run?.actions.includes("cancel");

  function start() {
    if (!canStart) return;
    const scope: StillScope = scopeKind === "sourcebook" ? { kind: "sourcebook" } : { kind: "acquisition_jobs", job_ids: jobIds };
    void send({ kind: "start", scope, operationId: newOperationId() });
  }

  function control(action: StillAction) {
    if (!canControl || !run?.actions.includes(action)) return;
    void send({ kind: "control", operationId: newOperationId(),
      input: { run_id: run.run_id, action, expected_revision: run.revision } });
  }

  function readRun(id?: string) {
    if (working || pending) return;
    setRun(undefined);
    setConfirmCancel(false);
    setWriteError("");
    setReadId(id);
    setRefresh(current => current + 1);
  }

  function openSaved(event: React.FormEvent) {
    event.preventDefault();
    const id = savedId.trim().toLowerCase();
    if (UUID.test(id)) readRun(id);
  }

  return <section ref={panelRef} className="sb-face-section sb-face-search sb-face-stills" aria-label="Still analysis"
    data-testid="sb-face-stills" data-agent-scroll-region="sourcebook.facial.stills.panel" hidden={!visible}>
    <div className="sb-face-toolbar">
      <label>Scope <select value={scopeKind} disabled={working || !!pending || !!(run && !terminal)}
        {...readAction("scope")} data-agent-input-kind="select"
        onChange={event => setScopeKind(event.currentTarget.value === "acquisition_jobs" ? "acquisition_jobs" : "sourcebook")}>
        <option value="sourcebook">All Sourcebook stills</option>
        <option value="acquisition_jobs">Acquisition jobs</option>
      </select></label>
      {scopeKind === "acquisition_jobs" && <label>Job IDs <input value={jobText} maxLength={MAX_STILL_JOB_IDS * 130}
        {...readAction("job-ids")} data-agent-input-kind="text" disabled={working || !!pending || !!(run && !terminal)}
        onChange={event => setJobText(event.currentTarget.value)} /></label>}
      <button type="button" {...writeAction("start")} disabled={!canStart} onClick={start}>Start analysis</button>
    </div>
    <div className="sb-muted">{scopeKind === "sourcebook"
      ? "Checks registered Sourcebook stills across Gallery filters and selections."
      : `Enter 1–${MAX_STILL_JOB_IDS} distinct acquisition job IDs separated by spaces or commas.`} Face results are suggestions for review.</div>
    <form className="sb-face-toolbar" onSubmit={openSaved}>
      <label>Saved run ID <input value={savedId} maxLength={36} {...readAction("saved-id")} data-agent-input-kind="text"
        onChange={event => setSavedId(event.currentTarget.value)} /></label>
      <button type="submit" {...readAction("open-saved")} disabled={working || !!pending || !UUID.test(savedId.trim())}>Open saved run</button>
      {readId && <button type="button" {...readAction("latest")} disabled={working || !!pending} onClick={() => readRun()}>Latest run</button>}
      <button type="button" {...readAction("refresh")} disabled={working} onClick={() => setRefresh(current => current + 1)}>Refresh status</button>
    </form>
    {working && <div role="status">Saving run request…</div>}
    {readError && <div role="alert">Could not refresh still analysis. {readError}</div>}
    {writeError && <div role="alert">{writeError}</div>}
    {pending && <div className="sb-face-toolbar">
      <span>{pending.kind === "start" ? "Start" : ACTION_LABELS[pending.input.action]} request {pending.operationId}</span>
      <button type="button" {...writeAction("retry")} disabled={working} onClick={() => void send(pending)}>Retry request</button>
    </div>}
    {!readError && run === undefined && !working && <div role="status">Reading still analysis status…</div>}
    {!readError && !pending && run === null && <div role="status">{readId ? "No run found for this ID." : "No still analysis run yet."}</div>}
    {run && <StillProgress run={run} />}
    {run && <div className="sb-face-toolbar">
      {run.actions.filter(action => action !== "cancel").map(action => <button key={action} type="button"
        {...writeAction(action)} disabled={!canControl} onClick={() => control(action)}>{ACTION_LABELS[action]}</button>)}
      {run.actions.includes("cancel") && !showCancel && <button type="button" {...readAction("cancel")}
        disabled={!canControl} onClick={() => setConfirmCancel(true)}>Cancel run…</button>}
      {showCancel && <>
        <span>Stop this run and keep recorded results?</span>
        <button type="button" {...writeAction("confirm-cancel")} disabled={!canControl} onClick={() => control("cancel")}>Confirm cancellation</button>
        <button type="button" {...readAction("keep-run")} onClick={() => setConfirmCancel(false)}>Keep run</button>
      </>}
    </div>}
  </section>;
}
