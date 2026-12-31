import { ResearchLeads, type ResearchLead } from "./ResearchLeads";
import { JobRequirements, type RequirementTask } from "./JobRequirements";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { SourceCount } from "./DepthMark";
import { isOneLink, kindWord, readCalendarPage, readEvent, requestOpenEvent, todayOf, type PageCursor, type WhenPair } from "./calendarApi";
import { sourcebookInvoke, toSourcebookError } from "./sourcebookApi";

type Report = { total: number; open: number; accepted_originals: number; rows: ResearchLead[]; next_cursor: string | null };
type Choice = { event_id: string; day_text: string; name: string };
type TimelinePosition = { pages: string[]; selected?: string; expanded?: string; scrollTop?: number; anchor?: { action: string; top: number } };
export type ResearchPosition = { event: string; pages: string[]; choice?: Choice; timeline?: TimelinePosition };
type LocalVideoEvidence = {
  evidence_id: string; video_id: string; video_title?: string | null; offset_ms?: number | null;
  evidence_url?: string | null; evidence_note?: string | null; published_on?: string | null;
  next_action?: string | null; depicted_when?: WhenPair | null;
  depicted_place?: { city?: string | null; venue?: string | null; precision: string } | null;
  state: "linked" | "unresolved"; actor?: string;
};
type TimelineEntry = {
  media_count?: number | null; civil_day?: string | null; precision?: string | null; time_text?: string | null; zone?: string | null;
  source_count?: number; event_id: string | null; name: string; day_text: string | null; kind: string; career_phase: string | null;
  timeline_state: string; evidence_url: string | null; published_on: string | null;
  group_only: boolean; markets: string[]; next_action: string;
  video_evidence?: LocalVideoEvidence[];
};
type Timeline = { rows: TimelineEntry[]; next_cursor: string | null };
export function SubjectDig({ taskLabels, subjectId, position, onPosition, task }: {
  taskLabels?: ReadonlyMap<string, string>; subjectId: string; position?: ResearchPosition; onPosition?: (next: ResearchPosition) => void; task?: RequirementTask;
}) {
  const [local, setLocal] = useState<ResearchPosition>({ event: "", pages: [] });
  const current = position ?? local;
  const { event, pages, choice } = current;
  const navigate = onPosition ?? setLocal;
  const timeline = current.timeline;
  const back = () => navigate({ event: "timeline", pages: timeline?.pages ?? [], timeline });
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
        if (id === "timeline") back();
        else navigate({ event: id, pages: [], choice: events.find(row => row.event_id === id), timeline });
      }}
        data-agent-action-id="sb-dig-event" data-agent-input-kind="select" data-agent-effect-class="read_only">
        <option value="">Subject and group sources</option>
        <option value="timeline">Timeline and gaps</option>
        {choice && !events.some(row => row.event_id === choice.event_id) &&
          <option value={choice.event_id}>{choice.day_text} · {choice.name}</option>}
        {events.map(row => <option key={row.event_id} value={row.event_id}>{row.day_text} · {row.name}</option>)}
      </select>
      {position && event !== "timeline" && <button type="button" data-agent-action-id="sb-task-timeline" data-agent-effect-class="read_only"
        onClick={back}>Back to timeline</button>}
      {next && <button type="button" data-agent-action-id="sb-dig-more-events" data-agent-effect-class="read_only" onClick={() => setCursor(next)}>More events</button>}
      {position && choice && <button type="button" data-agent-action-id={`sb-task-calendar-${choice.event_id}`} data-agent-effect-class="read_only"
        onClick={() => requestOpenEvent(choice.event_id)}>Open in Calendar</button>}
      <button type="button" disabled={task?.saving} data-agent-action-id="sb-dig-refresh" data-agent-effect-class="read_only"
        onClick={() => setRefresh(n => n + 1)}>Refresh report</button>
      {error && <span role="alert">Could not load events. {error}</span>}
    </div>
    <JobRequirements key={subjectId + ":" + refresh} subjectId={subjectId} showEmpty={!!position} task={task}
      onSources={() => navigate({ event: "", pages: [], timeline })} />
    <BranchReport taskLabels={taskLabels} key={subjectId + ":" + event + ":" + refresh} subjectId={subjectId} event={event}
      pages={pages} setPages={next => navigate({ ...current, pages: next, timeline: event === "timeline" ? { pages: next } : timeline })}
      bookmark={timeline} onNavigate={position ? (bookmark, row) => navigate(row
        ? { event: row.event_id, choice: row, pages: [], timeline: bookmark }
        : { ...current, timeline: bookmark }) : undefined} />
  </section>;
}

type TimelineNavigation = { bookmark?: TimelinePosition; onNavigate?: (position: TimelinePosition, research?: Choice) => void };

function safeEvidenceLink(link?: string | null): link is string {
  return !!link && isOneLink(link) && !new URL(link).username && !new URL(link).password;
}

function TimelineVideo({ video, showTitle }: { video: LocalVideoEvidence; showTitle: boolean }) {
  const [failed, setFailed] = useState(false);
  const when = video.depicted_when;
  const place = video.depicted_place;
  const link = video.evidence_url?.trim();
  return <div className="sb-timeline-video">
    <strong>{video.state === "linked" ? "Linked local video" : "Unresolved local video"}</strong>
    {showTitle && video.video_title && <div dir="auto">{video.video_title}</div>}
    <span className="sb-mono">Library video ID {video.video_id}</span>
    {video.offset_ms != null && <div>Playback offset {video.offset_ms} ms</div>}
    <div>Depicted date {when ? `${[when.start.value, when.end?.value].filter(Boolean).join(" – ")} (${when.start.precision})` : "unknown"}</div>
    <div>Depicted place {place ? `${[place.venue, place.city].filter(Boolean).join(", ")} (${place.precision})` : "unknown"}</div>
    {video.published_on && <div>Uploaded {video.published_on}</div>}
    {video.actor && <div>Recorded by {video.actor}</div>}
    {video.evidence_note && <div dir="auto">{video.evidence_note}</div>}
    {safeEvidenceLink(link) ? <button type="button" className="sb-linkbtn"
      data-agent-action-id={`sb-task-video-evidence-${video.evidence_id}`} data-agent-effect-class="external_open"
      onClick={() => { setFailed(false); void openUrl(link).catch(() => setFailed(true)); }}>Open video evidence · {link}</button>
      : link && <span className="sb-mono">{link}</span>}
    {failed && <span role="alert">Could not open this link.</span>}
    {video.next_action && <div dir="auto">{video.next_action}</div>}
  </div>;
}

function BranchReport({ taskLabels, subjectId, event, pages, setPages, bookmark, onNavigate }: TimelineNavigation & {
  taskLabels?: ReadonlyMap<string, string>; subjectId: string; event: string; pages: string[]; setPages: (pages: string[]) => void;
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
    {!("total" in report) ? <TimelineRows rows={report.rows} pages={pages} bookmark={bookmark} onNavigate={onNavigate} /> :
      !report.rows.length ? <p>No leads here. Choose another event or add a source.</p> :
      <ResearchLeads taskLabels={taskLabels} rows={report.rows} />}
  </>;
}

function TimelineRows({ rows, pages, bookmark, onNavigate }: TimelineNavigation & { rows: TimelineEntry[]; pages: string[] }) {
  const table = useRef<HTMLTableElement>(null);
  const [failure, setFailure] = useState("");
  const [restore] = useState(bookmark);
  useLayoutEffect(() => {
    const area = table.current?.closest<HTMLElement>(".sb-research");
    const section = table.current?.closest("section");
    if (restore?.scrollTop == null || !area || !section) return;
    const { anchor, scrollTop } = restore;
    const control = Array.from(table.current!.querySelectorAll("button")).find(button => button.dataset.agentActionId === anchor?.action);
    const align = () => {
      area.scrollTop = anchor && control?.isConnected
        ? area.scrollTop + control.getBoundingClientRect().top - area.getBoundingClientRect().top - anchor.top
        : scrollTop;
    };
    align();
    if (!window.ResizeObserver) return;
    // The brief can arrive after the timeline, changing the space above the selected event.
    const observer = new window.ResizeObserver(align);
    observer.observe(section);
    const stop = () => observer.disconnect();
    const inputs = ["wheel", "pointerdown", "keydown", "touchstart"];
    inputs.forEach(name => area.addEventListener(name, stop));
    return () => {
      stop();
      inputs.forEach(name => area.removeEventListener(name, stop));
    };
  }, [restore]);

  function open(button: HTMLButtonElement, row: TimelineEntry, action: "research" | "calendar" | "media") {
    if (!row.event_id) return;
    const area = table.current?.closest(".sb-research");
    const rect = button.getBoundingClientRect();
    const anchor = area && rect.height ? { action: button.dataset.agentActionId!, top: rect.top - area.getBoundingClientRect().top } : undefined;
    onNavigate?.({ pages, selected: row.event_id, expanded: bookmark?.expanded, scrollTop: area?.scrollTop, anchor }, action === "research"
      ? { event_id: row.event_id, day_text: row.day_text ?? "Undated", name: row.name } : undefined);
    if (action !== "research") requestOpenEvent(row.event_id, action === "media");
  }

  if (!rows.length) return <p>No events or undated leads recorded yet.</p>;
  return <table ref={table} className="sb-tagtable sb-timeline" aria-label="Timeline and gaps">
    {rows.map((row, i) => {
      const id = row.event_id;
      const date = row.civil_day || row.day_text || "Undated";
      const heading = !row.civil_day || row.civil_day !== rows[i - 1]?.civil_day;
      const expanded = !onNavigate || !id || bookmark?.expanded === id;
      const videos = row.video_evidence ?? [];
      const standaloneVideo = row.kind === "video" && videos.length > 0;
      const kind = row.kind === "social_post" ? "Social post" : row.kind === "video" ? "Local video" : kindWord(row.kind);
      const evidence = row.evidence_url?.trim();
      const next = row.next_action === "Check dig-report for reopened branches and missing markets"
        ? "View research to revisit leads and markets." : row.next_action;
      return <tbody key={id ?? videos[0]?.evidence_id ?? i} className={id && bookmark?.selected === id ? "sb-timeline-selected" : undefined}>
        <tr>
          <td>
            {heading && <strong className="sb-timeline-date">{date}</strong>}
            <div dir="auto" className="sb-timeline-title">{row.name}</div>
            {[kind, row.career_phase, row.time_text || row.zone].filter(Boolean).join(" · ")}
            {!standaloneVideo && row.published_on && <div>Published {row.published_on}</div>}
          </td>
          <td>
            {row.timeline_state} <SourceCount count={row.source_count} />
            {row.group_only && <div>Group only · individual attendance unknown</div>}
            {row.media_count === 0 && <div>No media</div>}
            {id && videos.length > 0 && <div>{videos.length} linked local {videos.length === 1 ? "video" : "videos"}</div>}
            {id && onNavigate && !!row.media_count && <div><button type="button" className="sb-linkbtn"
              data-agent-action-id={`sb-task-media-${id}`} data-agent-effect-class="read_only"
              onClick={event => open(event.currentTarget, row, "media")}>View media ({row.media_count})</button></div>}
          </td>
          {onNavigate && id && <td><div className="sb-timeline-actions">
            <button type="button" className="sb-linkbtn" data-agent-action-id={`sb-task-research-${id}`} data-agent-effect-class="read_only"
              onClick={event => open(event.currentTarget, row, "research")}>View research</button>
            <button type="button" className="sb-linkbtn" data-agent-action-id={`sb-task-calendar-${id}`} data-agent-effect-class="read_only"
              onClick={event => open(event.currentTarget, row, "calendar")}>Open in Calendar</button>
            <button type="button" className="sb-linkbtn" aria-expanded={expanded} data-agent-action-id={`sb-task-details-${id}`} data-agent-effect-class="read_only"
              onClick={() => { setFailure(""); onNavigate({ pages, selected: id, expanded: expanded ? undefined : id }); }}>
              {expanded ? "Hide details" : "Evidence and next steps"}</button>
          </div></td>}
        </tr>
        {expanded && <tr><td colSpan={3}>
          {!standaloneVideo && <>
            <div>{row.markets.join(" · ")}</div>
            <div>{next}</div>
            {id && safeEvidenceLink(evidence)
              ? <button type="button" className="sb-linkbtn" data-agent-action-id={`sb-task-evidence-${id}`} data-agent-effect-class="external_open"
                onClick={() => void openUrl(evidence).catch(() => setFailure(id))}>Open evidence · {evidence}</button>
              : (evidence || videos.length === 0) && <span className="sb-mono">{evidence || "No link recorded"}</span>}
            {id && failure === id && <span role="alert">Could not open this link.</span>}
          </>}
          {videos.map(video => <TimelineVideo key={video.evidence_id} video={video} showTitle={!standaloneVideo} />)}
        </td></tr>}
      </tbody>;
    })}
  </table>;
}
