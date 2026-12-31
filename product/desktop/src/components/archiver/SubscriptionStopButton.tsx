import { invoke } from "@tauri-apps/api/core";

// The same Stop / Restart action on every subscription lane (WP-0354 K5). Stopping ends updating
// and keeps every file, record and queued job; restarting the subscription lets everything continue.

export type SubscriptionLane = "youtube" | "instagram" | "tiktok" | "image";

type StopReceipt = { stopped: boolean; waiting_jobs: number; released_jobs: number };

export function subscriptionStopNotice(title: string, receipt: StopReceipt): string {
  if (receipt.stopped) {
    const waiting = receipt.waiting_jobs
      ? ` ${receipt.waiting_jobs} queued ${receipt.waiting_jobs === 1 ? "job waits" : "jobs wait"} until you restart it.`
      : "";
    return `Stopped ${title}.${waiting} What is running finishes. All files and metadata are kept.`;
  }
  const released = receipt.released_jobs
    ? ` ${receipt.released_jobs} waiting ${receipt.released_jobs === 1 ? "job continues" : "jobs continue"}.`
    : "";
  return `Restarted ${title}.${released}`;
}

export async function setSubscriptionStopped(lane: SubscriptionLane, id: string, title: string, stopped: boolean): Promise<string> {
  const receipt = await invoke<StopReceipt>("subscription_set_stopped", { provider: lane, id, stopped });
  return subscriptionStopNotice(title, receipt);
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
        : "Stop checking and downloading this subscription. Queued work waits; all files and metadata are kept. Restarting the app does not restart it."}
      onClick={() => {
        void setSubscriptionStopped(lane, id, title, !stopped)
          .then(onDone)
          .catch((failure) => onError(String(failure)));
      }}
    >
      {stopped ? "Restart" : "Stop"}
    </button>
  );
}
