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
export const BROUGHT_IN_HELP_SENTENCE = "Import opens Brought in to copy pictures from an old job after you approve the Check report. Check writes nothing. The original job stays intact and rejects arrive hidden. Importing the same job again adds nothing. No event yet groups pictures by date from the old list with Select this day. Options > User manual > Bringing in an old job tells more.";
/** WP-0362 (VV-0362-POLICY-030, 049): the Calendar tab's help; it also says where the notes folder is set and why only uploads place by date. */
export const CALENDAR_HELP_TITLE = "Calendar";
export const CALENDAR_HELP_SENTENCE = "Calendar: type an event on the Add line, such as karina 14 dec mma seoul or summer fansign tomorrow 19:00 @ Yes24 Live Hall; VoxVulgi shows what it read as Who, What, When and Where (× gives words back to the name) and Save (or Enter) saves exactly that, confirmed. Show all starts on. It includes past dates without pictures and unconfirmed events from an old job and from your notes, which you confirm one by one (only the old job's authority list has one bulk confirm). Your notes folder is chosen on the notes line under Show all (Choose folder…); your notes are read, never written. Pictures sit on events by placement: a download whose upload date falls on a confirmed event's day or up to two days after is placed By date until you say Yes, this event; only uploads count (in an earlier example, 578 of Summer's 2,629 downloaded items carry an upload date), so the others wait under No event yet, grouped by day with one click to place. Ctrl+V on an event attaches a link or a picture; Ctrl+Z is Undo; nothing on the calendar deletes a picture; Options > User manual > Calendar tells more.";
/** WP-0363 (VV-0363-POLICY-024; decision manual): the Calendar help's paragraph on the colours, after the Calendar sentence. */
export const COLOURS_HELP_SENTENCE = "In Month or Year, choose a subject, Combined or Unassigned. Enter a date and choose Go. Select a month, then a day to see its events. Whole month includes events without an exact day. Use Shift with Page Up or Page Down to move a year. In Events, choose a month on the year strip to jump to its events. Dot size shows picture volume. Click a year to see its months. Use arrows to move, Home or End to reach either edge of a row and Page Up or Page Down to change years. Enter opens the month and Escape returns to the strip. Each event counts distinct accounts and, where no account is known, distinct source URLs. In Sources, choose a subject and open Sources and leads in Tasks to inspect the links, queries and next actions. You can revisit any date regardless of the count.";
export const SUBJECTS_HELP_SENTENCE = "Subjects: the Subjects tab lists the people, groups, brands and other subjects; choose Manage sources to open Sources and link existing YouTube, Instagram, TikTok and Image Archive subscriptions as its sources (nothing is downloaded or changed), and Subject ▾ in the gallery shows one subject's book, newest upload first, with Hide from this book in the viewer; Options > User manual > Subjects and their books tells more.";

/** The manual topics as plain text, in place, without leaving the page. */
export function SourcebookHelp({ closeActionId, onClose, dark = false, calendar = false, researchTab }: { closeActionId: string; onClose: () => void; dark?: boolean; calendar?: boolean; researchTab?: "tasks" | "sources" }) {
  if (researchTab) return <section className="sb-help" aria-label={`Help: Sourcebook ${researchTab}`}>
    <div className="sb-help-head">
      <strong>{researchTab === "tasks" ? "Tasks" : "Sources"}</strong>
      <button type="button" className="sb-btn-small" data-agent-action-id={closeActionId} data-agent-effect-class="read_only" onClick={onClose}>Close help</button>
    </div>
    <p className="sb-help-body">{researchTab === "tasks"
      ? "Choose a subject to read its requirements and timeline. Choose a saved task to reopen it. Edit instructions and goals updates the task brief. Set separate targets for verified original photos and video frames. Add requirement gives a task a new bucket and a target for additional unique images. Earlier requirements keep their own credits. Use existing brief links the current requirements and credits to one named task. Rename keeps its history. Open bucket selects the filing destination in Gallery. Pick images and use Move here to correct their physical home, or Undo filing to reverse the last move. All tasks for a subject share the timeline and sources. Read events by date. Published marks the post date, which can differ from the appearance. Evidence and next steps shows links and markets. View research opens leads for one event. History shows who checked a source, what they found and where to continue. Earlier dates and sources can be revisited even after reaching a target. Refresh report to see current waits and claims. Back to timeline returns to the date. View media jumps to the event’s pictures and videos. After opening Calendar, choose Tasks to return to your place."
      : "Browse the sources shared across subjects. Open in Gallery shows items linked to that source. Choose a subject to link a subscription, add a public source or unlink it. Undo reverses the last unlink. View subject opens names and membership. Sources and leads opens research history in Tasks."}</p>
    {researchTab === "tasks" && <p className="sb-help-body">To start or resume commissioned public research from a seat, run <code>vv sourcebook start --person NAME [--group GROUP] [--title TASK]</code>. A seat can add a group membership. To unlink a membership, use Subjects. Follow the saved brief from public predebut through today and keep sourced future announcements separate from attendance.</p>}
  </section>;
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
