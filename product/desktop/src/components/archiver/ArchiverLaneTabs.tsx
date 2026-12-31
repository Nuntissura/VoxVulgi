import type { ReactNode } from "react";
import "./ArchiverWorkspace.css";

type ArchiverLaneTabsProps = {
  label: string;
  actionPrefix: string;
  lane: "singles" | "subscriptions" | "browse" | "activity";
  onSingles: () => void;
  onSubscriptions: () => void;
  onActivity?: () => void;
  browse?: ReactNode;
  singlesPanelId?: string;
  subscriptionsPanelId?: string;
};

export function ArchiverLaneTabs({ label, actionPrefix, lane, onSingles, onSubscriptions, onActivity, browse, singlesPanelId, subscriptionsPanelId }: ArchiverLaneTabsProps) {
  return (
    <nav className="archiver-lane-navigation" aria-label={label}>
      <div className="archiver-lane-buttons" role="tablist" aria-label={label}>
        <button type="button" role="tab" aria-selected={lane === "singles"} aria-pressed={lane === "singles"} aria-controls={singlesPanelId} data-agent-action-id={`${actionPrefix}.singles`} data-agent-effect-class="read_only" onClick={onSingles}>Singles</button>
        <button type="button" role="tab" aria-selected={lane === "subscriptions"} aria-pressed={lane === "subscriptions"} aria-controls={subscriptionsPanelId} data-agent-action-id={`${actionPrefix}.subscriptions`} data-agent-effect-class="read_only" onClick={onSubscriptions}>Subscriptions</button>
        {onActivity && <button type="button" role="tab" aria-selected={lane === "activity"} aria-pressed={lane === "activity"} aria-controls="video-archiver-activity-panel" data-agent-action-id={`${actionPrefix}.activity`} data-agent-effect-class="read_only" onClick={onActivity}>Activity</button>}
      </div>
      {browse}
    </nav>
  );
}
