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
/** WP-0362 (VV-0362-POLICY-030, 049): the Calendar tab's help; it also says where the notes folder is set and why only uploads place by date. */
export const CALENDAR_HELP_TITLE = "Calendar";
export const CALENDAR_HELP_SENTENCE = "Calendar: type an event on the Add line, such as karina 14 dec mma seoul or summer fansign tomorrow 19:00 @ Yes24 Live Hall; VoxVulgi shows what it read as Who, What, When and Where (× gives words back to the name) and Save (or Enter) saves exactly that, confirmed. The list shows confirmed events with pictures and everything coming up; Show all adds unconfirmed events from an old job and from your notes, which you confirm one by one (only the old job's authority list has one bulk confirm). Your notes folder is chosen on the notes line under Show all (Choose folder…); your notes are read, never written. Pictures sit on events by placement: a download whose upload date falls on a confirmed event's day or up to two days after is placed By date until you say Yes, this event; only uploads count (today 578 of Summer's 2,629 downloaded items carry an upload date), so the others wait under No event yet, grouped by day with one click to place. Ctrl+V on an event attaches a link or a picture; Ctrl+Z is Undo; nothing on the calendar deletes a picture; Options > User manual > Calendar tells more.";
/** WP-0363 (VV-0363-POLICY-024; decision manual): the Calendar help's paragraph on the colours, after the Calendar sentence. */
export const COLOURS_HELP_SENTENCE = "Colours: every past event shows how far VoxVulgi dug. Dug: N of M known sources (a filled green dot) means every source VoxVulgi can read was read to its end after that day and nothing they list from those days is still to download; Partly (an amber half dot) means one of them is not finished; Not started (a grey ring) means none is; No source VoxVulgi can read yet (a grey ring with a bar) and Before her archives start (a grey flat bar) say there is nothing to read there. Rest the pointer on a mark for the reason, or press it to see each source. On the year strip a filled green dot is Dug, an amber half dot Partly and a grey ring grey; a small square is a month not measured yet; an outer ring means a known source is out of reach. Only VoxVulgi's own reads of your subscriptions count; Check again or Check placements measures again; Options > User manual > Colours tells more.";
export const SUBJECTS_HELP_SENTENCE = "Subjects: the Subjects tab lists the people, groups, brands and other subjects; a subject's page links your existing YouTube, Instagram, TikTok and Image Archive subscriptions as its sources (nothing is downloaded or changed), and Subject ▾ in the gallery shows one subject's book, newest upload first, with Hide from this book in the viewer; Options > User manual > Subjects and their books tells more.";

/** The manual topics as plain text, in place, without leaving the page. */
export function SourcebookHelp({ closeActionId, onClose, dark = false, calendar = false }: { closeActionId: string; onClose: () => void; dark?: boolean; calendar?: boolean }) {
  return <section className={`sb-help${dark ? " sb-help-dark" : ""}`} role="region" aria-label={calendar ? "Help: Sourcebook calendar" : "Help: Sourcebook gallery"}>
    <div className="sb-help-head">
      <strong>{calendar ? CALENDAR_HELP_TITLE : SOURCEBOOK_HELP_TITLE}</strong>
      <button type="button" className="sb-btn-small" data-agent-action-id={closeActionId} data-agent-effect-class="read_only" onClick={onClose}>Close help</button>
    </div>
    {calendar ? <><p className="sb-help-body" data-testid="sb-cal-help-body">{CALENDAR_HELP_SENTENCE}</p><p className="sb-help-body" data-testid="sb-colours-help-body">{COLOURS_HELP_SENTENCE}</p><strong>{SOURCEBOOK_HELP_TITLE}</strong></> : null}
    <p className="sb-help-body">{helpBody}</p>
    <p className="sb-help-body">{FACIAL_HELP_SENTENCE}</p>
    <p className="sb-help-body">{TAGS_HELP_SENTENCE}</p>
    <p className="sb-help-body">{SUBJECTS_HELP_SENTENCE}</p>
    <p className="sb-help-body">{BROUGHT_IN_HELP_SENTENCE}</p>
    <strong>{NOTES_HELP_TITLE}</strong>
    <p className="sb-help-body">{notesBody}</p>
  </section>;
}
