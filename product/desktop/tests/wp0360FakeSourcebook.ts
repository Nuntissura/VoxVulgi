import { registerHooks } from "node:module";
import { JSDOM } from "jsdom";

/**
 * WP-0360 MT-04 test support (not a test file): a jsdom window with __TAURI_INTERNALS__ and a stateful fake of
 * every Sourcebook command the frontend calls, shaped after interface.commands of
 * governance/workflow/work_packets/WP-0360_SOURCEBOOK_TAGS_ALBUMS_v1.json. The fake checks that album and Find
 * pages continue only from the server's own cursor (pos, find_pos), as VV-0360-TD-016 requires.
 */
export type Call = { command: string; input: Record<string, unknown>; operationId: string | null; requestId: string };
type Tag = { tag_id: string; kind: "tag" | "album"; name: string; state: string; merged_into: string | null; rev: number };
type Link = { linked: boolean; pos: string | null; rev: number; at: number };
type Change = { tag_id: string; item_id: string; field: string; before: unknown; after: unknown };
type Run = { run_id: string; kind: string; reads: number; runningReads: number; cancelled: boolean; total: number; report: Record<string, unknown>; changes: Change[]; failWith: { code: string; message: string } | null; apply: () => void };

export function setupDom() {
  registerHooks({ load(url, context, next) { return url.endsWith(".css") ? { format: "module", source: "", shortCircuit: true } : next(url, context); } });
  const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "http://localhost", pretendToBeVisual: true });
  for (const [name, value] of Object.entries({ window: dom.window, document: dom.window.document, navigator: dom.window.navigator, HTMLElement: dom.window.HTMLElement })) Object.defineProperty(globalThis, name, { configurable: true, value });
  dom.window.HTMLElement.prototype.scrollTo = () => {};
  return dom;
}

const fold = (name: string) => name.normalize("NFC").toLowerCase().normalize("NFC");
const posText = (value: number) => value.toFixed(4).padStart(14, "0");
let uuidSeq = 0;
const nextUuid = () => {
  uuidSeq += 1;
  return `00000000-0000-4000-8000-${String(uuidSeq).padStart(12, "0")}`;
};

export function createFake(count = 120) {
  const noon = new Date(2026, 10, 29, 12).getTime();
  const items = Array.from({ length: count }, (_, index) => {
    const video = index % 10 === 9;
    return {
      id: `item-${String(index).padStart(3, "0")}`,
      title: `Stage photo ${index + 1}`,
      media_path: `D:\\m\\${index}.${video ? "mkv" : "jpg"}`,
      width: 1080, height: 1350, created_at_ms: noon - index * 1000,
      duration_ms: null, canonical_service: null, source_uri: "", source_type: "local", container: null, video_codec: null, audio_codec: null, thumbnail_path: null, file_status: "available",
    };
  });
  const tags = new Map<string, Tag>();
  const links = new Map<string, Link>();
  const notes = new Map<string, string>();
  const hidden = new Set<string>();
  const runs = new Map<string, Run>();
  const calls: Call[] = [];
  const failures: Record<string, Array<{ code: string; message: string; retry_after_ms?: number }>> = {};
  let linkClock = 0;
  let runningReads = 1;
  /** D9: the next album tags.set calls answer {run_id} of an album_respace run that saves when it ends (optionally failing). */
  const respace: { next: number; failWith: { code: string; message: string } | null } = { next: 0, failWith: null };

  const key = (tagId: string, itemId: string) => `${tagId}.${itemId}`;
  const linkOf = (tagId: string, itemId: string) => links.get(key(tagId, itemId));
  const linked = (tagId: string, itemId: string) => linkOf(tagId, itemId)?.linked === true;
  const kindOf = (item: { media_path: string }) => (item.media_path.endsWith(".mkv") ? "video" : "image");
  const albumLast = (albumId: string) => Math.max(1_000_000, ...[...links.entries()].filter(([k, link]) => k.startsWith(`${albumId}.`) && link.linked && link.pos).map(([, link]) => Number(link.pos)));
  const tagIdsOf = (itemId: string) => [...links.entries()]
    .filter(([k, link]) => link.linked && k.endsWith(`.${itemId}`) && tags.get(k.split(".")[0])?.kind === "tag")
    .sort((a, b) => b[1].at - a[1].at).map(([k]) => k.split(".")[0]);
  const marks = (item: (typeof items)[number]) => {
    const ids = tagIdsOf(item.id);
    return { sb_hidden: hidden.has(item.id), sb_has_note: (notes.get(item.id) ?? "") !== "", sb_tag_ids: ids.slice(0, 8), sb_tag_more: Math.max(0, ids.length - 8) };
  };

  function setLink(tagId: string, itemId: string, on: boolean, pos: string | null, changes?: Change[]) {
    const current = linkOf(tagId, itemId);
    if ((current?.linked ?? false) === on && (!on || pos === null || current?.pos === pos)) return false;
    changes?.push({ tag_id: tagId, item_id: itemId, field: "linked", before: { linked: current?.linked ?? false, pos: current?.pos ?? null }, after: { linked: on, pos } });
    linkClock += 1;
    links.set(key(tagId, itemId), { linked: on, pos: on ? pos : null, rev: (current?.rev ?? 0) + 1, at: on && current?.linked ? current.at : linkClock });
    return true;
  }

  /** The canonical view in the plan's order: album by pos, Find by title matches then note-only hits, else newest first. */
  function view(input: Record<string, unknown>) {
    const kind = input.view;
    const query = typeof input.query === "string" ? input.query.toLowerCase() : "";
    const tagIds = (input.tag_ids as string[] | undefined) ?? [];
    const albumId = (input.album_id as string | null | undefined) ?? null;
    let rows = items
      .filter((item) => (kind === "hidden" ? hidden.has(item.id) : !hidden.has(item.id)))
      .filter((item) => kind === "pictures" ? kindOf(item) === "image" : kind === "videos" ? kindOf(item) === "video" : kind === "favourites" ? (input.favourite_ids as string[]).includes(item.id) : true)
      .filter((item) => tagIds.every((tagId) => linked(tagId, item.id)))
      .filter((item) => !albumId || linked(albumId, item.id));
    let noteOnly = new Set<string>();
    if (albumId) rows = [...rows].sort((a, b) => (linkOf(albumId, a.id)!.pos! < linkOf(albumId, b.id)!.pos! ? -1 : linkOf(albumId, a.id)!.pos! > linkOf(albumId, b.id)!.pos! ? 1 : a.id < b.id ? -1 : 1));
    if (query) {
      const byTitle = rows.filter((item) => item.title.toLowerCase().includes(query) || tagIdsOf(item.id).some((id) => tags.get(id)!.name.toLowerCase().includes(query)));
      const byNote = rows.filter((item) => !byTitle.includes(item) && (notes.get(item.id) ?? "").toLowerCase().includes(query));
      noteOnly = new Set(byNote.map((item) => item.id));
      rows = [...byTitle, ...byNote];
    }
    return { rows, noteOnly, albumId, query };
  }

  function startRun(kind: string, operationId: string | null, total: number, report: Record<string, unknown>, apply: (changes: Change[]) => void) {
    const run: Run = { run_id: operationId!, kind, reads: 0, runningReads, cancelled: false, total, report, changes: [], failWith: null, apply: () => apply(run.changes) };
    runs.set(run.run_id, run);
    return { run_id: run.run_id };
  }

  function handle(command: string, input: Record<string, unknown>, operationId: string | null): unknown {
    const queued = failures[command]?.shift();
    if (queued) throw queued;
    switch (command) {
      case "sourcebook.gallery.page": {
        const { rows, noteOnly, albumId, query } = view(input);
        const cursor = input.cursor as { item_id: string; pos?: string; find_pos?: number } | null;
        if (cursor && albumId && typeof cursor.pos !== "string") throw new Error("an album page must continue from the server cursor (pos)");
        if (cursor && query && typeof cursor.find_pos !== "number") throw new Error("a Find page must continue from the server cursor (find_pos)");
        const start = !cursor ? 0 : query ? cursor.find_pos! + 1 : rows.findIndex((item) => item.id === cursor.item_id) + 1;
        const page = rows.slice(start, start + Math.min(Number(input.limit), 30));
        const last = page.at(-1);
        const next = start + page.length < rows.length && last
          ? { created_at_ms: last.created_at_ms, item_id: last.id, ...(albumId ? { pos: linkOf(albumId, last.id)!.pos } : {}), ...(query ? { find_pos: start + page.length - 1 } : {}) }
          : null;
        return {
          rows: page.map((item) => ({ ...item, kind: kindOf(item), sb_full: false, ...marks(item), ...(noteOnly.has(item.id) ? { sb_match: "note" } : {}) })),
          next_cursor: next, plan: albumId ? "album_order" : "index_walk", chunks: 1, scanned: page.length, elapsed_ms: 1,
        };
      }
      case "sourcebook.gallery.count": return { total: view(input).rows.length, exact: true, elapsed_ms: 1 };
      case "sourcebook.gallery.rows": {
        const ids = input.item_ids as string[];
        return { rows: ids.map((id) => items.find((item) => item.id === id)!).map((item) => ({ ...item, canonical_service: "instagram", sb_full: true, ...marks(item) })), missing: [], elapsed_ms: 1 };
      }
      case "sourcebook.tags.list": {
        const list = [...tags.values()].filter((tag) => (input.include_retired ? true : tag.state === "active")).filter((tag) => !input.kind || tag.kind === input.kind);
        return { tags: list.map((tag) => ({ ...tag, count: items.filter((item) => linked(tag.tag_id, item.id)).length })), elapsed_ms: 1 };
      }
      case "sourcebook.tag.define": {
        if (!operationId) throw new Error("writes need an operation id");
        const name = String(input.name).normalize("NFC").replace(/\s+/gu, " ").trim();
        if (!name) throw { code: "INVALID_INPUT", message: "A tag needs a name." };
        if (input.tag_id === null) {
          const kind = input.kind as "tag" | "album";
          const held = [...tags.values()].find((tag) => tag.kind === kind && tag.state === "active" && fold(tag.name) === fold(name));
          if (held) return { tag_id: held.tag_id, kind, name: held.name, rev: held.rev, created: false };
          const tag: Tag = { tag_id: nextUuid(), kind, name, state: "active", merged_into: null, rev: 1 };
          tags.set(tag.tag_id, tag);
          return { tag_id: tag.tag_id, kind, name, rev: 1, created: true };
        }
        const tag = tags.get(input.tag_id as string)!;
        if (input.expected_rev !== tag.rev) throw { code: "REV_CONFLICT", message: "The tag changed elsewhere; reload it." };
        const held = [...tags.values()].find((other) => other.tag_id !== tag.tag_id && other.kind === tag.kind && other.state === "active" && fold(other.name) === fold(name));
        if (held) throw { code: "INVALID_INPUT", message: tag.kind === "tag" ? `A tag named ${held.name} exists; merge into it instead` : `An album named ${held.name} exists` };
        tag.name = name;
        tag.rev += 1;
        return { tag_id: tag.tag_id, kind: tag.kind, name, rev: tag.rev, created: false };
      }
      case "sourcebook.tags.set": {
        if (!operationId) throw new Error("writes need an operation id");
        const tag = tags.get(input.tag_id as string)!;
        if (tag.kind === "album" && respace.next > 0) {
          respace.next -= 1;
          const members = items.filter((item) => linked(tag.tag_id, item.id)).length;
          const started = startRun("album_respace", operationId, members, { action: "respace", tag_id: tag.tag_id, kind: "album", items: members, changed: members, already: 0, refused_over_limit: 0, chunks: 1, cancelled: false, undo: "not_available", elapsed_ms: 2 }, () => {
            // The save after the respace: past the respace branch, as the host saves it.
            const waiting = respace.next;
            respace.next = 0;
            handle(command, input, operationId);
            respace.next = waiting;
          });
          runs.get(started.run_id)!.failWith = respace.failWith;
          return started;
        }
        const changed: string[] = [];
        const unchanged: string[] = [];
        let end = albumLast(tag.tag_id);
        for (const itemId of input.item_ids as string[]) {
          const place = input.place as { pos?: string } | undefined;
          let pos: string | null = null;
          if (tag.kind === "album" && input.linked) pos = place?.pos ?? (linked(tag.tag_id, itemId) ? linkOf(tag.tag_id, itemId)!.pos : posText((end += 1)));
          (setLink(tag.tag_id, itemId, input.linked as boolean, pos) ? changed : unchanged).push(itemId);
        }
        return { changed, unchanged, journal_seqs: changed.length ? [1, changed.length] : null, retries: 0 };
      }
      case "sourcebook.tag.move": {
        const album = tags.get(input.tag_id as string)!;
        if (album.kind !== "album") throw { code: "INVALID_INPUT", message: "Only an album has an order." };
        const itemId = input.item_id as string;
        const link = linkOf(album.tag_id, itemId)!;
        if (input.expected_rev !== link.rev) throw { code: "REV_CONFLICT", message: "The album changed elsewhere." };
        const members = view({ view: "all", album_id: album.tag_id, favourite_ids: [] }).rows.filter((item) => item.id !== itemId).map((item) => Number(linkOf(album.tag_id, item.id)!.pos));
        const ids = view({ view: "all", album_id: album.tag_id, favourite_ids: [] }).rows.filter((item) => item.id !== itemId).map((item) => item.id);
        const to = input.to as string | { after?: string; before?: string };
        let value: number;
        if (to === "start") value = Math.min(...members) - 1;
        else if (to === "end") value = Math.max(...members) + 1;
        else if (typeof to === "object" && to.before) { const at = ids.indexOf(to.before); value = at === 0 ? members[0] - 1 : (members[at - 1] + members[at]) / 2; }
        else { const at = ids.indexOf((to as { after: string }).after); value = at === ids.length - 1 ? members[at] + 1 : (members[at] + members[at + 1]) / 2; }
        const previous = link.pos;
        setLink(album.tag_id, itemId, true, posText(value));
        const now = linkOf(album.tag_id, itemId)!;
        return { item_id: itemId, pos: now.pos, previous_pos: previous, rev: now.rev };
      }
      case "sourcebook.bulk.apply": {
        if (!operationId) throw new Error("runs need an operation id");
        const tag = tags.get(input.tag_id as string)!;
        const target = input.target as { item_ids?: string[]; view?: Record<string, unknown> };
        const ids = target.item_ids ?? view(target.view!).rows.map((item) => item.id);
        const on = input.action === "link";
        const report = { action: input.action, tag_id: tag.tag_id, kind: tag.kind, items: ids.length, changed: 0, already: 0, refused_over_limit: 0, chunks: Math.ceil(ids.length / 200), cancelled: false, undo: "available", elapsed_ms: 3 };
        return startRun("bulk", operationId, ids.length, report, (changes) => {
          let end = albumLast(tag.tag_id);
          for (const id of ids) {
            const pos = tag.kind === "album" && on ? (linked(tag.tag_id, id) ? linkOf(tag.tag_id, id)!.pos : posText((end += 1))) : null;
            if (setLink(tag.tag_id, id, on, pos, changes)) report.changed += 1; else report.already += 1;
          }
        });
      }
      case "sourcebook.tag.retire": {
        if (!operationId) throw new Error("runs need an operation id");
        const tag = tags.get(input.tag_id as string)!;
        const into = input.into_tag_id ? tags.get(input.into_tag_id as string)! : null;
        const members = items.filter((item) => linked(tag.tag_id, item.id)).map((item) => item.id);
        const report = { action: into ? "merge" : "delete", tag_id: tag.tag_id, kind: tag.kind, items: members.length, changed: 0, already: 0, refused_over_limit: 0, chunks: 1, cancelled: false, undo: "available", elapsed_ms: 3 };
        return startRun("tag_retire", operationId, members.length, report, (changes) => {
          for (const id of members) {
            if (into && setLink(into.tag_id, id, true, into.kind === "album" ? posText(albumLast(into.tag_id) + 1) : null, changes)) report.changed += 1;
            setLink(tag.tag_id, id, false, null, changes);
            if (!into) report.changed += 1;
          }
          changes.push({ tag_id: tag.tag_id, item_id: "", field: "tag_state", before: tag.state, after: into ? `merged:${into.tag_id}` : "deleted" });
          tag.state = into ? "merged" : "deleted";
          tag.merged_into = into?.tag_id ?? null;
        });
      }
      case "sourcebook.bulk.undo": {
        const source = runs.get(input.run_id as string);
        if (!source) throw { code: "NOT_FOUND", message: "Undo is not available after a restart" };
        const report = { action: "undo", tag_id: "", kind: "tag", items: source.changes.length, changed: 0, already: 0, refused_over_limit: 0, chunks: 1, cancelled: false, undo: "not_available", elapsed_ms: 2 };
        return startRun("bulk_undo", operationId, source.changes.length, report, () => {
          for (const change of [...source.changes].reverse()) {
            if (change.field === "tag_state") { const tag = tags.get(change.tag_id)!; tag.state = String(change.before); tag.merged_into = null; continue; }
            const before = change.before as { linked: boolean; pos: string | null };
            const after = change.after as { linked: boolean };
            if (linked(change.tag_id, change.item_id) !== after.linked) { report.already += 1; continue; }
            setLink(change.tag_id, change.item_id, before.linked, before.pos);
            report.changed += 1;
          }
        });
      }
      case "sourcebook.run.status": {
        const run = runs.get(input.run_id as string)!;
        run.reads += 1;
        const base = { run_id: run.run_id, kind: run.kind, started_at_ms: 1, phase: "save" };
        if (run.cancelled) return { ...base, state: "cancelled", progress: { done: 0, total: run.total }, ended_at_ms: 2, report: { ...run.report, cancelled: true }, error: null };
        if (run.reads <= run.runningReads) return { ...base, state: "running", progress: { done: Math.min(run.total, 1), total: run.total }, ended_at_ms: null, report: null, error: null };
        if (run.failWith) return { ...base, state: "failed", progress: null, ended_at_ms: 2, report: null, error: run.failWith };
        if (run.reads === run.runningReads + 1) run.apply();
        return { ...base, state: "done", progress: { done: run.total, total: run.total }, ended_at_ms: 2, report: run.report, error: null };
      }
      case "sourcebook.run.cancel": runs.get(input.run_id as string)!.cancelled = true; return { cancelled: true, state: "running" };
      case "sourcebook.item.get": {
        const itemId = input.item_id as string;
        const own = [...links.entries()].filter(([k, link]) => link.linked && k.endsWith(`.${itemId}`) && tags.get(k.split(".")[0])?.state === "active")
          .sort((a, b) => a[1].at - b[1].at)
          .map(([k, link]) => ({ tag_id: k.split(".")[0], kind: tags.get(k.split(".")[0])!.kind, pos: link.pos, rev: link.rev }));
        const note = notes.get(itemId);
        return { item_id: itemId, note: note === undefined ? null : { text: note, rev: 1, updated_at_ms: 1 }, hidden_everywhere: hidden.has(itemId), item_rev: 1, links: own };
      }
      case "sourcebook.item.hidden.set": {
        const changed: string[] = [];
        const unchanged: string[] = [];
        for (const id of input.item_ids as string[]) {
          if (hidden.has(id) === input.hidden) { unchanged.push(id); continue; }
          if (input.hidden) hidden.add(id); else hidden.delete(id);
          changed.push(id);
        }
        return { changed, unchanged, journal_seqs: changed.length ? [1, changed.length] : null, retries: 0 };
      }
      default: throw new Error(`unexpected sourcebook command ${command}`);
    }
  }

  const api = {
    items, tags, links, notes, hidden, runs, calls, failures, respace,
    of: (command: string) => calls.filter((call) => call.command === command),
    setRunningReads: (value: number) => { runningReads = value; },
    /** Seeds a tag or album with members (albums get evenly spaced order keys in the given order). */
    seed(kind: "tag" | "album", name: string, members: string[] = []) {
      const tag: Tag = { tag_id: nextUuid(), kind, name, state: "active", merged_into: null, rev: 1 };
      tags.set(tag.tag_id, tag);
      members.forEach((id, index) => setLink(tag.tag_id, id, true, kind === "album" ? posText(1_000_000 + index + 1) : null));
      return tag.tag_id;
    },
    reset() {
      tags.clear(); links.clear(); notes.clear(); hidden.clear(); runs.clear(); calls.length = 0; runningReads = 1; respace.next = 0; respace.failWith = null;
      for (const name of Object.keys(failures)) delete failures[name];
    },
    handle,
  };
  return api;
}

export type Fake = ReturnType<typeof createFake>;

/** __TAURI_INTERNALS__ serving the UI preferences and sourcebook_invoke from the fake. */
export function installTauri(dom: JSDOM, fake: Fake, extra: Record<string, (args: Record<string, unknown>) => unknown> = {}) {
  let revision = 1;
  const values: Record<string, string> = { "voxvulgi.v1.library.favorites": "[]" };
  const snapshot = () => ({ schema_version: 1, revision, values: { ...values }, migration: { status: "isolated_new", origin: "isolated", legacy_key_count: 0 } });
  Object.assign(dom.window, {
    fetch: async () => ({ status: 404, blob: async () => new Blob([]) }),
    __TAURI_INTERNALS__: {
      convertFileSrc: (path: string, protocol: string) => `http://${protocol}.localhost/${encodeURIComponent(path)}`,
      transformCallback: () => 1,
      invoke: async (command: string, args: Record<string, unknown>) => {
        if (extra[command]) return extra[command](args);
        switch (command) {
          case "plugin:event|listen": return 1;
          case "desktop_ui_preferences_snapshot": return snapshot();
          case "desktop_ui_preferences_set": {
            const name = args.key as string;
            if (args.value === null) delete values[name]; else values[name] = args.value as string;
            revision += 1;
            return { persisted: true, notification_delivered: false, key: name, value: args.value, revision, snapshot: snapshot() };
          }
          case "sourcebook_invoke": {
            const call: Call = { command: args.command as string, input: args.input as Record<string, unknown>, operationId: (args.operationId as string | null) ?? null, requestId: args.requestId as string };
            fake.calls.push(call);
            return fake.handle(call.command, call.input, call.operationId);
          }
          case "media_asset_allow": return args.path;
          default: throw new Error(`unexpected command ${command}`);
        }
      },
    },
  });
}

export const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

/** Buttons, inputs and selects without a declared agent action (an input also needs its input kind). */
export function undeclaredControls(root: ParentNode) {
  return [...root.querySelectorAll("button, input, select, textarea")].filter((element) =>
    !element.getAttribute("data-agent-action-id") || !element.getAttribute("data-agent-effect-class") ||
    (["INPUT", "TEXTAREA"].includes(element.tagName) && (element as HTMLInputElement).type !== "checkbox" && (element as HTMLInputElement).type !== "range" && !element.getAttribute("data-agent-input-kind")));
}
