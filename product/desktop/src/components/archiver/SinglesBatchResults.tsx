import { invoke } from "@tauri-apps/api/core";
import { useMemo, useState } from "react";
import { usePollingLoop } from "../../lib/activity";
import { downloadFailurePresentation, type ActivityJob } from "../../lib/downloadActivity";
import type { SinglesBatchInputResult } from "../../lib/singlesBatchResults";

const PAGE_SIZE = 25;

const outcomes: Record<SinglesBatchInputResult["disposition"], string> = {
  queued: "Accepted by queue",
  already_active: "Already queued or running",
  already_saved: "Already downloaded",
  missing: "File missing",
  storage_unreachable: "Storage unreachable",
  storage_slow: "Storage slow",
  operator_deleted: "Deleted by operator",
  playlist_excluded: "Excluded from downloads",
  duplicate_input: "Duplicate in this batch",
  invalid: "Invalid link",
  canceled: "Submission canceled",
  not_submitted: "Could not submit",
  unconfirmed: "Queue result unconfirmed",
};

const jobStatuses: Record<string, string> = {
  queued: "Queued",
  running: "Running",
  succeeded: "Completed",
  failed: "Failed",
  canceled: "Stopped",
};

export function SinglesBatchResults({ rows, visible }: {
  rows: readonly SinglesBatchInputResult[];
  visible: boolean;
}) {
  const [page, setPage] = useState(0);
  const [jobs, setJobs] = useState<Record<string, ActivityJob>>({});
  const [readFailed, setReadFailed] = useState(false);
  const lastPage = Math.max(0, Math.ceil(rows.length / PAGE_SIZE) - 1);
  const activePage = Math.min(page, lastPage);
  const offset = activePage * PAGE_SIZE;
  const shown = rows.slice(offset, offset + PAGE_SIZE);
  const ids = useMemo(() => {
    const result = new Set<string>();
    for (const row of rows.slice(offset, offset + PAGE_SIZE)) {
      if (row.job_id) result.add(row.job_id);
    }
    return [...result];
  }, [rows, offset]);

  usePollingLoop(async (signal) => {
    try {
      const updates = await invoke<ActivityJob[]>("jobs_progress_many", { jobIds: ids });
      if (signal.aborted) return;
      setJobs((current) => {
        const next = { ...current };
        for (const update of updates) next[update.id] = update;
        return next;
      });
      setReadFailed(false);
    } catch {
      if (!signal.aborted) setReadFailed(true);
    }
  }, { enabled: visible && ids.length > 0, intervalMs: 5_000 });

  const accepted = rows.filter((row) => row.disposition === "queued").length;
  return <section data-testid="singles-batch-results" aria-labelledby="singles-batch-results-title">
    <h3 id="singles-batch-results-title">Batch results</h3>
    <div className="row" aria-label="Batch result pages" role="group">
      <span>{offset + 1}–{offset + shown.length} of {rows.length} links · {accepted} accepted by queue</span>
      <button type="button" disabled={activePage === 0} onClick={() => setPage(activePage - 1)}>Previous</button>
      <button type="button" data-testid="singles-batch-next" disabled={activePage === lastPage}
        onClick={() => setPage(activePage + 1)}>Next</button>
    </div>
    {readFailed && <p role="status">Showing last known job status. Refresh will retry automatically.</p>}
    <div className="table-wrap" style={{ maxHeight: "19rem", overflow: "auto" }}>
      <table aria-label="Submitted links and outcomes">
        <thead><tr><th scope="col">Link</th><th scope="col">Submission result</th><th scope="col">Current job</th></tr></thead>
        <tbody>{shown.map((row) => {
          const job = row.job_id ? jobs[row.job_id] : undefined;
          const failure = job ? downloadFailurePresentation(job) : null;
          return <tr key={row.input_index} data-testid="singles-batch-row" data-input-index={row.input_index}
            data-status={row.disposition} data-job-id={row.job_id ?? undefined} data-job-status={job?.status}>
            <td style={{ overflowWrap: "anywhere" }}>
              <span>{row.input_index + 1}. {job?.target_title || row.url}</span>
              {job?.target_title && <div>{row.url}</div>}
            </td>
            <td>{outcomes[row.disposition]}</td>
            <td>
              {job && <div>{jobStatuses[job.status] ?? job.status}</div>}
              {row.job_id && <code title={row.job_id}>{row.job_id.slice(0, 8)}</code>}
              {failure?.kind === "failure" && <div>{failure.retryText ?? failure.failure.label}</div>}
            </td>
          </tr>;
        })}</tbody>
      </table>
    </div>
  </section>;
}
