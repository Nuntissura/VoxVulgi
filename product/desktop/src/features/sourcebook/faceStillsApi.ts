import { sourcebookInvoke, sourcebookRequestId } from "./sourcebookApi";

export const MAX_STILL_JOB_IDS = 64;
export type StillScope = { kind: "sourcebook" } | { kind: "acquisition_jobs"; job_ids: string[] };
export type StillAction = "pause" | "resume" | "cancel";
export type StillControl = { run_id: string; action: StillAction; expected_revision: number };
export type StillRun = {
  run_id: string;
  job_id: string;
  scope?: StillScope;
  state: "queued" | "enumerating" | "running" | "paused" | "completed" | "canceled" | "held";
  manifest_complete: boolean;
  counts: { included: number; settled: number; analyzed: number; reused: number; unavailable: number;
    changed: number; unverified: number; failed: number };
  actions: StillAction[];
  message?: string;
  revision: number;
};

type StillStatus = { run: StillRun | null };

function call(action: "start" | "status" | "control", input: unknown, operationId?: string) {
  const command = `sourcebook.facial.stills.${action}`;
  return sourcebookInvoke<StillStatus>(command, input, { operationId, requestId: sourcebookRequestId(command, "gallery") });
}

export const startStills = (scope: StillScope, operationId: string) => call("start", { scope }, operationId);
export const readStills = (runId?: string) => call("status", runId ? { run_id: runId } : {});
export const controlStills = (input: StillControl, operationId: string) => call("control", input, operationId);
