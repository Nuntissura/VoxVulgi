export type SinglesBatchPreflightRow = {
  input_index: number;
  url: string;
  status:
    | "ready"
    | "active"
    | "present"
    | "missing"
    | "operator_deleted"
    | "playlist_excluded"
    | "storage_unreachable"
    | "storage_slow"
    | "invalid"
    | "duplicate_input";
  active_job_id: string | null;
  library_item_id: string | null;
};

export type SinglesBatchJobReceipt = {
  id: string;
  attempt_no: number;
  params_json: string;
};

export type SinglesBatchSubmission =
  | {
      kind: "reported";
      jobs: readonly SinglesBatchJobReceipt[];
      rechecked?: readonly SinglesBatchPreflightRow[];
    }
  | { kind: "canceled" }
  | { kind: "not_submitted" }
  | { kind: "unconfirmed" };

type SinglesBatchInput = Pick<SinglesBatchPreflightRow, "input_index" | "url" | "library_item_id">;
type UnfinishedDisposition = "canceled" | "not_submitted" | "unconfirmed";

export type SinglesBatchInputResult = SinglesBatchInput & (
  | { disposition: "queued"; job_id: string; attempt_no: number }
  | { disposition: "already_active"; job_id: string | null; attempt_no: null }
  | {
      disposition:
        | Exclude<SinglesBatchPreflightRow["status"], "ready" | "active" | "present">
        | "already_saved"
        | UnfinishedDisposition;
      job_id: null;
      attempt_no: null;
    }
);

export function unfinishedSinglesBatchResults(
  urls: readonly string[],
  disposition: UnfinishedDisposition,
): SinglesBatchInputResult[] {
  return urls.map((url, input_index) => ({
    input_index, url, library_item_id: null, disposition, job_id: null, attempt_no: null,
  }));
}

function receiptUrl(receipt: SinglesBatchJobReceipt): string | null {
  try {
    const params: unknown = JSON.parse(receipt.params_json);
    if (typeof params === "object" && params !== null && "url" in params && typeof params.url === "string") {
      return params.url.trim() || null;
    }
  } catch {
    return null;
  }
  return null;
}

function observedResult(input: SinglesBatchInput, row: SinglesBatchPreflightRow): SinglesBatchInputResult {
  const base = { ...input, library_item_id: row.library_item_id, attempt_no: null };
  switch (row.status) {
    case "active":
      return { ...base, disposition: "already_active", job_id: row.active_job_id };
    case "present":
      return { ...base, disposition: "already_saved", job_id: null };
    case "ready":
      return { ...base, disposition: "unconfirmed", job_id: null };
    default:
      return { ...base, disposition: row.status, job_id: null };
  }
}

export function reconcileSinglesBatchResults(
  preflight: readonly SinglesBatchPreflightRow[],
  submission: SinglesBatchSubmission,
): SinglesBatchInputResult[] {
  const jobsByUrl = new Map<string, SinglesBatchJobReceipt | null>();
  const urlsByJobId = new Map<string, string>();
  const conflictingJobIds = new Set<string>();
  const recheckedByUrl = new Map<string, SinglesBatchPreflightRow>();
  const claimedJobIds = new Set<string>();
  if (submission.kind === "reported") {
    for (const receipt of submission.jobs) {
      const url = receiptUrl(receipt);
      if (!url || !receipt.id || !Number.isInteger(receipt.attempt_no) || receipt.attempt_no < 1) continue;
      const previous = jobsByUrl.get(url);
      if (previous === undefined) jobsByUrl.set(url, receipt);
      else if (previous?.id !== receipt.id || previous.attempt_no !== receipt.attempt_no) jobsByUrl.set(url, null);
      const previousUrl = urlsByJobId.get(receipt.id);
      if (previousUrl === undefined) urlsByJobId.set(receipt.id, url);
      else if (previousUrl !== url) conflictingJobIds.add(receipt.id);
    }
    for (const row of submission.rechecked ?? []) {
      if (row.status !== "duplicate_input") recheckedByUrl.set(row.url.trim(), row);
    }
  }

  return [...preflight].sort((a, b) => a.input_index - b.input_index).map((row) => {
    const { input_index, url, library_item_id } = row;
    const input = { input_index, url, library_item_id };
    if (row.status !== "ready") return observedResult(input, row);
    if (submission.kind === "canceled" || submission.kind === "not_submitted") {
      return { ...input, disposition: submission.kind, job_id: null, attempt_no: null };
    }
    const receipt = jobsByUrl.get(url.trim());
    if (receipt && !conflictingJobIds.has(receipt.id) && !claimedJobIds.has(receipt.id)) {
      claimedJobIds.add(receipt.id);
      return { ...input, disposition: "queued", job_id: receipt.id, attempt_no: receipt.attempt_no };
    }
    return observedResult(input, recheckedByUrl.get(url.trim()) ?? row);
  });
}
