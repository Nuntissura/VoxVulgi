canonical AS (
  SELECT li.id, li.created_at_ms, li.title AS imported_title,
    li.media_path, li.source_uri, li.video_codec, li.audio_codec, li.file_status,
    lineage.origin_kind AS lineage_origin_kind,
    lineage.work_track AS lineage_work_track,
    lineage.item_created_at_ms AS lineage_item_created_at_ms,
    CASE WHEN display_identity.service IS NULL THEN li.title ELSE
      vv_library_display_title(display_identity.service, display_identity.media_id,
        title_override.title, metadata.raw_title, li.title)
    END AS display_title,
    COALESCE(lineage.service, display_identity.service,
      CASE WHEN lower(li.source_type) NOT IN ('local_file','import','4kvdp_import') THEN
        CASE
          WHEN instr(lower(li.source_uri),'youtube.com')>0 OR instr(lower(li.source_uri),'youtu.be')>0
            OR instr(lower(li.source_type),'youtube')>0 THEN 'youtube'
          WHEN instr(lower(li.source_uri),'instagram.com')>0
            OR instr(lower(li.source_type),'instagram')>0 THEN 'instagram'
          WHEN instr(lower(li.source_uri),'tiktok.com')>0
            OR instr(lower(li.source_type),'tiktok')>0 THEN 'tiktok'
        END
      END) AS canonical_service,
    CASE
      WHEN lower(li.media_path) GLOB '*.jpg' OR lower(li.media_path) GLOB '*.jpeg'
        OR lower(li.media_path) GLOB '*.png' OR lower(li.media_path) GLOB '*.webp'
        OR lower(li.media_path) GLOB '*.gif' OR lower(li.media_path) GLOB '*.bmp'
        OR lower(li.media_path) GLOB '*.tif' OR lower(li.media_path) GLOB '*.tiff'
        OR lower(li.media_path) GLOB '*.svg' OR lower(li.media_path) GLOB '*.avif'
        OR lower(li.media_path) GLOB '*.heic' THEN 'image'
      WHEN lower(li.media_path) GLOB '*.mp3' OR lower(li.media_path) GLOB '*.wav'
        OR lower(li.media_path) GLOB '*.flac' OR lower(li.media_path) GLOB '*.aac'
        OR lower(li.media_path) GLOB '*.m4a' OR lower(li.media_path) GLOB '*.ogg' THEN 'audio'
      WHEN li.width IS NOT NULL OR li.height IS NOT NULL OR COALESCE(li.video_codec,'')<>''
        OR lower(li.media_path) GLOB '*.mp4' OR lower(li.media_path) GLOB '*.mkv'
        OR lower(li.media_path) GLOB '*.webm' OR lower(li.media_path) GLOB '*.mov'
        OR lower(li.media_path) GLOB '*.avi' THEN 'video'
      WHEN COALESCE(li.audio_codec,'')<>'' THEN 'audio'
      ELSE 'other'
    END AS media_kind
  FROM library_item li
  LEFT JOIN library_download_lineage lineage ON lineage.item_id=li.id
  LEFT JOIN media_source_identity display_identity ON display_identity.rowid=(
    SELECT candidate.rowid FROM media_source_identity candidate
    LEFT JOIN library_download_lineage preferred_lineage ON preferred_lineage.item_id=candidate.library_item_id
    WHERE candidate.library_item_id=li.id
    ORDER BY CASE WHEN preferred_lineage.service IS NOT NULL AND candidate.service=preferred_lineage.service THEN 0 ELSE 1 END,
      CASE candidate.service WHEN 'youtube' THEN 0 WHEN 'instagram' THEN 1 WHEN 'tiktok' THEN 2 ELSE 3 END,
      candidate.media_id
    LIMIT 1
  )
  LEFT JOIN media_title_override title_override ON title_override.service=display_identity.service
    AND title_override.media_id=display_identity.media_id
  LEFT JOIN media_provider_metadata metadata ON metadata.service=display_identity.service
    AND metadata.media_id=display_identity.media_id
)