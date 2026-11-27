/** The Instagram sign-in status the engine returns; the session itself is never returned. */
export type InstagramAuthStatusReceipt = {
  configured?: boolean;
  /** True when a session from the sign-in window is saved. */
  manual_cookie_configured?: boolean;
  last_verified_at_ms?: number | null;
  reconnect_required_at_ms?: number | null;
  credential_generation?: number;
  credential_fingerprint?: string;
  cleanup_warning?: string | null;
};

export type ReconciledInstagramAuthStatus = {
  signedIn: boolean;
  lastVerifiedAtMs: number | null;
  reconnectRequiredAtMs: number | null;
  credentialGeneration: number | null;
  credentialFingerprint: string | null;
};

function optionalTimestamp(value: number | null | undefined): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

/** Treat the redacted status returned by the engine as canonical. */
export function reconcileInstagramAuthStatus(receipt: InstagramAuthStatusReceipt): ReconciledInstagramAuthStatus {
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
