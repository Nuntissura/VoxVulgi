DEFINE INDEX IF NOT EXISTS idx_vv_youtube_policy_scope ON downloader_policy_state
    FIELDS provider, operation, auth_fingerprint, runtime_epoch;

-- The state of one provider scope: provider, operation and credential. Rows are written per
-- runtime epoch, which stays on them as evidence, but a running wait belongs to the scope: a
-- restart, a new yt-dlp or a new helper verification never ends it. The cooldown that ends latest
-- wins; `due` is its end, and a cooldown stored without one ends an hour after its last evidence.
-- `version` counts for the whole scope.
DEFINE FUNCTION OVERWRITE fn::vv_provider_policy(
    $provider: string, $operation: string, $fingerprint: string, $epoch: string
) {
    LET $rows = SELECT * FROM downloader_policy_state WITH INDEX idx_vv_youtube_policy_scope
        WHERE provider=$provider AND operation=$operation AND auth_fingerprint=$fingerprint;
    LET $cooling = SELECT *, next_eligible_probe_at_ms
            ?? ((last_evidence_at_ms ?? entered_at_ms ?? 0) + 3600000) AS due
        FROM $rows WHERE mode='cooldown' ORDER BY due DESC LIMIT 1;
    LET $current = SELECT * FROM $rows WHERE runtime_epoch=$epoch LIMIT 1;
    RETURN object::extend($cooling[0] ?? $current[0] ?? {}, {
        version: math::max(array::concat([0], $rows.map(|$row| $row.version ?? 0)))
    });
};

DEFINE FUNCTION OVERWRITE fn::vv_youtube_canary_active($policy: object) {
    IF $policy.trial_canary_job_id = NONE OR $policy.trial_canary_job_id = NULL { RETURN false; };
    LET $owner = type::record('job', $policy.trial_canary_job_id);
    RETURN $owner.status = 'running' AND $owner.attempt_no = $policy.trial_canary_attempt
        AND $owner.trial_claim_nonce = $policy.trial_canary_nonce;
};

-- The outcome of one finished attempt for its scope: 'success', 'rate_limited' (the provider
-- refused it) or 'failure' (anything else). Returns the end of the wait this outcome belongs to.
DEFINE FUNCTION OVERWRITE fn::vv_provider_policy_finish(
    $outcome: object, $job_id: string | uuid, $attempt: int, $nonce: string, $now: int
) {
    LET $provider = $outcome.provider;
    LET $operation = $outcome.operation;
    LET $fingerprint = string::slice($outcome.fingerprint, 1);
    LET $epoch = string::slice($outcome.epoch, 1);
    LET $policy = fn::vv_provider_policy($provider, $operation, $fingerprint, $epoch);
    LET $mode = IF $policy.mode = 'cooldown' { 'cooldown' } ELSE { 'normal' };
    LET $version = $policy.version;
    IF $outcome.canary {
        IF $mode != 'cooldown' OR $policy.trial_canary_job_id != $job_id
            OR $policy.trial_canary_attempt != $attempt OR $policy.trial_canary_nonce != $nonce {
            RETURN NULL;
        };
        IF $outcome.result = 'rate_limited' {
            LET $failed = math::min([($policy.cooldown_failed_probe_count ?? 0)+1,4294967295]);
            LET $wait = math::min([$outcome.max_wait_ms, $outcome.base_wait_ms * <int>math::pow(2,math::min([$failed,21]))]);
            LET $due = $now + $wait;
            UPDATE $policy.id SET cooldown_failed_probe_count=$failed, last_evidence_at_ms=$now,
                next_eligible_probe_at_ms=$due, reason_class=$outcome.reason_class ?? reason_class,
                trial_canary_job_id=NONE, trial_canary_attempt=NONE, trial_canary_nonce=NONE RETURN NONE;
            RETURN $due;
        };
        IF $outcome.result = 'failure' {
            -- Not the provider's refusal: it proves nothing about the block. The next canary may
            -- run five minutes later; the wait is not doubled.
            LET $due = $now + math::min([$outcome.base_wait_ms, 300000]);
            UPDATE $policy.id SET next_eligible_probe_at_ms=$due, trial_canary_job_id=NONE,
                trial_canary_attempt=NONE, trial_canary_nonce=NONE RETURN NONE;
            RETURN NULL;
        };
        UPDATE downloader_policy_state SET mode='normal', entered_at_ms=$now, last_evidence_at_ms=$now,
            next_eligible_probe_at_ms=NULL, version=$version+1, cooldown_failed_probe_count=0,
            trial_canary_job_id=NONE, trial_canary_attempt=NONE, trial_canary_nonce=NONE
            WHERE provider=$provider AND operation=$operation AND auth_fingerprint=$fingerprint
                AND mode='cooldown' RETURN NONE;
        CREATE type::record('downloader_policy_transition',$outcome.transition)
            SET vv_id=$outcome.transition, provider=$provider, operation=$operation,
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
        RETURN $policy.due;
    };
    IF $version != $outcome.version { RETURN NULL; };
    LET $id = $policy.id ?? type::record('downloader_policy_state',
        string::concat($provider,'__',$operation,'__',$fingerprint,'__',$epoch));
    LET $due = $now + $outcome.base_wait_ms;
    UPSERT $id SET provider=$provider, operation=$operation, auth_fingerprint=$fingerprint,
        runtime_epoch=$epoch, mode='cooldown', entered_at_ms=$now, last_evidence_at_ms=$now,
        corroboration_count=0, success_streak=0, next_eligible_probe_at_ms=$due, version=$version+1,
        cooldown_failed_probe_count=0, reason_class=$outcome.reason_class, trial_canary_job_id=NONE,
        trial_canary_attempt=NONE, trial_canary_nonce=NONE RETURN NONE;
    CREATE type::record('downloader_policy_transition',$outcome.transition)
        SET vv_id=$outcome.transition, provider=$provider, operation=$operation,
            auth_fingerprint=$fingerprint, runtime_epoch=$epoch, before_mode='normal',
            after_mode='cooldown', reason='rate_limited_block', evidence_ids_json='[]',
            occurred_at_ms=$now RETURN NONE;
    RETURN $due;
};
