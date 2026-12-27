import { JobRequirements, type RequirementTask } from "./JobRequirements";
import { useEffect, useState } from "react";
import { SourceCount } from "./DepthMark";
import { kindWord, readCalendarPage, readEvent, requestOpenEvent, todayOf, type PageCursor } from "./calendarApi";
import { sourcebookInvoke, toSourcebookError } from "./sourcebookApi";

type Branch = {
  branch: string; site_key?: string; link?: string; account?: string; query?: string; locale?: string; market?: string;
  status: string; state?: string; calls: number; pages: number; pictures_new: number; pictures_known: number;
  claimed_by?: string; expires_at_ms?: number;
  last_outcome?: string; next_action?: string; note?: string; evidence?: string; page?: string; continuation?: string;
};
type Report = { total: number; open: number; accepted_originals: number; rows: Branch[]; next_cursor: string | null };
type Choice = { event_id: string; day_text: string; name: string };
export type ResearchPosition = { event: string; pages: string[]; choice?: Choice };
type TimelineEntry = {
  source_count?: number; event_id: string | null; name: string; day_text: string | null; kind: string; career_phase: string | null;
  timeline_state: string; evidence_url: string | null; published_on: string | null;
  group_only: boolean; markets: string[]; next_action: string;
};
type Timeline = { rows: TimelineEntry[]; next_cursor: string | null };
export function SubjectDig({ subjectId, position, onPosition, task }: {
  subjectId: string; position?: ResearchPosition; onPosition?: (next: ResearchPosition) => void; task?: RequirementTask;
}) {
  const [local, setLocal] = useState<ResearchPosition>({ event: "", pages: [] });
  const current = position ?? local;
  const { event, pages, choice } = current;
  const navigate = onPosition ?? setLocal;
  const [events, setEvents] = useState<Choice[]>([]);
  const [next, setNext] = useState<PageCursor | null>(null);
  const [cursor, setCursor] = useState<PageCursor | null>(null);
  const [error, setError] = useState("");
  const [refresh, setRefresh] = useState(0);

  useEffect(() => {
    let active = true;
    setNext(null);
    setError("");
    readCalendarPage({ subject_id: subjectId, show_all: true, today: todayOf(), cursor, limit: 50 })
      .then(({ rows, next }) => {
        if (!active) return;
        const choices = rows.map(({ event_id, day_text, name }) => ({ event_id, day_text, name }));
        setEvents(previous => cursor ? [...new Map([...previous, ...choices].map(item => [item.event_id, item])).values()] : choices);
        setNext(next);
      })
      .catch(reason => { if (active) setError(toSourcebookError(reason).message); });
    return () => { active = false; };
  }, [subjectId, cursor, refresh]);

  return <section aria-label="Sources and leads">
    <div className="sb-subject-row">
      <label htmlFor="sb-dig-event">Research for</label>
      <select id="sb-dig-event" value={event} onChange={e => {
        const id = e.currentTarget.value;
        navigate({ event: id, pages: [], choice: events.find(row => row.event_id === id) });
      }}
        data-agent-action-id="sb-dig-event" data-agent-input-kind="select" data-agent-effect-class="read_only">
        <option value="">Subject and group sources</option>
        <option value="timeline">Timeline and gaps</option>
        {choice && !events.some(row => row.event_id === choice.event_id) &&
          <option value={choice.event_id}>{choice.day_text} · {choice.name}</option>}
        {events.map(row => <option key={row.event_id} value={row.event_id}>{row.day_text} · {row.name}</option>)}
      </select>
      {next && <button type="button" data-agent-action-id="sb-dig-more-events" data-agent-effect-class="read_only" onClick={() => setCursor(next)}>More events</button>}
      {position && choice && <button type="button" data-agent-action-id={`sb-task-calendar-${choice.event_id}`} data-agent-effect-class="read_only"
        onClick={() => requestOpenEvent(choice.event_id)}>Open in Calendar</button>}
      <button type="button" disabled={task?.saving} data-agent-action-id="sb-dig-refresh" data-agent-effect-class="read_only"
        onClick={() => setRefresh(n => n + 1)}>Refresh report</button>
      {error && <span role="alert">Could not load events. {error}</span>}
    </div>
    <JobRequirements key={subjectId + ":" + refresh} subjectId={subjectId} showEmpty={!!position} task={task}
      onSources={() => navigate({ event: "", pages: [] })} />
    <BranchReport key={subjectId + ":" + event + ":" + refresh} subjectId={subjectId} event={event}
      pages={pages} setPages={next => navigate({ ...current, pages: next })}
      onResearch={position ? row => navigate({ event: row.event_id, choice: row, pages: [] }) : undefined} />
  </section>;
}

function BranchReport({ subjectId, event, pages, setPages, onResearch }: {
  subjectId: string; event: string; pages: string[]; setPages: (pages: string[]) => void; onResearch?: (row: Choice) => void;
}) {
  const [sourceCount, setSourceCount] = useState<number>();
  useEffect(() => {
    if (!event || event === "timeline") return;
    let active = true;
    readEvent(event).then(row => { if (active) setSourceCount(row.source_count); })
      .catch(() => { if (active) setSourceCount(undefined); });
    return () => { active = false; };
  }, [event]);
  const [report, setReport] = useState<Report | Timeline | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    setReport(null);
    setError("");
    const input = { subject_id: subjectId, limit: 25, cursor: pages[pages.length - 1] ?? null };
    const request = event === "timeline"
      ? sourcebookInvoke<Timeline>("sourcebook.calendar.resolve", input)
      : sourcebookInvoke<Report>("sourcebook.dig.report", { ...input, event_id: event || null });
    request.then(reply => { if (active) setReport(reply); })
      .catch(reason => { if (active) setError(toSourcebookError(reason).message); });
    return () => { active = false; };
  }, [subjectId, event, pages]);

  if (error) return <p role="alert">{error}</p>;
  if (!report) return <p role="status">Reading sources…</p>;
  const { next_cursor } = report;
  return <>
    <div className="sb-subject-row">
      <SourceCount count={sourceCount} />
      <span role="status">{"total" in report
        ? `${report.open} open lead${report.open === 1 ? "" : "s"} · ${report.accepted_originals} accepted original${report.accepted_originals === 1 ? "" : "s"}`
        : "Timeline and gaps"}</span>
      {(pages.length > 0 || next_cursor) && <>
        <button type="button" disabled={!pages.length} data-agent-action-id="sb-dig-prev" data-agent-effect-class="read_only" onClick={() => setPages(pages.slice(0, -1))}>Previous</button>
        <span>Page {pages.length + 1}</span>
        <button type="button" disabled={!next_cursor} data-agent-action-id="sb-dig-next" data-agent-effect-class="read_only" onClick={() => next_cursor && setPages([...pages, next_cursor])}>Next</button>
      </>}
    </div>
    {!("total" in report) ? <TimelineRows rows={report.rows} onResearch={onResearch} /> :
      !report.rows.length ? <p>No leads here. Choose another event or add a source.</p> :
      <table className="sb-tagtable sb-srctable" aria-label="Research leads" style={{ overflowWrap: "anywhere" }}>
        <thead><tr>{["Source or query", "State", "Activity", "Evidence and next action"].map(title => <th key={title} scope="col">{title}</th>)}</tr></thead>
        <tbody>{report.rows.map(row => <tr key={row.branch}>
          <td><strong>{[row.site_key, row.account, row.market, row.locale].filter(Boolean).join(" · ") || row.branch}</strong>
            <div dir="auto">{row.query}</div><span className="sb-mono">{row.page || row.link}</span></td>
          <td data-label="State">{(row.state || row.status).replace(/_/g, " ")}
            {row.claimed_by && row.expires_at_ms != null && row.expires_at_ms > Date.now() &&
              <div>Claimed by {row.claimed_by} until {new Date(row.expires_at_ms).toLocaleString()}</div>}
            {row.last_outcome && <div>Last result · {row.last_outcome.replace(/_/g, " ")}</div>}</td>
          <td data-label="Activity">{row.calls} calls · {row.pages} pages<br />{row.pictures_new} new · {row.pictures_known} known</td>
          <td data-label="Evidence and next action">{row.evidence}
            <div>{row.note}</div>{!row.state && <><div>{row.next_action}</div><span className="sb-mono">{row.continuation}</span></>}</td>
        </tr>)}</tbody>
      </table>}
  </>;
}

function TimelineRows({ rows, onResearch }: { rows: TimelineEntry[]; onResearch?: (row: Choice) => void }) {
  if (!rows.length) return <p>No events or undated leads recorded yet.</p>;
  return <table className="sb-tagtable sb-srctable" aria-label="Timeline and gaps" style={{ overflowWrap: "anywhere" }}>
    <thead><tr>{["Event or lead", "State", "Evidence", "Markets and next action"].map(title => <th key={title} scope="col">{title}</th>)}</tr></thead>
    <tbody>{rows.map((row, i) => <tr key={row.event_id ?? i}>
      <td><strong>{row.day_text || "Undated"}</strong><div dir="auto">{row.name}</div>
        {[kindWord(row.kind), row.career_phase].filter(Boolean).join(" · ")}
        {onResearch && row.event_id && <div>
          <button type="button" className="sb-linkbtn" data-agent-action-id={`sb-task-research-${row.event_id}`} data-agent-effect-class="read_only"
            onClick={() => onResearch({ event_id: row.event_id!, day_text: row.day_text ?? "Undated", name: row.name })}>View research</button>
          <button type="button" className="sb-linkbtn" data-agent-action-id={`sb-task-calendar-${row.event_id}`} data-agent-effect-class="read_only"
            onClick={() => requestOpenEvent(row.event_id!)}>Open in Calendar</button>
        </div>}</td>
      <td data-label="State">{row.timeline_state} <SourceCount count={row.source_count} />
        {row.group_only && <div>Group only · individual attendance unknown</div>}</td>
      <td data-label="Evidence">{row.published_on && <div>Published {row.published_on}</div>}
        <span className="sb-mono">{row.evidence_url || "No link recorded"}</span></td>
      <td data-label="Markets and next action">{row.markets.join(" · ")}<div>{row.next_action}</div></td>
    </tr>)}</tbody>
  </table>;
}
