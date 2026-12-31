import { useState } from "react";

type Observation = {
  alias?: string; criterion?: string; revisit?: boolean; site_key?: string; link?: string; account?: string; query?: string; locale?: string; market?: string;
  actor?: string; updated_at_ms?: number; task_id?: string; status?: string; state?: string;
  claimed_by?: string; expires_at_ms?: number; revision?: number; rev?: number;
  next_action?: string; note?: string; evidence?: string; page?: string; continuation?: string;
  activity?: "planned" | "source" | "visit" | "external" | "blocked" | "review";
  attempt?: "results" | "no_results" | "blocked" | "unsupported" | "review_gap";
  provider?: string;
  reported_by?: string;
  reported_at_ms?: number;
};
type Note = { actor?: string; at_ms?: number; evidence: string };
type Visit = {
  actor?: string; at_ms?: number; kind: string; outcome?: string; page_key?: string; site_key?: string;
  pictures_new?: number; pictures_known?: number;
};
export type ResearchLead = Observation & {
  branch: string; calls: number; pages: number; pictures_new: number; pictures_known: number;
  last_outcome?: string; wait_until_ms?: number; history?: Observation[]; visits?: Visit[]; answer_evidence?: Note[];
};

const outcomes: Record<string, string> = {
  unsearched: "Untried",
  open: "Open",
  blocked: "Blocked",
  provider_unavailable: "Provider unavailable",
  budget_stop: "Budget limit reached",
  nothing_new: "No new images",
  duplicate_saturated: "Only duplicates found",
  thumbnails_only: "Only thumbnails found",
  wrong_or_noisy: "Unrelated results",
  yielded: "New images found",
  closed: "Previous attempt recorded",
  results: "Results reported",
  no_results: "No results",
  unsupported: "Unsupported provider or method",
  review_gap: "Coverage gap",
};
const activities: Record<NonNullable<Observation["activity"]>, string> = {
  planned: "Planned query",
  source: "Source reference",
  visit: "App visit",
  external: "External attempt reported by agent",
  blocked: "Blocked attempt",
  review: "Review finding",
};
const attemptActivity = {
  results: "external", no_results: "external", blocked: "blocked", unsupported: "blocked", review_gap: "review",
} as const;
const words = (value?: string) => value ? outcomes[value] ?? value.replace(/_/g, " ") : "No result recorded";
const result = (row: Observation) => row.state ? `Previous attempt · ${words(row.state)}` : words(row.status);
const source = (row: Observation) => [...new Set([row.provider, row.site_key, row.account, row.market, row.locale].filter(Boolean))].join(" · ");

function LeadActivity({ row }: { row: Observation }) {
  let activity = row.activity;
  if (!activity && row.attempt) activity = attemptActivity[row.attempt];
  if (!activity && row.status === "provider_unavailable") activity = "blocked";
  if (!activity && row.query && row.status === "unsearched") activity = "planned";
  if (!activity) return null;
  return <>
    <div>{activities[activity]}{row.attempt && ` · ${words(row.attempt)}`}</div>
    {row.reported_by && <div>Reported by {stamp(row.reported_by, row.reported_at_ms)}</div>}
  </>;
}

function stamp(actor?: string, at?: number) {
  return [actor, at != null ? new Date(at).toLocaleString() : null].filter(Boolean).join(" · ");
}

function NextStep({ row }: { row: Observation }) {
  return <>
    {row.evidence && <div dir="auto">{row.evidence}</div>}
    {row.note && <div dir="auto">{row.note}</div>}
    {row.next_action && <div dir="auto">{row.next_action}</div>}
    {row.continuation && <div>Continue from <span className="sb-mono">{row.continuation}</span></div>}
  </>;
}

type Labels = { taskLabels?: ReadonlyMap<string, string> };

function LeadHistory({ row, taskLabels }: Labels & { row: ResearchLead }) {
  const versions = [row, ...(row.history ?? []).slice().reverse()];
  const visits = row.visits ?? [];
  const answers = row.answer_evidence ?? [];
  return <section aria-label="Research history" className="sb-lead-history">
    <strong>Research history</strong>
    <ol>
      {versions.map((item, index) => <li key={index}>
        <strong>{index === 0 ? "Current" : "Earlier"} · {result(item)}</strong>
        <LeadActivity row={item} />
        <div>{[stamp(item.actor, item.updated_at_ms), item.revisit && "Revisit", item.task_id && (taskLabels?.get(item.task_id) ?? "Task ID · " + item.task_id)].filter(Boolean).join(" · ")}</div>
        <div>{source(item)}</div>
        <div dir="auto">{item.query}</div>
        <div dir="auto">{[item.alias, item.criterion].filter(Boolean).join(" · ")}</div>
        <div className="sb-mono">{item.page || item.link}</div>
        {item.claimed_by && <div>Claim recorded for {stamp(item.claimed_by)}{item.expires_at_ms && ` until ${stamp(undefined, item.expires_at_ms)}`}</div>}
        <NextStep row={item} />
      </li>)}
    </ol>
    {answers.length > 0 && <>
      <strong>Evidence from agents</strong>
      <ol>{answers.map((answer, index) => <li key={index}>
        {stamp(answer.actor, answer.at_ms)}<div dir="auto">{answer.evidence}</div>
      </li>)}</ol>
    </>}
    {visits.length > 0 && <>
      <strong>Visits</strong>
      <ol>{visits.map((visit, index) => <li key={index}>
        <div>{[stamp(visit.actor, visit.at_ms), visit.site_key, visit.kind, words(visit.outcome)].filter(Boolean).join(" · ")}</div>
        {visit.page_key && <div className="sb-mono">{visit.page_key}</div>}
        {visit.pictures_new != null && visit.pictures_known != null && <div>{visit.pictures_new} new · {visit.pictures_known} known</div>}
      </li>)}</ol>
    </>}
  </section>;
}

export function ResearchLeads({ rows, taskLabels }: Labels & { rows: ResearchLead[] }) {
  const [expanded, setExpanded] = useState<string>();
  const now = Date.now();
  return <table className="sb-tagtable sb-srctable" aria-label="Research leads" style={{ overflowWrap: "anywhere" }}>
    <thead><tr>{["Source or query", "State", "Activity", "Evidence and next action"].map(title => <th key={title} scope="col">{title}</th>)}</tr></thead>
    {rows.map((row, index) => {
      const open = expanded === row.branch;
      const id = /^[a-z0-9._-]{1,108}$/.test(row.branch) ? "sb-dig-history-" + row.branch : "sb-dig-other-history-" + index;
      return <tbody key={row.branch}>
        <tr>
          <td><strong>{source(row) || row.branch}</strong>
            <div dir="auto">{row.query}</div><span className="sb-mono">{row.page || row.link}</span></td>
          <td data-label="State">{result(row)}
            {row.claimed_by && row.expires_at_ms != null && row.expires_at_ms > now &&
              <div>Claimed by {row.claimed_by} until {stamp(undefined, row.expires_at_ms)}</div>}
            {row.wait_until_ms != null && row.wait_until_ms > now && <div>Wait until {stamp(undefined, row.wait_until_ms)}</div>}
            {row.last_outcome && <div>Last result · {words(row.last_outcome)}</div>}</td>
          <td data-label="Activity">{row.calls} call{row.calls === 1 ? "" : "s"} · {row.pages} page{row.pages === 1 ? "" : "s"}
            <div>{row.pictures_new} new · {row.pictures_known} known</div>
            <LeadActivity row={row} />
            <button type="button" className="sb-btn-small" aria-expanded={open} data-agent-action-id={id} data-agent-effect-class="read_only"
              onClick={() => setExpanded(open ? undefined : row.branch)}>{open ? "Hide history" : "History"}</button></td>
          <td data-label="Evidence and next action"><NextStep row={row} /></td>
        </tr>
        {open && <tr><td colSpan={4}><LeadHistory taskLabels={taskLabels} row={row} /></td></tr>}
      </tbody>;
    })}
  </table>;
}
