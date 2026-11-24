import type { CanonicalLibraryTitleProjection } from "../../lib/providerMetadata";

export type LibraryItem = CanonicalLibraryTitleProjection & {
  id: string;
  created_at_ms: number;
  source_type: string;
  source_uri: string;
  media_path: string;
  duration_ms: number | null;
  width: number | null;
  height: number | null;
  container: string | null;
  video_codec: string | null;
  audio_codec: string | null;
  thumbnail_path: string | null;
  file_status: "available" | "delete_pending" | "operator_deleted";
  file_status_changed_at_ms: number | null;
  file_status_change_source: string | null;
  file_delete_method: string | null;
  file_redownload_authorized_job_id: string | null;
  lineage_service?: string | null;
  lineage_origin_kind?: string | null;
  lineage_work_track?: string | null;
  canonical_service?: string | null;
  search_match_reason?: "title" | "remote_title" | "title_override" | "file_path" | "source_url" | "codec" | "provider_id" | "uploader" | "source_title" | "tag" | null;
  availability_observation?: { state: "present" | "missing" | "unreachable" | "slow"; observedAtMs: number } | null;
};
