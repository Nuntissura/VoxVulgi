import manual from "../../lib/agentManual.json";

export const SOURCEBOOK_HELP_TITLE = "Sourcebook: gallery";
export const NOTES_HELP_TITLE = "Notes and hide";
const topicBody = (title: string) => (manual.topics as Array<{ title: string; body: string }>).find((topic) => topic.title === title)?.body ?? "";
const helpBody = topicBody(SOURCEBOOK_HELP_TITLE);
const notesBody = topicBody(NOTES_HELP_TITLE);
/** WP-0364 (VV-0364-POLICY-027): the gallery help names Send to Facial…. */
export const FACIAL_HELP_SENTENCE = "Send to Facial… in the toolbar makes a Facial folder with every picture of the current view (not only the ones on screen; videos are left out, and the Hidden view is not sent), named by a scrape id; Options > User manual > Safety copy and Facial folder tells more.";

/** The manual topics as plain text, in place, without leaving the page. */
export function SourcebookHelp({ closeActionId, onClose, dark = false }: { closeActionId: string; onClose: () => void; dark?: boolean }) {
  return <section className={`sb-help${dark ? " sb-help-dark" : ""}`} role="region" aria-label="Help: Sourcebook gallery">
    <div className="sb-help-head">
      <strong>{SOURCEBOOK_HELP_TITLE}</strong>
      <button type="button" className="sb-btn-small" data-agent-action-id={closeActionId} data-agent-effect-class="read_only" onClick={onClose}>Close help</button>
    </div>
    <p className="sb-help-body">{helpBody}</p>
    <p className="sb-help-body">{FACIAL_HELP_SENTENCE}</p>
    <strong>{NOTES_HELP_TITLE}</strong>
    <p className="sb-help-body">{notesBody}</p>
  </section>;
}
