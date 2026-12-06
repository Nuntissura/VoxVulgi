import { useEffect, useState } from "react";
import { SB_IDS, nthId } from "./galleryModel";
import { readSourcebookItem, toSourcebookError } from "./sourcebookApi";
import { kindWord, placeText, requestOpenEvent, setPlacement, undoRun, type ItemEvent } from "./calendarApi";

/**
 * WP-0362 viewer block (VV-0362-POLICY-032, 041, TD-034; decision gallery-viewer; mock-up state viewer): the item's events from
 * sourcebook.item.get `events` (at most four): "Event: MMA red carpet (by date)" with "By date: uploaded 1 Dec 2025, the day after
 * this event", "Yes, this event" and "Not this event" while it is by date, and "Open event"; then When and Where. The block sits in
 * the viewer's scrolling facts panel, so the picture keeps its WP-0360 D1 height.
 */
type Saved = { eventId: string; text: string; ok: boolean; undo?: () => Promise<void> };

/** "Open event" asks the Sourcebook page (requestOpenEvent) to show the event's page on the Calendar tab. */
export function ViewerEvents({ itemId }: { itemId: string }) {
  const [state, setState] = useState<{ itemId: string; events: ItemEvent[] } | null>(null);
  const [tick, setTick] = useState(0);
  const [saved, setSaved] = useState<Saved | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let live = true;
    readSourcebookItem(itemId)
      .then((answer) => { if (live) setState({ itemId, events: Array.isArray(answer.events) ? answer.events.slice(0, 4) : [] }); })
      .catch(() => { if (live) setState({ itemId, events: [] }); });
    return () => { live = false; };
  }, [itemId, tick]);
  useEffect(() => { setSaved(null); }, [itemId]);
  const events = state?.itemId === itemId ? state.events : [];
  if (!events.length) return null;

  async function answer(event: ItemEvent, yes: boolean) {
    setBusy(true);
    try {
      const result = await setPlacement({ event_id: event.event_id, action: yes ? "confirm" : "reject", item_ids: [itemId] }, "viewer");
      const runId = result.run_id;
      setSaved({
        eventId: event.event_id, ok: true,
        text: yes ? `Saved: it sits on ${event.name}.` : `Saved: not ${event.name}; it is never placed there by date again.`,
        undo: runId ? async () => { await undoRun(runId, "viewer"); setTick((value) => value + 1); } : undefined,
      });
      setTick((value) => value + 1);
    } catch (error) {
      setSaved({ eventId: event.event_id, ok: false, text: toSourcebookError(error).message });
    } finally {
      setBusy(false);
    }
  }

  return <dl className="sb-facts sb-evfacts" data-testid="sb-viewer-events">
    {events.map((event, index) => {
      const n = index + 1;
      const byDate = event.state === "by_date";
      const place = placeText(event.venue, event.city);
      return <div key={event.event_id} className="sb-fact sb-evblock" data-testid="sb-viewer-event">
        <dt>Event</dt>
        <dd>
          <span className="sb-evname-v">{event.name}</span> <span className="sb-muted-dark">{kindWord(event.kind)}</span>{byDate ? <span className="sb-bdv"> (by date)</span> : null}
          {byDate && event.basis_text ? <div className="sb-bdbasis">By date: {event.basis_text}</div> : null}
          <div className="sb-evacts">
            {byDate ? <>
              <button type="button" disabled={busy} data-agent-action-id={nthId(SB_IDS.viewerEventYes, n)} data-agent-effect-class="reversible_state_change" onClick={() => void answer(event, true)}>Yes, this event</button>
              <button type="button" disabled={busy} data-agent-action-id={nthId(SB_IDS.viewerEventNo, n)} data-agent-effect-class="reversible_state_change" onClick={() => void answer(event, false)}>Not this event</button>
            </> : null}
            <button type="button" className="sb-linkbtn" data-agent-action-id={nthId(SB_IDS.viewerEvent, n)} data-agent-effect-class="read_only" onClick={() => requestOpenEvent(event.event_id)}>Open event</button>
          </div>
          {saved?.eventId === event.event_id ? <span className={saved.ok ? "sb-savestate" : "sb-saveerror"} role={saved.ok ? "status" : "alert"}>{saved.text}
            {saved.undo ? <> <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.viewerEventUndo} data-agent-effect-class="reversible_state_change"
              onClick={() => { const undo = saved.undo; setSaved(null); void undo?.(); }}>Undo</button></> : null}</span> : null}
        </dd>
        <dt>When</dt><dd>{event.day_text}{event.time_text ? ` · ${event.time_text}` : ""}</dd>
        {place ? <><dt>Where</dt><dd>{place}</dd></> : null}
      </div>;
    })}
  </dl>;
}
