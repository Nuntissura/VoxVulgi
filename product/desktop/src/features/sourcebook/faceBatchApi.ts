import { sourcebookInvoke, sourcebookRequestId } from "./sourcebookApi";

export type FaceBatchAction =
  | { kind: "tag"; tag_id: string; linked: boolean }
  | { kind: "filing"; destination_bucket_id: string };
export type FaceBatchDraft = { target_person_id: string; action: FaceBatchAction };

export type FaceBatchResultState = "pending" | "committed" | "unchanged" | "deferred" | "stale"
  | "refused" | "failed" | "unacknowledged" | "undone";
type FaceBatchOutcome = { state: FaceBatchResultState; reason?: string; operation_id?: string };
type FilingLink = { current: { subject_id: string }; action: "hide" | "add_or_reveal" | "unchanged" | "restore" };
export type FaceBatchEffect = { kind: "refused"; reason: string }
  | { kind: "tag"; target: { tag_id: string }; before: { linked: boolean }; linked: boolean }
  | { kind: "filing"; preview: { filing: {
    from_bucket: string | null; to_bucket: string | null; links: FilingLink[];
  } } };
export type FaceBatchItem = {
  item_id: string;
  state: string;
  reason: string;
  effect: FaceBatchEffect;
  result: FaceBatchOutcome;
  undo: FaceBatchOutcome | null;
};
export type FaceBatchPage = {
  preview_id: string;
  action: FaceBatchAction;
  target_person_id: string;
  manifest_revision: string;
  total: number;
  offset: number;
  next_offset: number | null;
  operation_id: string | null;
  undo_resumable?: number;
  undo_operation_id?: string;
  undo_resume?: { operation_id: string; item_ids: string[]; remaining: number } | null;
  progress: Record<FaceBatchResultState | "resumable", number>;
  items: FaceBatchItem[];
};

const route = "sourcebook.facial.batch";
export const FACE_BATCH_PAGE_SIZE = 30;

function ask(kind: string, input: unknown, operationId?: string) {
  const command = `${route}.${kind}`;
  return sourcebookInvoke<FaceBatchPage>(command, input, {
    requestId: sourcebookRequestId(command, "faces"),
    operationId,
  });
}

export const previewFaceBatch = (itemIds: readonly string[], draft: FaceBatchDraft) =>
  ask("preview", { target: { item_ids: itemIds }, ...draft, limit: FACE_BATCH_PAGE_SIZE });
export const pageFaceBatch = (previewId: string, offset: number) =>
  ask("page", { preview_id: previewId, offset, limit: FACE_BATCH_PAGE_SIZE });
export const statusFaceBatch = (previewId: string, offset = 0) =>
  ask("status", { preview_id: previewId, offset, limit: FACE_BATCH_PAGE_SIZE });
export const confirmFaceBatch = (previewId: string, operationId: string) =>
  ask("confirm", { preview_id: previewId, limit: FACE_BATCH_PAGE_SIZE }, operationId);
export const undoFaceBatch = (previewId: string, itemIds: readonly string[], operationId: string) =>
  ask("undo", { preview_id: previewId, item_ids: itemIds, limit: FACE_BATCH_PAGE_SIZE }, operationId);
