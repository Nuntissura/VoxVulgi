import { createDepthFake } from "./wp0363FakeDepth.ts";

/**
 * WP-0373 MT-01 test support (not a test file): the WP-0363 stateful fake extended with the backend's final shapes
 * (product/crates/voxvulgi_toolbox/src/list.rs and add.rs, voxvulgi_sourcebook_host/src/subjects.rs):
 * - sourcebook.sources.list {subject_id?, cursor?, limit?}: rows {source_key, service, link, label, state, via, added_by,
 *   added_at_ms, subjects, through_group, site_key, read} and, with a subject id, note; `link` is the stored link with its prefix;
 *   a subject's own sources first, then what its groups bring (through_group: the group's id), each by service, label and key.
 *   With a subject id a row also has added_verified and listing (true: linked through sourcebook.source.add only).
 * - sourcebook.source.add {subject_id, link, kind, note?}: {source_key, service, created, linked, state, site_key, hint}. The link
 *   it makes is a listing. A source from a subscription or an old job is left as it is (linked false, hint). The window saves as
 *   "operator" and puts a link it unlinked back with the added facts it had (a note sent now replaces the note).
 * - sourcebook.subject.get and sourcebook.subjects.list do not return listings: `sources` counts the links that count and
 *   `sources_listed` the listings; the depth reads list no listing. sourcebook.source.link unlinks a listing by its stored link,
 *   refuses to link a site, page or video or a listed X account, and makes a listed account of the four services count.
 */
type Fact = { via: string; state: string };
type LinkFact = { added_by: string; added_at_ms: number; added_verified: boolean; via: string; note: string | null; listing: boolean };
type Caller = { added_by: string; verified: boolean; window: boolean };
const WINDOW: Caller = { added_by: "operator", verified: true, window: true };
export const HINT_KNOWN = "VoxVulgi already knows this account from a subscription or an old job. The operator links it on the subject's page.";
export const HINT_REMOVED = "The operator removed this source from this subject.";
type Parsed = { service: string; link: string; label: string; state: string; site_key: string | null };
const READABLE = ["youtube", "instagram", "tiktok", "image"];
const ADDED = ["site", "page", "video"];
const refuse = (message: string) => ({ code: "INVALID_INPUT", message });

/** The stored link, label and state of a kind and a link (the rules of add.rs that these tests use). */
export function parseLink(kind: string, given: string): Parsed {
  let url: URL;
  try { url = new URL(given.trim()); } catch { throw refuse("This is not a link: type one that starts with http:// or https://."); }
  if (!/^https?:$/.test(url.protocol)) throw refuse("This is not a link: type one that starts with http:// or https://.");
  const host = url.host.toLowerCase();
  const on = (domain: string) => host === domain || host.endsWith(`.${domain}`);
  const path = url.pathname.replace(/^\/+|\/+$/g, "");
  if (kind === "account") {
    const account = (service: string, link: string): Parsed => ({ service, link, label: link, state: "listed", site_key: null });
    if (on("youtube.com")) return account("youtube", `youtube:${path.toLowerCase()}`);
    if (on("instagram.com")) return account("instagram", `instagram:${path.toLowerCase()}`);
    if (on("tiktok.com")) return account("tiktok", `tiktok:${path.toLowerCase()}`);
    if (on("x.com") || on("twitter.com")) return { service: "x", link: `x:@${path.toLowerCase()}`, label: `@${path.toLowerCase()}`, state: "out_of_reach", site_key: null };
    if (on("weibo.com")) return { service: "x", link: `x:weibo/${path.toLowerCase()}`, label: `weibo/${path.toLowerCase()}`, state: "out_of_reach", site_key: null };
    throw refuse("This is not an account link VoxVulgi knows; add it as a site or a page.");
  }
  if (!ADDED.includes(kind)) throw refuse("Send kind as account, site, page or video.");
  if (kind !== "video" && (on("weibo.com") || on("x.com"))) throw refuse(`${host} is out of reach in this version: VoxVulgi makes no request to it. Add the account instead.`);
  if (kind === "site") return { service: "site", link: `site:${url.protocol}//${host}`, label: host, state: "listed", site_key: host };
  const query = [...url.searchParams.entries()].filter(([name]) => !name.toLowerCase().startsWith("utm_")).map(([name, value]) => `${name}=${value}`).join("&");
  const rest = `${host}${url.pathname}${query ? `?${query}` : ""}`;
  return { service: kind, link: `${kind}:${url.protocol}//${rest}`, label: rest, state: "listed", site_key: host };
}

export function createSourcesFake(count = 120) {
  const base = createDepthFake(count);
  /** Sources only an agent or the operator listed (no subscription and no old job behind them), by source key. */
  const facts = new Map<string, Fact>();
  /** The added facts of a link, by `<subject>.<source key>`; kept when the source is unlinked. */
  const linkFacts = new Map<string, LinkFact>();
  const isListing = (subjectId: string, key: string) => linkFacts.get(`${subjectId}.${key}`)?.listing === true;
  const listingsOf = (subjectId: string) => [...base.links.entries()].filter(([name, on]) => on && name.startsWith(`${subjectId}.`) && isListing(subjectId, name.split(".")[1])).length;
  const toolbox = { pageSize: 50, failing: false, clock: 1_000, addFailures: [] as Array<{ code: string; message: string }> };

  const nameOf = (subjectId: string) => base.subjects.get(subjectId)?.names[0]?.name ?? "";
  const linkedKeys = (subjectId: string) => [...base.links.entries()].filter(([key, on]) => on && key.startsWith(`${subjectId}.`)).map(([key]) => key.split(".")[1]);
  const groupsOf = (personId: string) => [...base.members.entries()].filter(([key, on]) => on && key.endsWith(`.${personId}`)).map(([key]) => key.split(".")[0])
    .filter((id) => base.subjects.get(id)?.state === "active");
  const stateOf = (key: string, service: string) => facts.get(key)?.state ?? (READABLE.includes(service) ? "listed" : "out_of_reach");
  const viaOf = (key: string, service: string) => facts.get(key)?.via ?? (READABLE.includes(service) ? "subscription" : "old_job");

  function rowsOf(subjectId: string | null) {
    const picked = new Map<string, { through: string | null; owner: string | null }>();
    if (subjectId) {
      for (const key of linkedKeys(subjectId)) picked.set(key, { through: null, owner: subjectId });
      if (base.subjects.get(subjectId)?.kind === "person") {
        for (const group of groupsOf(subjectId)) for (const key of linkedKeys(group)) if (!picked.has(key)) picked.set(key, { through: group, owner: group });
      }
    } else {
      for (const key of base.sources.keys()) picked.set(key, { through: null, owner: null });
    }
    const rows = [...picked.entries()].flatMap(([key, entry]) => {
      const source = base.sources.get(key);
      if (!source) return [];
      const link = entry.owner ? linkFacts.get(`${entry.owner}.${key}`) : undefined;
      const state = stateOf(key, source.service);
      const subjects = [...base.links.entries()].filter(([name, on]) => on && name.endsWith(`.${key}`)).map(([name]) => name.split(".")[0])
        .filter((id) => base.subjects.get(id)?.state === "active").map((id) => ({ subject_id: id, name: nameOf(id) })).sort((a, b) => (a.name.toLowerCase() < b.name.toLowerCase() ? -1 : 1));
      const prefixed = source.profile_link.slice(source.service.length + 1);
      return [{
        source_key: key, service: source.service, link: source.profile_link, label: source.label, state, via: link?.listing && link.via ? link.via : viaOf(key, source.service),
        added_by: link?.added_by ?? null, added_at_ms: link?.added_at_ms ?? null, added_verified: link?.added_verified ?? null, subjects, through_group: entry.through,
        site_key: [...ADDED, "image"].includes(source.service) ? /^https?:\/\/([^/?]+)/.exec(prefixed)?.[1] ?? null : null,
        read: { state: state === "out_of_reach" ? "out_of_reach" : "not_measured", reason: null, as_of_ms: null },
        ...(subjectId ? { note: link?.note ?? null, listing: link?.listing === true } : {}),
      }];
    });
    const order = (row: (typeof rows)[number]) => [row.through_group ? "1" : "0", row.service, row.label.toLowerCase(), row.source_key];
    return rows.sort((a, b) => { const [x, y] = [order(a), order(b)]; const at = x.findIndex((value, index) => value !== y[index]); return at < 0 ? 0 : x[at] < y[at] ? -1 : 1; });
  }

  /** One add as add.rs plans it. */
  function add(subjectId: string, kind: string, link: string, note: string | null, caller: Caller) {
    if (!base.subjects.has(subjectId)) throw { code: "NOT_FOUND", message: "This subject no longer exists; reload the subjects." };
    const parsed = parseLink(kind, link);
    const existing = [...base.sources.values()].find((source) => source.profile_link === parsed.link);
    const had = existing ? linkFacts.get(`${subjectId}.${existing.source_key}`) : undefined;
    const linked = existing ? base.links.get(`${subjectId}.${existing.source_key}`) === true : false;
    const hint = !linked && existing && !facts.has(existing.source_key) ? HINT_KNOWN : !linked && had && !caller.window ? HINT_REMOVED : null;
    const answer = { source_key: existing?.source_key ?? "", service: parsed.service, created: false, linked, state: existing ? stateOf(existing.source_key, existing.service) : parsed.state, site_key: parsed.site_key, hint };
    if (linked || hint) return answer;
    let key = existing?.source_key;
    if (!key) {
      key = base.source(parsed.service, parsed.link, parsed.label, [], 0);
      facts.set(key, { via: caller.window ? "operator" : "agent", state: parsed.state });
      answer.created = true;
    }
    toolbox.clock += 1;
    base.link(subjectId, key);
    linkFacts.set(`${subjectId}.${key}`, had
      ? { ...had, note: note || had.note, listing: true }
      : { added_by: caller.added_by, added_at_ms: toolbox.clock, added_verified: caller.verified, via: caller.window ? "operator" : "agent", note: note || null, listing: true });
    return { ...answer, source_key: key, linked: true };
  }
  /** subjects.list and subject.get entries: `sources` without the listings, `sources_listed` with them. */
  const counted = (entry: { subject_id: string; sources: number }) => ({ ...entry, sources: entry.sources - listingsOf(entry.subject_id), sources_listed: listingsOf(entry.subject_id) });

  function handle(command: string, input: Record<string, unknown>, operationId: string | null): unknown {
    switch (command) {
      case "sourcebook.sources.list": {
        if (toolbox.failing) throw { code: "STORE_UNAVAILABLE", message: "The store did not answer." };
        if (typeof input.subject_id === "string" && !base.subjects.has(input.subject_id)) throw { code: "NOT_FOUND", message: "This subject no longer exists; reload the subjects." };
        const rows = rowsOf((input.subject_id as string | undefined) ?? null);
        const start = input.cursor ? Number(input.cursor) : 0;
        const size = Math.min(Number(input.limit ?? toolbox.pageSize), toolbox.pageSize);
        const page = rows.slice(start, start + size);
        return { rows: page, next_cursor: start + page.length < rows.length ? String(start + page.length) : null, elapsed_ms: 1 };
      }
      case "sourcebook.source.add": {
        if (!operationId) throw new Error("writes need an operation id");
        const queued = toolbox.addFailures.shift();
        if (queued) throw queued;
        if (typeof input.note === "string" && Array.from(input.note).length > 500) throw refuse("A note has at most 500 characters.");
        return add(input.subject_id as string, input.kind as string, input.link as string, typeof input.note === "string" ? input.note : null, WINDOW);
      }
      case "sourcebook.source.link": {
        // The real command links only the four services and old jobs' accounts: a site, page or video and a listed X account are
        // added, never linked. Linking a listed account of the four services makes it count (its added facts stay).
        const links = input.profile_links as Array<{ service: string; profile_link: string }>;
        const keyOf = (link: { profile_link: string }) => [...base.sources.values()].find((source) => source.profile_link === link.profile_link)?.source_key ?? "";
        if (input.linked === true && links.some((link) => ADDED.includes(link.service) || (link.service === "x" && facts.has(keyOf(link))))) throw refuse("Only accounts named in a brought-in old job can be linked as out of reach.");
        const answer = base.handle(command, input, operationId);
        if (input.linked === true) {
          for (const key of links.map(keyOf)) {
            facts.delete(key);
            const fact = linkFacts.get(`${input.subject_id}.${key}`);
            if (fact) fact.listing = false;
          }
        }
        return answer;
      }
      case "sourcebook.subject.get": {
        const answer = base.handle(command, input, operationId) as { subject: { subject_id: string; sources: number }; sources: Array<{ source_key: string }> } & Record<string, unknown>;
        return { ...answer, subject: counted(answer.subject), sources: answer.sources.filter((source) => !isListing(answer.subject.subject_id, source.source_key)) };
      }
      case "sourcebook.subjects.list": {
        const answer = base.handle(command, input, operationId) as { subjects: Array<{ subject_id: string; sources: number }> } & Record<string, unknown>;
        return { ...answer, subjects: answer.subjects.map(counted) };
      }
      case "sourcebook.depth.sources": {
        const answer = base.handle(command, input, operationId) as { sources: Array<{ source_key: string; group: string; walk: { qualifies: boolean } | null }> } & Record<string, unknown>;
        const sources = answer.sources.filter((source) => !isListing(input.subject_id as string, source.source_key));
        return { ...answer, sources, counts: { reachable: sources.filter((s) => s.group === "reachable").length, out_of_reach: sources.filter((s) => s.group === "out_of_reach").length, read_to_end: sources.filter((s) => s.walk?.qualifies).length } };
      }
      case "sourcebook.depth.out_of_reach": {
        const answer = base.handle(command, input, operationId) as { sources: Array<{ source_key: string; linked_to: number }> } & Record<string, unknown>;
        const sources = answer.sources.filter((source) => !facts.has(source.source_key));
        return { ...answer, sources, total: sources.length, linked_total: sources.filter((source) => source.linked_to > 0).length };
      }
      default: return base.handle(command, input, operationId);
    }
  }

  return {
    ...base,
    handle,
    facts,
    linkFacts,
    toolbox,
    /**
     * Seeds a source the operator's window (no `by`), a seat (`by`) or a caller with the full key under a name it gave itself
     * (`by` with `verified` false) added to a subject, through the same rules as the command.
     */
    addedSource(subjectId: string, kind: string, link: string, how: { by?: string; verified?: boolean; note?: string } = {}) {
      return add(subjectId, kind, link, how.note ?? null, how.by ? { added_by: how.by, verified: how.verified ?? true, window: false } : WINDOW).source_key;
    },
    isListing,
    reset() {
      base.reset();
      facts.clear(); linkFacts.clear();
      toolbox.pageSize = 50; toolbox.failing = false; toolbox.clock = 1_000; toolbox.addFailures.length = 0;
    },
  };
}

export type SourcesFake = ReturnType<typeof createSourcesFake>;
