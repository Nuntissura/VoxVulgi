import { downloadFailurePresentation, type DownloadFailureJob } from "../lib/downloadActivity";
import { FailureExplainer } from "./FailureExplainer";

export function DownloadFailureStatus({ job, onRetry, disabled, showCompletionLabel = false }: {
  job: DownloadFailureJob;
  onRetry?: () => void;
  disabled?: boolean;
  showCompletionLabel?: boolean;
}) {
  const outcome = downloadFailurePresentation(job);
  if (!outcome) {
    return job.status === "failed" ? <small>No failure reason was recorded.</small> : null;
  }
  if (outcome.kind === "partial") {
    return <>
      {showCompletionLabel && <div>{outcome.status}</div>}
      <small>{outcome.summary}. {outcome.reason}</small>
    </>;
  }
  const canRetry = job.status === "failed" || job.status === "canceled";
  return <>
    {outcome.retryText && <small data-testid="download-retry-status">{outcome.retryText}</small>}
    <FailureExplainer
      failure={outcome.failure}
      rawMessage={outcome.reason}
      lastErrorAtMs={job.finished_at_ms}
      actionHandlers={canRetry ? { retry_now: onRetry } : undefined}
      disabled={disabled}
      showRecoveryPlan={false}
    />
    {canRetry && outcome.failure.yourFix && <small>{outcome.failure.yourFix}</small>}
  </>;
}
