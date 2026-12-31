import { useState } from "react";

type Props = {
  title: string;
  sourceUrl: string;
  busy: boolean;
  onCancel: () => void;
  onSave: (title: string, url: string, confirmSameSource: boolean) => void;
};

export function SubscriptionSourceEditor({ title, sourceUrl, busy, onCancel, onSave }: Props) {
  const [name, setName] = useState(title);
  const [link, setLink] = useState(sourceUrl);
  const [confirmed, setConfirmed] = useState(false);
  const linkChanged = link.trim() !== sourceUrl;
  const canSave = !busy && !!name.trim() && !!link.trim() && (linkChanged ? confirmed : name.trim() !== title);
  return <form id="youtube-subscription-source-editor" className="youtube-source-editor" aria-label="Edit subscription source"
    onSubmit={(event) => {
      event.preventDefault();
      if (canSave) onSave(name.trim(), link.trim(), linkChanged && confirmed);
    }}>
    <h3>Edit subscription</h3>
    <div className="youtube-source-fields">
      <label>Display name
        <input value={name} disabled={busy} onChange={(event) => setName(event.currentTarget.value)}
          data-agent-action-id="subscriptions.edit-name" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" />
      </label>
      <label>Source link
        <input value={link} disabled={busy} onChange={(event) => { setLink(event.currentTarget.value); setConfirmed(false); }}
          data-agent-action-id="subscriptions.edit-source-url" data-agent-effect-class="reversible_state_change" data-agent-input-kind="text" />
      </label>
    </div>
    {linkChanged && <label className="youtube-source-confirmation">
      <input type="checkbox" checked={confirmed} disabled={busy} onChange={(event) => setConfirmed(event.currentTarget.checked)}
        data-agent-action-id="subscriptions.confirm-same-source" data-agent-effect-class="reversible_state_change" />
      I verified that the replacement opens the same channel, playlist, or Shorts feed.
    </label>}
    <div className="youtube-archiver-line">
      <button type="submit" disabled={!canSave} data-agent-action-id="subscriptions.save-source" data-agent-effect-class="reversible_state_change">Save changes</button>
      <button type="button" disabled={busy} onClick={onCancel} data-agent-action-id="subscriptions.cancel-source-edit" data-agent-effect-class="read_only">Cancel</button>
      <small>Existing downloads and their folder stay in place.</small>
    </div>
  </form>;
}
