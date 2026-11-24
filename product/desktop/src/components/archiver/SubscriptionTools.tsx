import type { ReactNode } from "react";
import "./ArchiverWorkspace.css";

type SubscriptionToolsProps = {
  search: string;
  onSearchChange: (value: string) => void;
  busy: boolean;
  actions: ReactNode;
  children: ReactNode;
  searchActionId?: string;
};

export function SubscriptionTools({ search, onSearchChange, busy, actions, children, searchActionId = "subscriptions.search" }: SubscriptionToolsProps) {
  return (
    <div className="subscription-tools" aria-label="Subscription filters and controls">
      <div className="subscription-tools-primary">
        <input type="search" value={search} aria-label="Search all saved subscriptions" data-agent-action-id={searchActionId} data-agent-effect-class="read_only" data-agent-input-kind="text" disabled={busy} onChange={(event) => onSearchChange(event.currentTarget.value)} placeholder="Search saved subscriptions…" />
        {actions}
      </div>
      <details>
        <summary>Filters and list options</summary>
        <div className="subscription-filter-options">{children}</div>
      </details>
    </div>
  );
}
