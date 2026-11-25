// What a subscription waits for, in plain words, the same on every lane (WP-0354 K3, K5).
// It is a single line of text, not a card.

export type SubscriptionWait = {
  stopped_at_ms?: number | null;
  attention_reason?: string | null;
  consecutive_failures: number;
  next_allowed_refresh_at_ms: number | null;
};

/** The sentence for a stopped or failing subscription; null when there is nothing to tell. */
export function subscriptionWaitText(sub: SubscriptionWait, now = Date.now()): string | null {
  if (sub.stopped_at_ms) {
    return `Stopped on ${new Date(sub.stopped_at_ms).toLocaleString()}. Nothing is checked or downloaded until you resume it; what is queued waits. Videos and records are kept.`;
  }
  if (!sub.attention_reason && sub.consecutive_failures <= 0) return null;
  const reason = sub.attention_reason ?? "The last check did not finish.";
  const next = sub.next_allowed_refresh_at_ms;
  if (!next) return reason;
  return next > now
    ? `${reason} Next automatic try: ${new Date(next).toLocaleString()}.`
    : `${reason} The next automatic try is due.`;
}

export function SubscriptionWaitLine({ sub, testId }: { sub: SubscriptionWait; testId: string }) {
  const text = subscriptionWaitText(sub);
  return text ? <div className="error-inline" role="status" data-testid={testId}>{text}</div> : null;
}
