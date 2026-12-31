import type { ReactNode } from "react";
import "./ArchiverWorkspace.css";

type SubscriptionEntryProps = {
  sourceUrl: string;
  onSourceUrlChange: (value: string) => void;
  editing: boolean;
  busy: boolean;
  onSubmit: () => void;
  onSaveOnly: () => void;
  onClear: () => void;
  children: ReactNode;
  actionPrefix?: string;
  sourceLabel?: string;
  placeholder?: string;
  primaryLabel?: string;
  description?: string;
  settingsOnly?: boolean;
};

export function SubscriptionEntry({ sourceUrl, onSourceUrlChange, editing, busy, onSubmit, onSaveOnly, onClear, children, actionPrefix = "subscriptions", sourceLabel = "Paste a channel or playlist link", placeholder = "https://www.youtube.com/playlist?list=… or https://www.youtube.com/@channel", primaryLabel = "Subscribe & index", description = "Find available videos first, then download new videos. Previously saved or deleted videos stay skipped.", settingsOnly = false }: SubscriptionEntryProps) {
  return (
    <form id={`${actionPrefix}.entry`} className="subscription-entry" aria-label={editing ? "Edit subscription" : sourceLabel} onSubmit={(event) => { event.preventDefault(); onSubmit(); }}>
      {settingsOnly ? children : <label htmlFor={`${actionPrefix}-primary-source`}>{sourceLabel}</label>}
      <div className="subscription-entry-command">
        {!settingsOnly && <input
          id={`${actionPrefix}-primary-source`}
          type="text"
          value={sourceUrl}
          aria-label="Subscription source URL"
          data-agent-action-id={`${actionPrefix}.source-url`}
          data-agent-effect-class="reversible_state_change"
          data-agent-input-kind="text"
          disabled={busy}
          onChange={(event) => onSourceUrlChange(event.currentTarget.value)}
          placeholder={placeholder}
        />}
        <button
          type="submit"
          disabled={busy || !sourceUrl.trim()}
          data-agent-action-id={editing ? `${actionPrefix}.save` : `${actionPrefix}.subscribe-and-index`}
          data-agent-effect-class="reversible_state_change"
        >{editing ? "Save changes" : primaryLabel}</button>
        {editing && <button type="button" disabled={busy} data-agent-action-id={`${actionPrefix}.clear-form`} data-agent-effect-class="reversible_state_change" onClick={onClear}>Cancel edit</button>}
      </div>
      {!settingsOnly && (editing || description) && <p>{editing ? "Saving changes does not start a check or download." : description}</p>}
      {!settingsOnly && <details className="subscription-entry-options" key={editing ? "edit" : "new"}>
        <summary>{editing ? "Subscription settings" : "Name, folder and other options"}</summary>
        {children}
        {!editing && <div className="row">
          <button type="button" disabled={busy || !sourceUrl.trim()} data-agent-action-id={`${actionPrefix}.save`} data-agent-effect-class="reversible_state_change" onClick={onSaveOnly}>Save without checking</button>
          <button type="button" disabled={busy} data-agent-action-id={`${actionPrefix}.clear-form`} data-agent-effect-class="reversible_state_change" onClick={onClear}>Clear form</button>
        </div>}
      </details>}
    </form>
  );
}
