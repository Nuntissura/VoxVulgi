import { sourcebookInvoke, sourcebookRequestId, sourcebookWrite, type SubjectSource } from "./sourcebookApi";
import { groupDigits } from "./galleryModel";
import { serviceWord } from "./subjectCatalog";

/**
 * WP-0373 MT-01 (VV-0373-POLICY-002 to 005): the subject page's part of the agent toolbox. Every call of
 * sourcebook.sources.list and sourcebook.source.add, their field names and the words of "Add a source…" and of the
 * other-sources list are in this file, so a renamed backend field is changed here only. Unlink of an added source is the
 * existing sourcebook.source.link (linkSources of sourcebookApi.ts) with the stored link, see unlinkEntry.
 */
export const SOURCES_LIST_COMMAND = "sourcebook.sources.list";
export const SOURCE_ADD_COMMAND = "sourcebook.source.add";

export type SourceVia = "subscription" | "old_job" | "agent" | "operator";
/** `state`: not_measured, read_to_end, not_read_to_end or out_of_reach. Never null; not shown on this page yet. */
export type SourceRead = { state: string; reason: string | null; as_of_ms: number | null };
/**
 * One row of sourcebook.sources.list. `service`: youtube, instagram, tiktok, image, x, site, page or video. `state`: listed or
 * out_of_reach. `link` is the stored link with its prefix ("site:https://host", "page:https://host/path", "video:https://…",
 * "youtube:@name", "x:@handle", "x:weibo/u/123"); shownLink gives the form the operator reads. With a subject id: `added_by`,
 * `added_at_ms` and `added_verified` say who added it to that subject (null for a subscription source; `added_verified` false:
 * a caller with the full key under a name it gave itself), `note` and `listing` are there (else absent) and `through_group` is
 * the id of the group that brings it. `listing` true: added through sourcebook.source.add only; sourcebook.subject.get does not
 * return it, and it changes no book, colour or count.
 */
export type ListedSource = {
  source_key: string; service: string; link: string; label: string; state: string; via: SourceVia | string; added_by: string | null; added_at_ms: number | null;
  added_verified?: boolean | null; note?: string | null; listing?: boolean; subjects: Array<{ subject_id: string; name: string }>; through_group: string | null;
  site_key: string | null; read: SourceRead;
};
export type SourcesListAnswer = { rows: ListedSource[]; next_cursor: string | null; elapsed_ms: number };
export type AddKind = "account" | "site" | "page" | "video";
/** `hint`: the backend's own sentence when it linked nothing (for bridge callers; the window shows its own words). */
export type SourceAddAnswer = { source_key: string; service: string; created: boolean; linked: boolean; state: string; site_key: string | null; hint?: string | null };

export const ADD_KINDS: ReadonlyArray<{ id: AddKind; label: string }> = [
  { id: "account", label: "Account" },
  { id: "site", label: "Site" },
  { id: "page", label: "Page" },
  { id: "video", label: "Video" },
];
export const MAX_NOTE_CHARS = 500;
/** Pages of sourcebook.sources.list one subject page reads at most; past them the list says there are more. */
export const MAX_LIST_PAGES = 20;
/** Services no subscription and no account has: a source of one never sits in the Sources table or the out-of-reach block. */
const LINK_ONLY_SERVICES = ["site", "page", "video"];
/** The actor of a save made in the window. */
const OPERATOR = "operator";

export const ADD_WORDS = {
  open: "Add a source…",
  title: "Add a source",
  kind: "Kind",
  link: "Link",
  note: "Note",
  note_hint: "optional",
  add: "Add",
  adding: "Adding…",
  cancel: "Cancel",
  added: "Added.",
  already: "Already listed.",
  already_note: "Already listed. The note was not changed.",
  known_subscription: "Already one of your subscriptions. Link it with \"Link a subscription…\".",
  known_old_job: "Already known from an old job. Link it with \"Link accounts from an old job…\".",
  unlink: "Unlink",
  hint: "Adding lists the link. Nothing is downloaded or requested.",
  other_title: "Added sources",
  other_head: "Added sources ({n})",
  group_title: "Through groups",
  group_head: "Through groups ({n})",
  listed_cell: "{n} · {m} added",
  by_operator: "added by you",
  by_agent: "added by agent {seat}",
  by_agent_unnamed: "added by an agent",
  by_full_key: "added with the full key as {name}",
  undo_other: "Undo listed another source than the one unlinked; check the list.",
  by_old_job: "from an old job",
  through: "through {group}",
  out_of_reach: "out of reach",
  more: "There are more sources than this list shows.",
  read_failed: "Could not read the added sources: {sentence}",
} as const;

/** sourcebook.subjects.list and sourcebook.subject.get rows: `sources` counts the measured sources, `sources_listed` the added ones (missing: 0). */
export type WithListed = { sources_listed?: number | null };
export const listedCount = (entry: WithListed | null | undefined): number => (Number.isFinite(entry?.sources_listed) && Number(entry?.sources_listed) > 0 ? Number(entry?.sources_listed) : 0);
/** The Sources cell of the Subjects table: "2", or "2 · 11 added" when the subject has added sources. */
export const sourcesCellText = (measured: number, listed: number): string =>
  (listed > 0 ? ADD_WORDS.listed_cell.replace("{n}", groupDigits(measured)).replace("{m}", groupDigits(listed)) : groupDigits(measured));

/** One page of a subject's sources (or of every source when subjectId is null). The cursor is the answer's own next_cursor. */
export const listSourcesPage = (subjectId: string | null, cursor: string | null = null, limit: number | null = null) =>
  sourcebookInvoke<SourcesListAnswer>(
    SOURCES_LIST_COMMAND,
    { ...(subjectId ? { subject_id: subjectId } : {}), ...(cursor ? { cursor } : {}), ...(limit ? { limit } : {}) },
    { requestId: sourcebookRequestId(SOURCES_LIST_COMMAND, "subjects") },
  );

/** Every source of one subject: the pages are followed by next_cursor, at most MAX_LIST_PAGES of them (`more` when cut there). */
export async function listSubjectSources(subjectId: string): Promise<{ rows: ListedSource[]; more: boolean }> {
  const rows: ListedSource[] = [];
  let cursor: string | null = null;
  for (let page = 0; page < MAX_LIST_PAGES; page += 1) {
    const answer: SourcesListAnswer = await listSourcesPage(subjectId, cursor);
    rows.push(...(answer.rows ?? []));
    cursor = answer.next_cursor ?? null;
    if (!cursor) return { rows, more: false };
  }
  return { rows, more: true };
}

/** One save with an operation id (BUSY is retried with the same id). The note is sent only when one was typed. */
export const addSource = (subjectId: string, link: string, kind: AddKind, note = "") =>
  sourcebookWrite<SourceAddAnswer>(SOURCE_ADD_COMMAND, { subject_id: subjectId, link, kind, ...(note.trim() ? { note } : {}) }, "subjects");

/**
 * What a save did. `added`: the source is new, or was not among this subject's sources when the page last read them.
 * `already`: it was. `known`: the link is an account VoxVulgi knows from a subscription or an old job; this call did not link it.
 */
export type AddOutcome = "added" | "already" | "known";
export function addOutcome(answer: Pick<SourceAddAnswer, "created" | "linked" | "source_key">, listedKeys: ReadonlySet<string> = new Set()): AddOutcome {
  if (!answer.linked) return "known";
  return answer.created || !listedKeys.has(answer.source_key) ? "added" : "already";
}
/** The sentence of a `known` outcome: an old job's account (service x) is linked from its own list, a subscription from Link a subscription…. */
export const knownText = (answer: Pick<SourceAddAnswer, "service">) => (answer.service === "x" ? ADD_WORDS.known_old_job : ADD_WORDS.known_subscription);

/** A source as the other-sources list draws it: a sources.list row, or a subject.get source that read did not list. `link` is the stored link. */
export type OtherSource = Pick<ListedSource, "source_key" | "service" | "link" | "label" | "state" | "through_group"> & {
  note: string | null; via: string | null; added_by: string | null; added_verified: boolean | null; listing: boolean | null; subjects: ListedSource["subjects"];
};

/** The stored link as the operator reads it: without its service prefix ("site:https://host" -> "https://host", "youtube:@name" -> "@name"). */
export const shownLink = (source: { service: string; link: string }) => (source.link.startsWith(`${source.service}:`) ? source.link.slice(source.service.length + 1) : source.link);

/** The label when it says more than the link does: not the stored link, not the shown link, not a site, page or video link without its scheme. */
export function shownLabel(source: { service: string; link: string; label: string }): string {
  const label = (source.label ?? "").trim();
  const shown = shownLink(source);
  if (!label || label === source.link || label === shown) return "";
  if (LINK_ONLY_SERVICES.includes(source.service) && shown.replace(/^https?:\/\//, "").startsWith(label)) return "";
  return label;
}

/** The name a status sentence gives a source ("Unlinked https://kpopping.com."): its label, else its shown link. */
export const sourceTitle = (source: { service: string; link: string; label: string }) => shownLabel(source) || shownLink(source);

/** The profile link entry sourcebook.source.link takes to unlink a source: its service and its stored link. */
export const unlinkEntry = (source: { service: string; link: string }) => ({ service: source.service, profile_link: source.link });

/**
 * The kind and link that add a listing again (Undo of its Unlink; the backend puts the same row back with who added it, when and
 * its note): a site, page or video by its own link, an account by the link of its stored form. Null for a stored form no link
 * is known to give back (it then has no Undo).
 */
export function readdInput(source: { service: string; link: string }): { kind: AddKind; link: string } | null {
  const rest = shownLink(source);
  if (LINK_ONLY_SERVICES.includes(source.service)) return { kind: source.service as AddKind, link: rest };
  const account = (link: string) => ({ kind: "account" as AddKind, link });
  if (!rest || rest === source.link || rest.startsWith("raw:")) return null;
  switch (source.service) {
    case "youtube":
      if (rest.startsWith("playlist/")) return account(`https://www.youtube.com/playlist?list=${rest.slice("playlist/".length)}`);
      return rest.startsWith("@") || rest.startsWith("channel/") ? account(`https://www.youtube.com/${rest}`) : null;
    case "instagram": return account(`https://www.instagram.com/${rest}`);
    case "tiktok": return account(`https://www.tiktok.com/${rest}`);
    case "x":
      if (rest.startsWith("weibo/")) return account(`https://weibo.com/${rest.slice("weibo/".length)}`);
      return rest.startsWith("@") ? account(`https://x.com/${rest.slice(1)}`) : null;
    default: return null;
  }
}

/** "Account on YouTube", "X account", "Weibo account", "Site", "Page", "Video"; an unknown service keeps its own word. */
export function sourceKindText(service: string, link = ""): string {
  switch (service) {
    case "youtube": case "instagram": case "tiktok": return `Account on ${serviceWord(service)}`;
    case "image": return "Image Archive source";
    case "x": return link.startsWith("x:weibo/") ? "Weibo account" : "X account";
    case "site": return "Site";
    case "page": return "Page";
    case "video": return "Video";
    default: return serviceWord(service);
  }
}

/**
 * "added by you", "added by agent seat-1", "added with the full key as codex" (a name the caller gave itself), "from an old job";
 * nothing for a subscription. `added_by` is who added the source to this subject (the window saves as "operator").
 */
export function sourceByText(source: { via: string | null; added_by: string | null; added_verified?: boolean | null }): string {
  const by = source.added_by?.trim() ?? "";
  if (source.via === "operator" || by === OPERATOR) return ADD_WORDS.by_operator;
  if (by) return (source.added_verified === false ? ADD_WORDS.by_full_key : ADD_WORDS.by_agent).replace(/\{seat\}|\{name\}/, by);
  if (source.via === "agent") return ADD_WORDS.by_agent_unnamed;
  if (source.via === "old_job") return ADD_WORDS.by_old_job;
  return "";
}

/**
 * One row per source key. The sources subject.get lists keep their rows and controls (`kept`), with who added them from
 * sources.list when the link carries that (`by`: the operator linked a subscription an agent had listed). A listing (`listing`
 * true; without the flag, a site, page or video) and every sources.list row subject.get does not list go to the other-sources
 * list (`other`), in the order sources.list answered.
 */
export function splitSources(listed: readonly SubjectSource[], rows: readonly ListedSource[]): { kept: SubjectSource[]; other: OtherSource[]; by: Map<string, string> } {
  const flags = new Map(rows.map((row) => [row.source_key, row.listing]));
  const kept = listed.filter((source) => (typeof flags.get(source.source_key) === "boolean" ? !flags.get(source.source_key) : !LINK_ONLY_SERVICES.includes(source.service)));
  const keptKeys = new Set(kept.map((source) => source.source_key));
  const by = new Map<string, string>();
  const other: OtherSource[] = [];
  const seen = new Set<string>();
  for (const row of rows) {
    if (seen.has(row.source_key)) continue;
    seen.add(row.source_key);
    if (keptKeys.has(row.source_key)) {
      const text = row.via === "old_job" && !row.added_by ? "" : sourceByText(row);
      if (text) by.set(row.source_key, text);
    } else {
      other.push({
        source_key: row.source_key, service: row.service, link: row.link, label: row.label ?? "", state: row.state, note: row.note ?? null, through_group: row.through_group ?? null,
        via: row.via ?? null, added_by: row.added_by ?? null, added_verified: row.added_verified ?? null, listing: row.listing ?? null, subjects: row.subjects ?? [],
      });
    }
  }
  for (const source of listed) {
    if (keptKeys.has(source.source_key) || seen.has(source.source_key)) continue;
    seen.add(source.source_key);
    other.push({ source_key: source.source_key, service: source.service, link: source.profile_link, label: source.label ?? "", state: "listed", note: null, through_group: null, via: null, added_by: null, added_verified: null, listing: null, subjects: [] });
  }
  return { kept, other, by };
}

/** The group's name for "through …": from the row's own subjects, else from the page's list of subjects, else the value itself. */
export function throughText(source: Pick<OtherSource, "through_group" | "subjects">, groupName: (subjectId: string) => string): string {
  if (!source.through_group) return "";
  const name = source.subjects.find((subject) => subject.subject_id === source.through_group)?.name || groupName(source.through_group) || source.through_group;
  return ADD_WORDS.through.replace("{group}", name);
}
