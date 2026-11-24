WITH scope AS MATERIALIZED (
  SELECT j.rowid AS job_rowid,
    CASE WHEN ?1<>'' AND j.type='download_direct_url' THEN vv_job_source(j.params_json) END AS source_identity
  FROM job j
  WHERE (?2='all' OR j.track=?2 OR (?2='instagram_single' AND j.track='instagram')
    OR (?2='unclassified' AND vv_job_track(j.track) IS NULL))
  AND (?4='all' OR j.status=?4 OR (?4='active' AND j.status IN ('queued','running'))
    OR (?4='terminal' AND j.status IN ('succeeded','failed','canceled'))
    OR (?4='failed_or_canceled' AND j.status IN ('failed','canceled')))
  AND (?3 IS NULL
    OR CASE WHEN json_valid(j.params_json) THEN json_extract(j.params_json,'$.subscription_id') END=?3
    OR CASE WHEN json_valid(j.params_json) THEN json_extract(j.params_json,'$.source_subscription_id') END=?3
    OR EXISTS (SELECT 1 FROM media_source_association association
      WHERE association.source_job_id=j.id AND association.source_subscription_id=?3)
    OR EXISTS (SELECT 1 FROM media_source_identity identity
      JOIN media_source_membership membership ON membership.service=identity.service AND membership.media_id=identity.media_id
      WHERE identity.active_job_id=j.id AND membership.source_subscription_id=?3))
), matching AS (
  SELECT j.rowid AS job_rowid,j.id,j.created_at_ms
  FROM scope
  JOIN job j ON j.rowid=scope.job_rowid
  LEFT JOIN media_provider_metadata metadata ON metadata.service=json_extract(scope.source_identity,'$.service')
    AND metadata.media_id=json_extract(scope.source_identity,'$.media_id')
  LEFT JOIN media_title_override title_override ON title_override.service=json_extract(scope.source_identity,'$.service')
    AND title_override.media_id=json_extract(scope.source_identity,'$.media_id')
  LEFT JOIN media_source_identity identity ON identity.service=json_extract(scope.source_identity,'$.service')
    AND identity.media_id=json_extract(scope.source_identity,'$.media_id')
  LEFT JOIN library_item linked_library ON linked_library.id=COALESCE(j.item_id,identity.library_item_id)
  WHERE (?1=''
    OR instr(vv_library_fold(j.id),?1)>0
    OR instr(vv_library_fold(COALESCE(j.batch_id,'')),?1)>0
    OR instr(vv_library_fold(j.type),?1)>0
    OR instr(vv_library_fold(j.status),?1)>0
    OR instr(vv_library_fold(COALESCE(j.error,'')),?1)>0
    OR instr(vv_library_fold(j.params_json),?1)>0
    OR instr(vv_library_fold(COALESCE(j.target_title,'')),?1)>0
    OR instr(vv_library_fold(COALESCE(metadata.raw_title,'')),?1)>0
    OR instr(vv_library_fold(COALESCE(metadata.uploader_id,'')),?1)>0
    OR instr(vv_library_fold(COALESCE(metadata.uploader_name,'')),?1)>0
    OR instr(vv_library_fold(COALESCE(metadata.canonical_url,'')),?1)>0
    OR instr(vv_library_fold(COALESCE(metadata.source_url,'')),?1)>0
    OR instr(vv_library_fold(COALESCE(title_override.title,'')),?1)>0
    OR instr(vv_library_fold(COALESCE(linked_library.title,'')),?1)>0
    OR instr(vv_library_fold(COALESCE(linked_library.media_path,'')),?1)>0
    OR instr(vv_library_fold(COALESCE(linked_library.source_uri,'')),?1)>0
    OR EXISTS (SELECT 1 FROM library_item_tag item_tag JOIN tag ON tag.id=item_tag.tag_id
      WHERE item_tag.item_id=linked_library.id AND instr(vv_library_fold(tag.name),?1)>0)
    OR EXISTS (SELECT 1 FROM library_item_smart_tag item_tag JOIN smart_tag ON smart_tag.id=item_tag.smart_tag_id
      WHERE item_tag.item_id=linked_library.id AND
        (instr(vv_library_fold(smart_tag.kind),?1)>0 OR instr(vv_library_fold(smart_tag.value),?1)>0))
    OR (scope.source_identity IS NOT NULL AND instr(vv_library_fold(vv_library_display_title(
      json_extract(scope.source_identity,'$.service'),json_extract(scope.source_identity,'$.media_id'),
      title_override.title,metadata.raw_title,COALESCE(j.target_title,linked_library.title))),?1)>0)
    OR EXISTS (SELECT 1 FROM library_item direct_library
      WHERE (direct_library.source_uri=CASE WHEN json_valid(j.params_json) THEN json_extract(j.params_json,'$.url') END
        OR direct_library.source_uri=json_extract(scope.source_identity,'$.canonical_url'))
        AND (instr(vv_library_fold(direct_library.title),?1)>0
          OR instr(vv_library_fold(direct_library.media_path),?1)>0
          OR EXISTS (SELECT 1 FROM library_item_tag item_tag JOIN tag ON tag.id=item_tag.tag_id
            WHERE item_tag.item_id=direct_library.id AND instr(vv_library_fold(tag.name),?1)>0)
          OR EXISTS (SELECT 1 FROM library_item_smart_tag item_tag JOIN smart_tag ON smart_tag.id=item_tag.smart_tag_id
            WHERE item_tag.item_id=direct_library.id AND
              (instr(vv_library_fold(smart_tag.kind),?1)>0 OR instr(vv_library_fold(smart_tag.value),?1)>0))))
    OR EXISTS (SELECT 1 FROM media_source_membership membership
      WHERE membership.service=json_extract(scope.source_identity,'$.service')
        AND membership.media_id=json_extract(scope.source_identity,'$.media_id')
        AND (instr(vv_library_fold(membership.source_title_snapshot),?1)>0
          OR instr(vv_library_fold(membership.source_url_snapshot),?1)>0)))
)
