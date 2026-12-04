import { formatDay, groupDigits } from "./galleryModel";
import { listSubjects, toSourcebookError, type SubjectEntry, type SubjectKind, type SubjectRef } from "./sourcebookApi";
import { foldTagName } from "./tagCatalog";

/**
 * WP-0361 interface.frontend.files subjectCatalog.ts: the sourcebook.subjects.list cache the Subjects tab, Subject ▾,
 * tile marks, the viewer and the selection bar read, refreshed after every subject save and every run. Names come from
 * here; rows and links carry subject ids only. Persons are listed with their groups in parentheses (VV-0361-POLICY-002).
 */
export type SubjectCatalogState = { subjects: readonly SubjectEntry[]; loaded: boolean; error: string | null; version: number };

export const KIND_WORDS: Record<SubjectKind, string> = { person: "Person", group: "Group", brand: "Brand", other: "Other" };
/** Subject ▾ groups every kind under these headings, in this order (VV-0361-POLICY-045 e). */
export const KIND_HEADINGS: Record<SubjectKind, string> = { person: "Persons", group: "Groups", brand: "Brands", other: "Other" };
/** The begin date's label: born, formed, or "Since" for kind other (VV-0361-POLICY-045 b). Shown only, never an age. */
export const BEGIN_WORDS: Record<SubjectKind, string> = { person: "Born", group: "Formed", brand: "Formed", other: "Since" };
const KIND_ORDER: readonly SubjectKind[] = ["person", "group", "brand", "other"];

/** The subject ids of a groups or members list, whatever entry shape the backend sends. */
export function refIds(refs: readonly SubjectRef[] | null | undefined): string[] {
  return (refs ?? []).map((ref) => (typeof ref === "string" ? ref : ref?.subject_id)).filter((id): id is string => typeof id === "string" && id.length > 0);
}

/** `sources` is a count or the source keys. */
export const sourceCount = (entry: Pick<SubjectEntry, "sources">): number =>
  Array.isArray(entry.sources) ? entry.sources.length : Number.isFinite(entry.sources) ? Number(entry.sources) : 0;

export function createSubjectCatalog(load: () => Promise<{ subjects: SubjectEntry[] }> = () => listSubjects(false, true, null)) {
  let state: SubjectCatalogState = { subjects: [], loaded: false, error: null, version: 0 };
  const listeners = new Set<() => void>();
  let flight: Promise<void> | null = null;
  let again = false;
  const publish = (next: Partial<SubjectCatalogState>) => {
    state = { ...state, ...next, version: state.version + 1 };
    for (const listener of [...listeners]) listener();
  };

  async function pull(): Promise<void> {
    do {
      again = false;
      try {
        const answer = await load();
        publish({ subjects: (answer.subjects ?? []).filter((entry) => entry.state === "active"), loaded: true, error: null });
      } catch (error) {
        publish({ error: toSourcebookError(error).message });
      }
    } while (again);
  }

  return {
    snapshot: () => state,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    /** One read at a time; a refresh asked during a read reads once more after it. */
    refresh(): Promise<void> {
      if (flight) { again = true; return flight; }
      flight = pull().finally(() => { flight = null; });
      return flight;
    },
  };
}

export type SubjectCatalog = ReturnType<typeof createSubjectCatalog>;

export const subjectById = (state: SubjectCatalogState, subjectId: string | null | undefined): SubjectEntry | undefined =>
  subjectId ? state.subjects.find((entry) => entry.subject_id === subjectId) : undefined;

/** The plain display name (the first name); "…" while the list has not arrived, "(no longer listed)" after. */
export function subjectName(state: SubjectCatalogState, subjectId: string): string {
  return subjectById(state, subjectId)?.name ?? (state.loaded ? "(no longer listed)" : "…");
}

/** "Summer (ODD YOUTH)": a person with her groups in parentheses; every other kind by its name. */
export function subjectLabel(state: SubjectCatalogState, entry: SubjectEntry | undefined): string {
  if (!entry) return state.loaded ? "(no longer listed)" : "…";
  if (entry.kind !== "person") return entry.name;
  const groups = refIds(entry.groups).map((id) => subjectById(state, id)?.name).filter((name): name is string => Boolean(name));
  return groups.length ? `${entry.name} (${groups.join(", ")})` : entry.name;
}

export const labelOf = (state: SubjectCatalogState, subjectId: string | null | undefined): string => subjectLabel(state, subjectById(state, subjectId));

const byLabel = (state: SubjectCatalogState) => (a: SubjectEntry, b: SubjectEntry) => {
  const left = foldTagName(subjectLabel(state, a));
  const right = foldTagName(subjectLabel(state, b));
  return left < right ? -1 : left > right ? 1 : a.subject_id < b.subject_id ? -1 : 1;
};

/** True when one of the subject's names or its label holds the filter text (folded, anywhere). */
export function subjectMatches(state: SubjectCatalogState, entry: SubjectEntry, text: string): boolean {
  const needle = foldTagName(text.trim());
  if (!needle) return true;
  return [subjectLabel(state, entry), ...(entry.names ?? []).map((name) => name.name)].some((name) => foldTagName(name).includes(needle));
}

/** Active subjects by label (byte order of the fold, never locale order), optionally narrowed by a filter text. */
export function sortedSubjects(state: SubjectCatalogState, text = ""): SubjectEntry[] {
  return state.subjects.filter((entry) => subjectMatches(state, entry, text)).sort(byLabel(state));
}

/** Subject ▾'s groups: Persons, Groups, Brands, Other; empty groups left out. */
export function groupedSubjects(state: SubjectCatalogState, text = ""): Array<{ kind: SubjectKind; heading: string; entries: SubjectEntry[] }> {
  const sorted = sortedSubjects(state, text);
  return KIND_ORDER.map((kind) => ({ kind, heading: KIND_HEADINGS[kind], entries: sorted.filter((entry) => entry.kind === kind) })).filter((group) => group.entries.length > 0);
}

/** The active subject whose label or first name folds to the typed text; null when none or more than one. */
export function subjectByTyped(state: SubjectCatalogState, text: string): { entry: SubjectEntry | null; ambiguous: boolean } {
  const fold = foldTagName(text.normalize("NFC").replace(/\s+/gu, " ").trim());
  if (!fold) return { entry: null, ambiguous: false };
  const byLabelMatch = state.subjects.filter((entry) => foldTagName(subjectLabel(state, entry)) === fold);
  if (byLabelMatch.length === 1) return { entry: byLabelMatch[0], ambiguous: false };
  const byName = state.subjects.filter((entry) => foldTagName(entry.name) === fold);
  if (byName.length === 1 && byLabelMatch.length === 0) return { entry: byName[0], ambiguous: false };
  return { entry: null, ambiguous: byLabelMatch.length > 1 || byName.length > 1 };
}

/** Up to `shown` subject names for the tile caption and "+N" for the rest (VV-0361-POLICY-027). */
export function tileWhoText(state: SubjectCatalogState, ids: readonly string[] | null | undefined, more = 0, shown = 2): { chips: string[]; extra: number; label: string } {
  const names = (ids ?? []).map((id) => subjectById(state, id)?.name).filter((name): name is string => Boolean(name));
  const unnamed = (ids ?? []).length - names.length;
  const chips = names.slice(0, shown);
  const rest = unnamed + Math.max(0, more);
  const extra = names.length - chips.length + rest;
  const label = names.length ? `Who: ${names.join(", ")}${rest ? ` and ${groupDigits(rest)} more` : ""}` : "";
  return { chips, extra, label };
}

/** "1 subject", "8 subjects". */
export const subjectsText = (count: number) => `${groupDigits(count)} ${count === 1 ? "subject" : "subjects"}`;

/** "A person named Summer exists (ODD YOUTH). Make another?" (VV-0361-POLICY-002). */
export function duplicateQuestion(state: SubjectCatalogState, kind: SubjectKind, similar: readonly SubjectEntry[]): string {
  const first = similar[0];
  if (!first) return "Make another?";
  if (similar.length > 1) return `${groupDigits(similar.length)} subjects of this kind are named ${first.name}. Make another?`;
  const article = { person: "A person", group: "A group", brand: "A brand", other: "A subject" }[kind];
  const label = subjectLabel(state, first);
  const groups = label !== first.name ? ` ${label.slice(first.name.length).trim()}` : "";
  return `${article} named ${first.name} exists${groups}. Make another?`;
}

const pad = (value: number) => String(value).padStart(2, "0");

/** "30 Nov 2026, 14:05" in local time, without a locale formatter; "–" when unknown. */
export function dayTimeText(ms: number | null | undefined): string {
  const day = formatDay(ms);
  if (!day) return "–";
  const date = new Date(Number(ms));
  return `${day}, ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** "Updated just now", "Updated 2 min ago", "Updated 3 h ago", "Updated 30 Nov 2026"; "Not updated yet" without a time. */
export function updatedText(ms: number | null | undefined, now = Date.now()): string {
  if (ms == null || !Number.isFinite(ms) || ms <= 0) return "Not updated yet";
  const minutes = Math.floor(Math.max(0, now - ms) / 60_000);
  if (minutes < 1) return "Updated just now";
  if (minutes < 60) return `Updated ${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `Updated ${hours} h ago`;
  return `Updated ${formatDay(ms)}`;
}

export const SERVICE_WORDS: Record<string, string> = { youtube: "YouTube", instagram: "Instagram", tiktok: "TikTok", image: "Image" };
export const serviceWord = (service: string) => SERVICE_WORDS[service] ?? service;
