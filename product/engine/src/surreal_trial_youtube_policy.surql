DEFINE INDEX IF NOT EXISTS idx_vv_youtube_policy_scope ON downloader_policy_state
    FIELDS provider, operation, auth_fingerprint, runtime_epoch;

DEFINE FUNCTION IF NOT EXISTS fn::vv_youtube_policy($operation: string, $fingerprint: string, $epoch: string) {
    LET $policies = SELECT * FROM downloader_policy_state WITH INDEX idx_vv_youtube_policy_scope
        WHERE provider='youtube' AND operation=$operation AND auth_fingerprint=$fingerprint
            AND runtime_epoch=$epoch LIMIT 2;
    IF array::len($policies)>1 { THROW 'Conflicting YouTube cooldown state for this scope'; };
    RETURN $policies[0];
};

DEFINE FUNCTION IF NOT EXISTS fn::vv_youtube_canary_active($policy: object) {
    IF $policy.trial_canary_job_id = NONE OR $policy.trial_canary_job_id = NULL { RETURN false; };
    LET $owner = type::record('job', $policy.trial_canary_job_id);
    RETURN $owner.status = 'running' AND $owner.attempt_no = $policy.trial_canary_attempt
        AND $owner.trial_claim_nonce = $policy.trial_canary_nonce;
};

DEFINE FUNCTION IF NOT EXISTS fn::vv_youtube_policy_finish(
    $outcome: object, $job_id: string | uuid, $attempt: int, $nonce: string, $now: int
) {
    LET $operation = $outcome.operation;
    LET $fingerprint = string::slice($outcome.fingerprint, 1);
    LET $epoch = string::slice($outcome.epoch, 1);
    LET $policy = fn::vv_youtube_policy($operation, $fingerprint, $epoch);
    LET $mode = IF $policy.mode = 'cooldown' { 'cooldown' } ELSE { 'normal' };
    LET $version = $policy.version ?? 0;
    IF $outcome.canary {
        IF $mode != 'cooldown' OR $policy.trial_canary_job_id != $job_id
            OR $policy.trial_canary_attempt != $attempt OR $policy.trial_canary_nonce != $nonce {
            RETURN NULL;
        };
        IF $outcome.result != 'success' {
            LET $failed = math::min([($policy.cooldown_failed_probe_count ?? 0)+1,4294967295]);
            LET $wait = math::min([$outcome.max_wait_ms, $outcome.base_wait_ms * <int>math::pow(2,math::min([$failed,21]))]);
            LET $due = $now + $wait;
            UPDATE $policy.id SET cooldown_failed_probe_count=$failed, last_evidence_at_ms=$now,
                next_eligible_probe_at_ms=$due, trial_canary_job_id=NONE, trial_canary_attempt=NONE,
                trial_canary_nonce=NONE RETURN NONE;
            RETURN $due;
        };
        UPDATE $policy.id SET mode='normal', entered_at_ms=$now, last_evidence_at_ms=$now,
            next_eligible_probe_at_ms=NULL, version=$version+1, cooldown_failed_probe_count=0,
            trial_canary_job_id=NONE, trial_canary_attempt=NONE, trial_canary_nonce=NONE RETURN NONE;
        CREATE type::record('downloader_policy_transition',$outcome.transition)
            SET vv_id=$outcome.transition, provider='youtube', operation=$operation,
                auth_fingerprint=$fingerprint, runtime_epoch=$epoch, before_mode='cooldown',
                after_mode='normal', reason='controlled_canary_success', evidence_ids_json='[]',
                occurred_at_ms=$now RETURN NONE;
        RETURN NULL;
    };
    IF $outcome.result != 'rate_limited' { RETURN NULL; };
    IF $mode = 'cooldown' {
        IF $version = $outcome.version + 1 {
            UPDATE $policy.id SET last_evidence_at_ms=math::max([last_evidence_at_ms ?? 0,$now]) RETURN NONE;
        };
        RETURN $policy.next_eligible_probe_at_ms;
    };
    IF $version != $outcome.version { RETURN NULL; };
    LET $id = $policy.id ?? type::record('downloader_policy_state',
        string::concat('youtube__',$operation,'__',$fingerprint,'__',$epoch));
    LET $due = $now + $outcome.base_wait_ms;
    UPSERT $id SET provider='youtube', operation=$operation, auth_fingerprint=$fingerprint,
        runtime_epoch=$epoch, mode='cooldown', entered_at_ms=$now, last_evidence_at_ms=$now,
        corroboration_count=0, success_streak=0, next_eligible_probe_at_ms=$due, version=$version+1,
        cooldown_failed_probe_count=0, trial_canary_job_id=NONE, trial_canary_attempt=NONE,
        trial_canary_nonce=NONE RETURN NONE;
    CREATE type::record('downloader_policy_transition',$outcome.transition)
        SET vv_id=$outcome.transition, provider='youtube', operation=$operation,
            auth_fingerprint=$fingerprint, runtime_epoch=$epoch, before_mode='normal',
            after_mode='cooldown', reason='rate_limited_block', evidence_ids_json='[]',
            occurred_at_ms=$now RETURN NONE;
    RETURN $due;
};
