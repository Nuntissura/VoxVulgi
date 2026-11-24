preferred_ranked AS MATERIALIZED (
 SELECT candidate.rowid,candidate.library_item_id,ROW_NUMBER() OVER(PARTITION BY candidate.library_item_id ORDER BY
 CASE WHEN lineage.service IS NOT NULL AND candidate.service=lineage.service THEN 0 ELSE 1 END,
 CASE candidate.service WHEN 'youtube' THEN 0 WHEN 'instagram' THEN 1 WHEN 'tiktok' THEN 2 ELSE 3 END,candidate.media_id) AS rn
 FROM media_source_identity candidate LEFT JOIN library_download_lineage lineage ON lineage.item_id=candidate.library_item_id
 WHERE candidate.library_item_id IS NOT NULL
)