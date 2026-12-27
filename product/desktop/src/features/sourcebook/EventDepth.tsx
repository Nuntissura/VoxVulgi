import { useEffect, useRef, useState, type ReactNode } from "react";
import { SB_IDS } from "./galleryModel";
import { toSourcebookError } from "./sourcebookApi";
import { calendarClock, localClockText, localDayText, todayOf, type CalendarClock } from "./calendarApi";
import { SourceCount } from "./DepthMark";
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

export function EventDepth({ sourceCount, eventId, readKey, clock = calendarClock(), pollMs = RUN_POLL_MS }: { sourceCount?: number; eventId: string; readKey: string; clock?: CalendarClock; pollMs?: number }) {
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
  const section = (body?: ReactNode) => <section className="sb-evsec sb-evdepth" aria-label="Sources" data-testid="sb-event-depth">
    <h3>{sourceCount == null ? "Sources" : <SourceCount count={sourceCount} />}</h3>
    <p>For links and leads, open Subjects → Sources and leads and select this event.</p>
    {body}
  </section>;
  if (!answer || answer.event_id !== eventId || answer.upcoming) return sourceCount == null ? null : section();
  const check = <button type="button" disabled={runId !== null} aria-busy={runId !== null} data-agent-action-id={SB_IDS.eventDepthCheck} data-agent-effect-class="reversible_state_change"
    onClick={() => void checkAgain()}>{SOURCE_WORDS.check_again}</button>;
  const notice = say ? <span className="sb-say sb-say-warn" role="status" data-testid="sb-event-depth-say">{say}</span> : null;
  if (!answer.depth || !answer.colour) {
    return section(<div className="sb-evdline"><span>Subscriptions have not been checked.</span>{check}{notice}</div>);
  }
  const asOf = answer.as_of_ms ? asOfText(`${localDayText(answer.as_of_ms, clock)}, ${localClockText(answer.as_of_ms, clock)}`) : "";
  return section(<>
    <div className="sb-evdline">
      <strong>Subscription checks</strong>
      {asOf ? <span className="sb-evdasof">{asOf}</span> : null}
      {check}{notice}
    </div>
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
    <td><span>{sourceStateText(source)}</span></td>
    <td>{sentenceText(out ? "out_of_reach" : source.reason, source.a, source.b)}</td>
  </tr>;
}
