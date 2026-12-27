BEGIN TRANSACTION;
LET $parent = type::record('job', $id);
LET $ticket = type::record('trial_worker_ticket', $id);
LET $copy = $legacy_refresh ?? NULL;
LET $complete = $publish_complete ?? true;
LET $enrollment = IF $source_id != NULL {
    type::record('trial_provider_subscription', $enrollment_id)
} ELSE { NONE };
IF $parent.attempt_no = $attempt AND $ticket.attempt_no = $attempt
    AND $parent.status = 'running' AND $parent.trial_claim_nonce = $nonce
    AND ($source_id = NULL OR $enrollment.job_id = $id OR $copy != NULL) {
    IF $copy != NULL AND ($ticket.legacy_youtube_refresh != $copy
        OR crypto::sha256($parent.params_json) != $copy.params_sha256
        OR !fn::vv_legacy_youtube_refresh_matches($copy)) {
        UPDATE $parent SET status='failed', finished_at_ms=$now, trial_claim_nonce=NULL,
            error='The copied YouTube refresh source or intent changed before publication' RETURN NONE;
        RETURN NONE;
    };
    FOR $entry IN $children {
        LET $media_id = string::slice($entry.media_id, 1);
        LET $target_key = string::slice($entry.target, 1);
        LET $title = IF $entry.title != NULL { string::slice($entry.title, 1) } ELSE { NULL };
        -- WP-0372: the address arrives guarded; `url_raw` also finds a row stored typed before.
        LET $url = string::slice($entry.url, 1);
        LET $identity = type::record('media_source_identity', string::concat($provider,'__',$media_id));
        LET $legacy = SELECT vv_id, file_status FROM library_item WITH INDEX idx_vv_library_uri
            WHERE source_uri IN array::concat([$url], [$entry.url_raw]) LIMIT 1;
        LET $known = SELECT vv_id, status, created_at_ms FROM job WITH INDEX idx_vv_job_target WHERE target_key=$target_key
            ORDER BY created_at_ms DESC LIMIT 1;
        LET $active = IF $known[0].status IN ['queued','running'] { $known[0].vv_id } ELSE { NONE };
        LET $existing_job = $identity.active_job_id ?? $active;
        LET $existing_item = $identity.library_item_id ?? $legacy[0].vv_id;
        LET $existing_file_status = IF $existing_item != NONE AND $existing_item != NULL {
            type::record('library_item', $existing_item).file_status
        } ELSE { NONE };
        LET $excluded = array::len(
            SELECT id FROM playlist_exclusion WHERE service=$provider AND media_id=$media_id
                AND (restored_at_ms = NULL OR restored_at_ms = NONE) LIMIT 1
        ) > 0;
        LET $archive = IF $provider = 'youtube' AND $source_id != NULL {
            type::record('youtube_subscription_archive_member', string::concat($source_id,'__',$media_id))
        } ELSE { NONE };
        LET $member = IF $source_id != NULL {
            type::record('provider_subscription_item', string::concat($provider,'__',$source_id,'__',$media_id))
        } ELSE { NONE };
        LET $skip_archive = $source_id != NULL AND ($archive.discovered_at_ms != NONE OR
            $member.state IN ['materialized','removed','excluded','operator_deleted']);
        LET $eligible = !$entry.held AND !$excluded AND !$skip_archive AND array::len($known) = 0
            AND ($existing_job ?? '') = '' AND ($existing_item ?? '') = '';
        IF $eligible {
            LET $credential = $entry.copied_recurring.inherited_refresh_credential ?? NULL;
            IF $credential != NULL AND ($copy = NULL OR $entry.copied_recurring.parent_id != $id
                OR $credential.parent_attempt != $attempt OR $entry.copied_recurring.requires_session != true) {
                THROW 'The copied refresh credential belongs to a different parent attempt';
            };
            CREATE type::record('job', $entry.id) CONTENT object::extend(
                $entry.job, {target_key:$target_key, target_title:$title}) RETURN NONE;
            CREATE type::record('trial_worker_ticket', $entry.id)
                SET job_id=$entry.id, attempt_no=1, enrolled_at_ms=$now,
                    dispatch_queue=IF $credential != NULL { 'copied_recurring_inherited' }
                        ELSE IF ($entry.copied_recurring ?? NULL) != NULL { 'copied_recurring' } ELSE { 'standard' },
                    copied_recurring=$entry.copied_recurring,
                    copied_destination_sha256=$entry.copied_destination_sha256 RETURN NONE;
        };
        IF $eligible OR $source_id != NULL {
            UPSERT $identity SET service=$provider, media_id=$media_id, canonical_url=$url,
                active_job_id=IF $eligible { $entry.id } ELSE { $existing_job },
                library_item_id=$existing_item, repair_state=IF $eligible { 'downloading' } ELSE { repair_state ?? 'ready' },
                created_at_ms=created_at_ms ?? $now, updated_at_ms=$now RETURN NONE;
        };
        IF $source_id != NULL {
            LET $membership = type::record('media_source_membership',
                string::concat($provider,'__',$media_id,'__',$source_id));
            UPSERT $membership SET service=$provider, media_id=$media_id, source_subscription_id=$source_id,
                source_kind=$source_kind ?? 'subscription', source_url_snapshot=IF $source_url != NULL { string::slice($source_url, 1) } ELSE { NULL },
                source_title_snapshot=IF $source_title != NULL { string::slice($source_title, 1) } ELSE { NULL },
                evidence_kind='provider_refresh', created_at_ms=created_at_ms ?? $now, updated_at_ms=$now RETURN NONE;
            LET $state = IF $excluded { 'excluded' }
                ELSE IF $existing_file_status IN ['operator_deleted','delete_pending'] { 'operator_deleted' }
                ELSE IF ($existing_item ?? '') != '' { 'materialized' }
                ELSE IF $skip_archive { $member.state ?? 'archived' }
                ELSE IF $eligible OR ($existing_job ?? '') != '' { 'queued' }
                ELSE IF $entry.held { 'held' }
                ELSE IF $known[0].status = 'failed' { 'failed' } ELSE { 'discovered' };
            UPSERT $member SET service=$provider, subscription_id=$source_id, media_id=$media_id,
                source_url=$url, title=$title ?? title, published_at_ms=$entry.date ?? published_at_ms,
                state=$state, job_id=IF $eligible { $entry.id } ELSE { $existing_job ?? job_id },
                library_item_id=$existing_item ?? library_item_id, discovered_at_ms=discovered_at_ms ?? $now,
                queued_at_ms=IF $eligible { $now } ELSE { queued_at_ms },
                updated_at_ms=$now RETURN NONE;
        };
    };
    IF $complete {
        IF $policy_outcome != NONE AND $policy_outcome != NULL {
            fn::vv_provider_policy_finish($policy_outcome,$id,$attempt,$nonce,$now);
        };
        LET $queued = SELECT VALUE count() FROM job WHERE batch_id=$id GROUP ALL;
        LET $indexed = $indexed_count ?? array::len($children);
        LET $held = $held_count ?? array::len($children.filter(|$entry| $entry.held));
        UPDATE $parent SET status='succeeded', progress=1.0, finished_at_ms=$now, trial_claim_nonce=NULL,
            trial_discovered=$indexed, trial_held=$held, trial_queued=$queued[0] ?? 0 RETURN NONE;
        IF $source_id != NULL {
            LET $source = type::record($source_table, $source_id);
            LET $next = $now + math::max([1, $source.refresh_interval_minutes ?? 60]) * 60000;
            UPDATE $source SET last_queued_at_ms=IF $copy = NULL { $now } ELSE { last_queued_at_ms },
                last_attempt_at_ms=$now, last_success_at_ms=$now,
                last_checked_at_ms=$now, last_error_at_ms=NULL, last_error=NULL, last_error_message=NULL,
                hold_reason=NULL, attention_reason=NULL, retry_kind=NULL, last_failure_class=NULL, consecutive_failures=0,
                consecutive_successes=(consecutive_successes ?? 0)+1,
                next_allowed_refresh_at_ms=IF $copy = NULL { $next } ELSE { NULL },
                source_status_changed_at_ms=IF source_status='unavailable' { $now } ELSE { source_status_changed_at_ms },
                source_status_change_source=IF source_status='unavailable' { 'refresh_success' } ELSE { source_status_change_source },
                source_status=IF source_status='unavailable' { 'normal' } ELSE { source_status },
                upstream_total=IF $copy = NULL OR ($copy.max_items ?? NULL) = NULL { $indexed } ELSE { upstream_total },
                last_canonical_discovery_count=$indexed,
                last_refresh_queued=$queued[0] ?? 0, cursor_json=$cursor, updated_at_ms=$now RETURN NONE;
            IF $copy = NULL { UPDATE $enrollment SET due_at_ms=$next, failures=0, hold_reason=NULL RETURN NONE; };
        };
    };
};
COMMIT TRANSACTION;
