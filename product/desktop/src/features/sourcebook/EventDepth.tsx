import { useEffect, useRef, useState, type ReactNode } from "react";
import { SB_IDS } from "./galleryModel";
import { toSourcebookError } from "./sourcebookApi";
import { calendarClock, localClockText, localDayText, todayOf, type CalendarClock } from "./calendarApi";
import { DepthMark } from "./DepthMark";
import {
  SOURCE_WORDS,
  asOfText,
  depthServiceWord,
  followColourRun,
  moreSourcesText,
  readEventDepth,
  sentenceText,
  sourceStateText,
  startDepthCheck,
  type EventDepthAnswer,
  type SourceCellAnswer,
} from "./coloursApi";
import { RUN_POLL_MS } from "./sourcebookApi";

/**
 * WP-0363 event page section "How far VoxVulgi dug" (VV-0363-POLICY-011; TD-030; decision event-page; mock-up states event,
 * event-dug, event-reasons-*, event-upcoming, event-unmeasured): one read of sourcebook.depth.event at mount and after every save
 * of the event (`readKey` changes), the mark with its label, the reason's full sentence, "as of" the day and time VoxVulgi last
 * looked, Check again (starts sourcebook.depth.check for this event) and the table of known sources. Whenever the read answers a
 * run_id, and after Check again, the section follows that run with the existing run polling and reads once more when it ends.
 * A failed read draws nothing.
 */
const STATE_CLASS: Record<string, string> = { covered: "sb-evdst-covered", starts_after: "sb-evdst-after", open: "sb-evdst-open" };

export function EventDepth({ eventId, readKey, clock = calendarClock(), pollMs = RUN_POLL_MS }: { eventId: string; readKey: string; clock?: CalendarClock; pollMs?: number }) {
  const [loaded, setLoaded] = useState<{ key: string; answer: EventDepthAnswer | null }>({ key: "", answer: null });
  const [again, setAgain] = useState(0);
  const [runId, setRunId] = useState<string | null>(null);
  const [say, setSay] = useState<string | null>(null);
  const ended = useRef(new Set<string>());
  const key = `${eventId}|${readKey}|${again}`;

  useEffect(() => {
    let live = true;
    readEventDepth(eventId, todayOf(clock))
      .then((answer) => {
        if (!live) return;
        setLoaded({ key, answer });
        if (answer.run_id && !ended.current.has(answer.run_id)) setRunId(answer.run_id);
      })
      .catch(() => { if (live) setLoaded({ key, answer: null }); });
    return () => { live = false; };
  }, [key]);

  useEffect(() => {
    if (!runId) return;
    let live = true;
    const poll = followColourRun(runId, pollMs);
    void poll.finished.then((status) => {
      if (!live || !status) return;
      ended.current.add(runId);
      setRunId(null);
      setAgain((value) => value + 1);
    });
    return () => { live = false; poll.stop(); };
  }, [runId]);

  async function checkAgain() {
    setSay(null);
    try {
      const started = await startDepthCheck({ event_id: eventId });
      ended.current.delete(started.run_id);
      setRunId(started.run_id);
    } catch (error) {
      setSay(toSourcebookError(error).message);
    }
  }

  const answer = loaded.answer;
  if (!answer || answer.event_id !== eventId) return null;
  const title = <h3>{SOURCE_WORDS.section_title}</h3>;
  const section = (body: ReactNode) => <section className="sb-evsec sb-evdepth" aria-label={SOURCE_WORDS.section_title} data-testid="sb-event-depth">{title}{body}</section>;
  if (answer.upcoming) return section(<p>{SOURCE_WORDS.upcoming}</p>);
  const check = <button type="button" disabled={runId !== null} aria-busy={runId !== null} data-agent-action-id={SB_IDS.eventDepthCheck} data-agent-effect-class="reversible_state_change"
    onClick={() => void checkAgain()}>{SOURCE_WORDS.check_again}</button>;
  const notice = say ? <span className="sb-say sb-say-warn" role="status" data-testid="sb-event-depth-say">{say}</span> : null;
  if (!answer.depth || !answer.colour) {
    return section(<div className="sb-evdline"><span>{SOURCE_WORDS.not_measured_yet}</span>{check}{notice}</div>);
  }
  const asOf = answer.as_of_ms ? asOfText(`${localDayText(answer.as_of_ms, clock)}, ${localClockText(answer.as_of_ms, clock)}`) : "";
  return section(<>
    <div className="sb-evdline">
      <DepthMark depth={answer.depth} colour={answer.colour} reason={answer.colour_reason} />
      {asOf ? <span className="sb-evdasof">{asOf}</span> : null}
      {check}{notice}
    </div>
    <p data-testid="sb-event-depth-sentence">{sentenceText(answer.colour_reason, answer.depth.a, answer.depth.b, answer.depth)}</p>
    {answer.sources.length ? <table className="sb-evdtable" data-testid="sb-event-depth-sources">
      <colgroup><col className="sb-evdc1" /><col className="sb-evdc2" /><col className="sb-evdc3" /></colgroup>
      <thead><tr><th scope="col">Source</th><th scope="col">State</th><th scope="col">Why</th></tr></thead>
      <tbody>{answer.sources.map((source) => <SourceLine key={source.source_key} source={source} />)}</tbody>
    </table> : null}
    {answer.more_sources > 0 ? <p className="sb-evdmore">{moreSourcesText(answer.more_sources)}</p> : null}
  </>);
}

function SourceLine({ source }: { source: SourceCellAnswer }) {
  const out = source.group === "out_of_reach";
  return <tr className={out ? "sb-evd-oor" : undefined} data-source-key={source.source_key}>
    <td>{source.label || source.profile_link}<span className="sb-evdsvc">{depthServiceWord(source.service)}</span></td>
    <td><span className={out ? "sb-evdst-oor" : STATE_CLASS[source.state ?? ""] ?? "sb-evdst-open"}>{sourceStateText(source)}</span></td>
    <td>{sentenceText(out ? "out_of_reach" : source.reason, source.a, source.b)}</td>
  </tr>;
}
