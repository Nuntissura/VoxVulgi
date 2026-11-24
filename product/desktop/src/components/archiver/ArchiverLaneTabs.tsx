import type { ReactNode } from "react";
import "./ArchiverWorkspace.css";

type ArchiverLaneTabsProps = {
  label: string;
  actionPrefix: string;
  lane: "singles" | "subscriptions" | "browse";
  onSingles: () => void;
  onSubscriptions: () => void;
  browse?: ReactNode;
  singlesPanelId?: string;
  subscriptionsPanelId?: string;
};

export function ArchiverLaneTabs({ label, actionPrefix, lane, onSingles, onSubscriptions, browse, singlesPanelId, subscriptionsPanelId }: ArchiverLaneTabsProps) {
  return (
    <nav className="archiver-lane-navigation" aria-label={label}>
      <div className="archiver-lane-buttons" role="tablist" aria-label={label}>
        <button type="button" role="tab" aria-selected={lane === "singles"} aria-pressed={lane === "singles"} aria-controls={singlesPanelId} data-agent-action-id={`${actionPrefix}.singles`} data-agent-effect-class="read_only" onClick={onSingles}>Singles</button>
        <button type="button" role="tab" aria-selected={lane === "subscriptions"} aria-pressed={lane === "subscriptions"} aria-controls={subscriptionsPanelId} data-agent-action-id={`${actionPrefix}.subscriptions`} data-agent-effect-class="read_only" onClick={onSubscriptions}>Subscriptions</button>
      </div>
      {browse}
    </nav>
  );
}
