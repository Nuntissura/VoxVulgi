/** The YouTube sign-in status the engine returns; the session itself is never returned. */
export type YoutubeAuthStatusReceipt = {
  /** True when a session from the sign-in window is saved. */
  manual_cookie_configured: boolean;
  last_verified_at_ms?: number | null;
  reconnect_required_at_ms?: number | null;
  credential_generation?: number;
  credential_fingerprint?: string;
  cleanup_warning?: string | null;
};

export type ReconciledYoutubeAuthStatus = {
  signedIn: boolean;
  lastVerifiedAtMs: number | null;
  reconnectRequiredAtMs: number | null;
  credentialGeneration: number | null;
  credentialFingerprint: string | null;
};

function optionalTimestamp(value: number | null | undefined): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

/** The phase of the running YouTube sign-in test (`config_youtube_auth_preflight_progress`). */
export type YoutubeAuthTestProgress = {
  started_at_ms: number;
  phase: "preparing" | "starting_helper" | "verifying_helper" | "asking_youtube" | string;
  phase_started_at_ms: number;
};

const TEST_PHASE_TEXT: Record<string, string> = {
  preparing: "Getting ready",
  starting_helper: "Starting the YouTube helper",
  verifying_helper: "Checking the YouTube helper's files",
  asking_youtube: "Waiting for YouTube's answer",
};

/** One line saying what the running test waits for and for how long it has run. */
export function youtubeAuthTestProgressText(
  progress: YoutubeAuthTestProgress | null,
  testStartedAtMs: number,
  nowMs: number,
): string {
  const started = progress?.started_at_ms ?? testStartedAtMs;
  const seconds = Math.max(0, Math.floor((nowMs - started) / 1000));
  const step = (progress && TEST_PHASE_TEXT[progress.phase]) || "Testing";
  return `${step}… ${seconds} s`;
}

/** Treat the redacted status returned by the engine as canonical. */
export function reconcileYoutubeAuthStatus(receipt: YoutubeAuthStatusReceipt): ReconciledYoutubeAuthStatus {
  return {
    signedIn: receipt.manual_cookie_configured === true,
    lastVerifiedAtMs: optionalTimestamp(receipt.last_verified_at_ms),
    reconnectRequiredAtMs: optionalTimestamp(receipt.reconnect_required_at_ms),
    credentialGeneration: Number.isSafeInteger(receipt.credential_generation)
      ? receipt.credential_generation!
      : null,
    credentialFingerprint:
      typeof receipt.credential_fingerprint === "string" && receipt.credential_fingerprint
        ? receipt.credential_fingerprint
        : null,
  };
}
