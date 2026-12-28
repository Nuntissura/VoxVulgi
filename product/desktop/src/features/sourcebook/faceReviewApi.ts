import type { FaceRegion } from "./FaceRegions";
import { sourcebookInvoke, sourcebookRequestId } from "./sourcebookApi";

export type FacePerson = {
  person_id: string;
  label: string;
  subject_id?: string | null;
  looks?: { look_id: string; label: string }[];
};
export type FaceReference = { face_id: string; face_revision: number };
export type FaceObservation = FaceReference & {
  region: FaceRegion;
  manual?: boolean;
  assignment?: { person_id: string; look_id?: string | null } | null;
  proposal?: { person_id?: string | null; look_id?: string | null; competitor_person_id?: string | null; exemplar_ids?: string[]; label?: string; state: string; reason?: string } | null;
  quality?: string | null;
  reasons?: string[];
  disposition?: string | null;
  trusted?: boolean;
  exemplar_eligible?: boolean;
};
export type FaceGroup = { group_id: string; label?: string; face_ids: string[] };
export type GroupMember = { item_id: string; face_id: string; source_revision: string; region: FaceRegion };
export type GroupReview = {
  status: "ready" | "incomplete";
  item_count: number;
  evaluated_items: number;
  excluded: { item_id: string; reason: string }[];
  groups: { group_id: string; members: GroupMember[] }[];
};
export const MIN_GROUP_ITEMS = 3;
export const MAX_GROUP_ITEMS = 16;
export type FaceOperation = {
  operation_id: string;
  summary?: string;
  applied_at_ms?: number;
  undone?: boolean;
  facts?: { key: string; rev: number; summary?: string; current?: boolean }[];
};
export type FaceItem = {
  item_id: string;
  item_revision: number;
  source_revision: string;
  analysis: { state: string; reason?: string };
  faces: FaceObservation[];
  held_faces?: (FaceReference & { source_revision: string; assignment?: FaceObservation["assignment"]; reason: string })[];
  people: FacePerson[];
  more_people_or_looks?: boolean;
  groups: FaceGroup[];
  operations: FaceOperation[];
};
export type FaceSearchItem = { item_id: string; title?: string | null };
export type JobFaceItem = FaceSearchItem & { state: string; reason?: string };
export type JobFaces = {
  job_id: string;
  expected_person?: FacePerson | null;
  items: JobFaceItem[];
  next_cursor?: string | null;
};

export type FaceAction =
  | { kind: "manual_face"; region: FaceRegion }
  | { kind: "create_person"; label: string; subject_id?: string }
  | { kind: "map_subject"; person_id: string; subject_id: string | null }
  | { kind: "create_look"; person_id: string; label: string }
  | ({ kind: "place"; person_id: string; look_id?: string } & FaceReference)
  | ({ kind: "same" | "different" | "not_sure" | "this_is_not" | "remove_assignment"; person_id: string } & FaceReference)
  | { kind: "merge_people"; from_person_id: string; into_person_id: string }
  | { kind: "split_faces"; from_person_id: string; into_person_id: string; faces: FaceReference[] }
  | ({ kind: "authorize_exemplar" | "remove_exemplar" } & FaceReference)
  | { kind: "undo"; operation_id: string; facts?: string[] };

export type FacePreview = {
  preview_id: string;
  affected: { kind: string; id: string; summary: string }[];
};
export type FaceReceipt = { operation_id: string };

const route = "sourcebook.facial.review";
const read = <T>(input: unknown) => sourcebookInvoke<T>(`${route}.get`, input, {
  requestId: sourcebookRequestId(`${route}.get`, "faces"),
});

export const readFaces = (itemId: string) => read<FaceItem>({ item_id: itemId });
export const readFaceGroups = (itemIds: readonly string[]) =>
  sourcebookInvoke<GroupReview>(`${route}.groups`, { item_ids: itemIds });
export const readJobFaces = (subjectId: string, jobId: string, cursor?: string) =>
  read<JobFaces>({ subject_id: subjectId, job_id: jobId, ...(cursor && { cursor }) });
export const readFacePeople = (query: string, cursor?: string) => read<{ people: FacePerson[]; next_cursor?: string | null }>(
  { people: true, ...(query && { query }), ...(cursor && { cursor }) });
export const readPersonFaces = (personId: string, cursor?: string) =>
  read<{ items: FaceSearchItem[]; next_cursor?: string | null }>({ person_id: personId, ...(cursor && { cursor }) });
export const analyzeFaces = (item: FaceItem, operationId: string) =>
  sourcebookInvoke<FaceItem>(`${route}.analyze`, { item_id: item.item_id, expected_item_revision: item.item_revision }, { operationId });
export const previewFaceAction = (item: FaceItem, action: FaceAction) =>
  sourcebookInvoke<FacePreview>(`${route}.preview`, { item_id: item.item_id, expected_item_revision: item.item_revision, action });
export const applyFaceAction = (previewId: string, operationId: string) =>
  sourcebookInvoke<FaceReceipt>(`${route}.apply`, { preview_id: previewId }, { operationId });
