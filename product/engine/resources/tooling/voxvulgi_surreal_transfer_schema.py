"""Canonical native key, index, and ordered-read contract shared by VoxVulgi migrations."""

from collections.abc import Iterable
from uuid import UUID


KEYS = {
    "job": ("id",),
    "job_attempt": ("job_id", "attempt_no"),
    "job_selected_download": ("job_id",),
    "media_source_identity": ("service", "media_id"),
    "media_source_membership": ("service", "media_id", "source_subscription_id"),
    "playlist_exclusion": ("id",),
    "library_item": ("id",),
    "youtube_subscription": ("id",),
    "youtube_subscription_archive_member": ("subscription_id", "video_id"),
    "meta": ("key",),
}
HELD_TABLES = tuple(KEYS)
WORKER_KEYS = {
    "media_source_alias": ("service", "media_id", "source_url"),
    "image_member_retry": ("job_id", "candidate_key"),
    "image_subscription": ("id",),
    "provider_subscription_item": ("service", "subscription_id", "media_id"),
    "ingest_provenance": ("item_id",),
    "library_download_lineage": ("item_id",),
}
KEYS.update(WORKER_KEYS)
PROVIDER_KEYS = {
    "instagram_subscription": ("id",),
    "tiktok_subscription": ("id",),
}
KEYS.update(PROVIDER_KEYS)
PAGE_SIZE = 256
BODY_BUDGET_BYTES = 3 * 1024 * 1024
INDEXES = (
    ("idx_vv_job_target", "job", "target_key"),
    ("idx_vv_job_status", "job", "status"),
    ("idx_vv_job_created", "job", "created_at_ms,vv_id"),
    ("idx_vv_attempt_job", "job_attempt", "job_id,attempt_no"),
    ("idx_vv_priority", "job_selected_download", "ordinal"),
    ("idx_vv_media_source", "media_source_identity", "service,media_id"),
    ("idx_vv_playlist_subscription", "media_source_membership", "source_subscription_id,source_kind"),
    ("idx_vv_playlist_exclusion", "playlist_exclusion", "service,media_id"),
    ("idx_vv_library_uri", "library_item", "source_uri"),
    ("idx_vv_library_created", "library_item", "created_at_ms,vv_id"),
    ("idx_vv_archive_member", "youtube_subscription_archive_member", "subscription_id,video_id"),
)


def _count(database, table: str) -> int:
    rows, = database.query(f"SELECT count() AS total FROM {table} GROUP ALL")
    return rows[0]["total"] if rows else 0



def _native_pages(database, table: str) -> Iterable[list[dict]]:
    previous = None
    while True:
        target = table
        if previous is not None:
            is_uuid, key = previous
            if is_uuid:
                cursor = f"u'{UUID(key)}'"
            else:
                escaped = key.replace("\\", "\\\\").replace("`", "\\`")
                cursor = f"`{escaped}`"
            target = f"{table}:{cursor}>.."
        fields = "*, <string> record::id(id) AS vv_transfer_key, type::is_uuid(record::id(id)) AS vv_transfer_uuid"
        rows, = database.query(
            f"SELECT {fields} FROM {target} LIMIT $limit",
            {"limit": PAGE_SIZE},
        )
        if not rows:
            return
        keys = [(row["vv_transfer_uuid"], row["vv_transfer_key"]) for row in rows]
        if (previous is not None and keys[0] <= previous or
                any(left >= right for left, right in zip(keys, keys[1:]))):
            raise ValueError(f"Invalid migration cursor for {table}")
        previous = keys[-1]
        yield rows

