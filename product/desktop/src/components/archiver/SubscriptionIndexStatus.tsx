import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { usePollingLoop } from "../../lib/activity";
import "./ArchiverWorkspace.css";

type IndexPhase = "indexing" | "resolving_dates" | "ready" | "queueing" | "complete" | "failed" | "canceled";
export type SubscriptionIndexReceipt = {
  job_id: string;
  subscription_id: string;
  source_title?: string | null;
  phase: IndexPhase;
  source_complete: boolean;
  ordering_complete: boolean;
  partial_reason: string | null;
  requested_limit: number | null;
  effective_limit: number | null;
  canary_only: boolean;
  discovered: number;
  eligible: number;
  resolved_dates: number;
  queued: number;
  held: number;
  held_items: { media_id: string; url: string; title: string | null; reason: string }[];
  last_error: string | null;
  updated_at_ms: number;
};

const phaseLabels: Record<IndexPhase, string> = {
  indexing: "Indexing source",
  resolving_dates: "Finding publication dates",
  ready: "Index ready",
  queueing: "Queueing newest videos first",
  complete: "Indexing finished",
  failed: "Indexing failed",
  canceled: "Indexing stopped",
};

export function SubscriptionIndexSummary({ receipt }: { receipt: SubscriptionIndexReceipt }) {
  const finished = receipt.phase === "complete" || receipt.phase === "failed" || receipt.phase === "canceled";
  return <div className="subscription-index-status" role="status" data-testid="subscription-index-status">
    <strong>{phaseLabels[receipt.phase]}</strong>
    <span>{receipt.discovered} found · {receipt.resolved_dates} dated · {receipt.queued} queued{receipt.held ? ` · ${receipt.held} held for review` : ""}</span>
    <details><summary>Index details</summary>
      {receipt.source_title && <p>{receipt.source_title}</p>}
      <p>{receipt.source_complete ? "All available source entries indexed." : finished ? "Partial source index." : "Source indexing is still in progress."} {receipt.ordering_complete ? "Publication ordering resolved." : "Publication ordering is not fully resolved."}</p>
      {receipt.partial_reason && <p>{receipt.partial_reason}</p>}
      {receipt.last_error && <p role="alert">{receipt.last_error}</p>}
      {receipt.held > 0 && <p>{receipt.held} videos remain held instead of being downloaded in a guessed order. {receipt.held_items[0]?.reason}</p>}
      {receipt.canary_only && <p>This was a limited test check.</p>}
      {receipt.effective_limit !== null && <p>Requested source limit: {receipt.effective_limit}.</p>}
      <p>Indexing does not mean every video has downloaded. Download activity and saved media show those outcomes separately.</p>
    </details>
  </div>;
}

export function SubscriptionIndexStatus({ subscriptionId, jobId }: { subscriptionId: string; jobId: string | null }) {
  const lastJob = useRef<string | null>(null);
  if (jobId) lastJob.current = jobId;
  const targetJob = lastJob.current;
  const generation = useRef(0);
  const [receipt, setReceipt] = useState<SubscriptionIndexReceipt | null>(null);
  const [error, setError] = useState<string | null>(null);
  const read = useCallback(async () => {
    const flight = ++generation.current;
    try {
      const next = await invoke<SubscriptionIndexReceipt | null>("jobs_subscription_index_status", { jobId: targetJob, subscriptionId });
      if (flight !== generation.current) return;
      if (next && (next.subscription_id !== subscriptionId || (targetJob && next.job_id !== targetJob))) throw new Error("The indexing receipt did not match this source and attempt.");
      setReceipt(next);
      setError(null);
    } catch (failure) { if (flight === generation.current) setError(String(failure)); }
  }, [targetJob, subscriptionId]);
  useEffect(() => {
    setReceipt(null);
    void read();
    return () => { generation.current += 1; };
  }, [read]);
  const terminal = receipt?.phase === "complete" || receipt?.phase === "failed" || receipt?.phase === "canceled";
  usePollingLoop(read, { enabled: !terminal, intervalMs: 3_000, initialDelayMs: 3_000 });
  if (error) return <p role="status" className="archiver-notice">Index progress could not refresh: {error}</p>;
  return receipt ? <SubscriptionIndexSummary receipt={receipt} /> : null;
}
