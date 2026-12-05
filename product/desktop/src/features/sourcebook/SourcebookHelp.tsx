import manual from "../../lib/agentManual.json";

export const SOURCEBOOK_HELP_TITLE = "Sourcebook: gallery";
export const NOTES_HELP_TITLE = "Notes and hide";
const topicBody = (title: string) => (manual.topics as Array<{ title: string; body: string }>).find((topic) => topic.title === title)?.body ?? "";
const helpBody = topicBody(SOURCEBOOK_HELP_TITLE);
const notesBody = topicBody(NOTES_HELP_TITLE);
/** WP-0364 (VV-0364-POLICY-027): the gallery help names Send to Facial…. */
export const FACIAL_HELP_SENTENCE = "Send to Facial… in the toolbar makes a Facial folder with every picture of the current view (not only the ones on screen; videos are left out, and the Hidden view is not sent), named by a scrape id; Options > User manual > Safety copy and Facial folder tells more.";
/** WP-0360 (VV-0360-POLICY-023): the gallery help names tags, albums and Find. */
export const TAGS_HELP_SENTENCE = "Tags and albums: add them to a picture in the viewer (+ Add tag, + Add to album), filter the view with Tag ▾ (up to 4 tags, an item must carry all) and Album ▾ (one album, in its own order), use Select or Tag this view… to tag many items at once with Undo, and Find now also matches the words of notes; Options > User manual > Tags and albums tells more.";
/** WP-0361 (VV-0361-POLICY-040): the help names the Subjects tab and the Subject filter. */
/** WP-0365 (VV-0365-POLICY-037): one sentence on the Brought in tab. */
export const BROUGHT_IN_HELP_SENTENCE = "Brought in: the Brought in tab brings the pictures of an old scrape job into VoxVulgi after you approve its Check report (Check writes nothing; nothing in the old job is ever written; your rejects arrive hidden; checking and bringing in the same job again adds nothing), and its No event yet shelf groups them by the date from the old list with Select this day; Options > User manual > Bringing in an old job tells more.";
export const SUBJECTS_HELP_SENTENCE = "Subjects: the Subjects tab lists the people, groups, brands and other subjects; a subject's page links your existing YouTube, Instagram, TikTok and Image Archive subscriptions as its sources (nothing is downloaded or changed), and Subject ▾ in the gallery shows one subject's book, newest upload first, with Hide from this book in the viewer; Options > User manual > Subjects and their books tells more.";

/** The manual topics as plain text, in place, without leaving the page. */
export function SourcebookHelp({ closeActionId, onClose, dark = false }: { closeActionId: string; onClose: () => void; dark?: boolean }) {
  return <section className={`sb-help${dark ? " sb-help-dark" : ""}`} role="region" aria-label="Help: Sourcebook gallery">
    <div className="sb-help-head">
      <strong>{SOURCEBOOK_HELP_TITLE}</strong>
      <button type="button" className="sb-btn-small" data-agent-action-id={closeActionId} data-agent-effect-class="read_only" onClick={onClose}>Close help</button>
    </div>
    <p className="sb-help-body">{helpBody}</p>
    <p className="sb-help-body">{FACIAL_HELP_SENTENCE}</p>
    <p className="sb-help-body">{TAGS_HELP_SENTENCE}</p>
    <p className="sb-help-body">{SUBJECTS_HELP_SENTENCE}</p>
    <p className="sb-help-body">{BROUGHT_IN_HELP_SENTENCE}</p>
    <strong>{NOTES_HELP_TITLE}</strong>
    <p className="sb-help-body">{notesBody}</p>
  </section>;
}
