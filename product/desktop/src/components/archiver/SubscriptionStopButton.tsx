import { invoke } from "@tauri-apps/api/core";

// The same Stop / Resume action on every subscription lane (WP-0354 K5). Stopping keeps videos,
// records and queued work; resuming lets everything continue.

export type SubscriptionLane = "youtube" | "instagram" | "tiktok" | "image";

type StopReceipt = { stopped: boolean; waiting_jobs: number; released_jobs: number };

export function subscriptionStopNotice(title: string, receipt: StopReceipt): string {
  if (receipt.stopped) {
    const waiting = receipt.waiting_jobs
      ? ` ${receipt.waiting_jobs} queued ${receipt.waiting_jobs === 1 ? "job waits" : "jobs wait"} until you resume it.`
      : "";
    return `Stopped ${title}.${waiting} What is running finishes. Videos and records are kept.`;
  }
  const released = receipt.released_jobs
    ? ` ${receipt.released_jobs} waiting ${receipt.released_jobs === 1 ? "job continues" : "jobs continue"}.`
    : "";
  return `Resumed ${title}.${released}`;
}

export function SubscriptionStopButton({ lane, id, title, stopped, busy, onDone, onError }: {
  lane: SubscriptionLane;
  id: string;
  title: string;
  stopped: boolean;
  busy: boolean;
  onDone: (notice: string) => void;
  onError: (message: string) => void;
}) {
  return (
    <button
      type="button"
      disabled={busy}
      data-testid={`subscription-stop-${lane}-${id}`}
      data-agent-action-id={`subscriptions.${lane}.${stopped ? "resume" : "stop"}.${id}`}
      data-agent-effect-class="reversible_state_change"
      title={stopped
        ? "Check and download this subscription again. Waiting work continues."
        : "Stop checking and downloading this subscription. Queued work waits; videos and records are kept."}
      onClick={() => {
        void invoke<StopReceipt>("subscription_set_stopped", { provider: lane, id, stopped: !stopped })
          .then((receipt) => onDone(subscriptionStopNotice(title, receipt)))
          .catch((failure) => onError(String(failure)));
      }}
    >
      {stopped ? "Resume" : "Stop"}
    </button>
  );
}
