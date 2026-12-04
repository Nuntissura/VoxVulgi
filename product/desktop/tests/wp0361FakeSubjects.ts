import { createFake, type Call } from "./wp0360FakeSourcebook.ts";

/**
 * WP-0361 MT-05 test support (not a test file): the WP-0360 stateful fake extended with every command of
 * interface.commands of governance/workflow/work_packets/WP-0361_SOURCEBOOK_SUBJECTS_v1.json that the frontend calls
 * (subjects, members, sources and links, books, book runs, subject notes, the Subject and source filters and the who
 * marks on rows). Answers carry only the fields interface.commands names. Runs share the WP-0360 run table, so
 * sourcebook.run.status and .run.cancel answer them; their Undo is answered here.
 */
type Kind = "person" | "group" | "brand" | "other";
type Subject = { subject_id: string; kind: Kind; names: Array<{ name: string; match: boolean }>; begin_date: string | null; state: string; merged_into: string | null; rev: number };
type Source = { source_key: string; service: string; profile_link: string; label: string; subscriptions: Array<{ subscription_id: string; title: string; source_url: string; active: boolean; last_checked_at_ms: number | null }>; items: string[] };
type Book = { sources: string[]; group_sources: string[]; added: boolean; hidden: boolean; upload_at_ms: number | null; rev: number };
type Change = { kind: "book" | "state" | "link" | "member"; key: string; before: unknown; after: unknown };

const fold = (name: string) => name.normalize("NFC").toLowerCase().normalize("NFC");
let seq = 0;
const nextId = (prefix: string) => {
  seq += 1;
  return `${prefix}0000-0000-4000-8000-${String(seq).padStart(12, "0")}`;
};

export function createSubjectsFake(count = 120) {
  const base = createFake(count);
  const subjects = new Map<string, Subject>();
  const members = new Map<string, boolean>();
  const sources = new Map<string, Source>();
  const links = new Map<string, boolean>();
  const books = new Map<string, Book>();
  const notes = new Map<string, { text: string; rev: number }>();
  const ownRuns = new Map<string, Change[]>();
  /** subject.get answers this run id as book.sync_run_id (the update the backend starts when a book opens). */
  /** syncOnGet / syncOnPage: subject.get and a book's first gallery.page answer a new open-sync run id (MT-04's shapes). */
  const open = { syncOnGet: false, syncOnPage: false, lastSync: null as string | null, runningReads: 1 };
  const pageSynced = new Set<string>();
  const failures: Record<string, Array<{ code: string; message: string }>> = {};

  const memberKey = (group: string, person: string) => `${group}.${person}`;
  const bookKey = (subject: string, item: string) => `${subject}.${item}`;
  const nameOf = (subject: Subject) => subject.names[0]?.name ?? "";
  const inBook = (book: Book | undefined) => Boolean(book && (book.sources.length || book.group_sources.length || book.added));
  const groupsOf = (person: string) => [...members.entries()].filter(([key, on]) => on && key.endsWith(`.${person}`)).map(([key]) => key.split(".")[0]).filter((id) => subjects.get(id)?.state === "active");
  const membersOf = (group: string) => [...members.entries()].filter(([key, on]) => on && key.startsWith(`${group}.`)).map(([key]) => key.split(".")[1]).filter((id) => subjects.get(id)?.state === "active");
  const linkedSources = (subject: string) => [...links.entries()].filter(([key, on]) => on && key.startsWith(`${subject}.`)).map(([key]) => key.split(".")[1]);
  const bookOf = (subject: string) => [...books.entries()].filter(([key]) => key.startsWith(`${subject}.`)).map(([key, book]) => ({ item: key.split(".")[1], book }));
  const itemCreated = (item: string) => base.items.find((entry) => entry.id === item)?.created_at_ms ?? 0;
  const whenOf = (item: string, book: Book) => book.upload_at_ms ?? itemCreated(item);

  const entry = (subject: Subject) => ({
    subject_id: subject.subject_id, kind: subject.kind, name: nameOf(subject), display: nameOf(subject), names: subject.names.map((n) => ({ ...n, fold: fold(n.name) })), begin_date: subject.begin_date,
    state: subject.state, merged_into: subject.merged_into, groups: subject.kind === "person" ? groupsOf(subject.subject_id) : [], members: subject.kind === "group" ? membersOf(subject.subject_id) : [],
    sources: linkedSources(subject.subject_id).length,
    items: bookOf(subject.subject_id).filter(({ item, book }) => inBook(book) && !book.hidden && !base.hidden.has(item)).length,
    rev: subject.rev,
  });

  /** Who marks of an item: active subjects whose book holds it and does not hide it; persons first, then groups, then by name. */
  const whoOf = (item: string) => [...subjects.values()]
    .filter((subject) => subject.state === "active")
    .filter((subject) => { const book = books.get(bookKey(subject.subject_id, item)); return inBook(book) && !book!.hidden; })
    .sort((a, b) => ({ person: 0, group: 1, brand: 2, other: 3 })[a.kind] - ({ person: 0, group: 1, brand: 2, other: 3 })[b.kind] || (fold(nameOf(a)) < fold(nameOf(b)) ? -1 : 1))
    .map((subject) => subject.subject_id);

  const rowBook = (subject: string, item: string) => {
    const book = books.get(bookKey(subject, item));
    if (!book) return null;
    return { when_ms: whenOf(item, book), when_basis: book.upload_at_ms ? "upload" : "download", upload_at_ms: book.upload_at_ms, hidden_in_book: book.hidden, basis: { sources: book.sources, group_sources: book.group_sources, added: book.added } };
  };

  const withWho = (row: Record<string, unknown>, subjectId: string | null) => {
    const who = whoOf(row.id as string);
    return { ...row, sb_who: who.slice(0, 3), sb_who_more: Math.max(0, who.length - 3), ...(subjectId ? { sb_book: rowBook(subjectId, row.id as string) } : {}) };
  };

  /** The canonical view with a Subject or source filter, ordered like a book (book date newest first, item id). */
  function bookView(input: Record<string, unknown>) {
    const subjectId = (input.subject_id as string | null) ?? null;
    const sourceKey = (input.source_key as string | null) ?? null;
    const kind = input.view;
    const kindOf = (item: { media_path: string }) => (item.media_path.endsWith(".mkv") ? "video" : "image");
    let rows = base.items.filter((item) => kind === "pictures" ? kindOf(item) === "image" : kind === "videos" ? kindOf(item) === "video" : true);
    if (subjectId) {
      rows = rows.filter((item) => {
        const book = books.get(bookKey(subjectId, item.id));
        if (!inBook(book)) return false;
        return kind === "hidden" ? book!.hidden || base.hidden.has(item.id) : !book!.hidden && !base.hidden.has(item.id);
      });
    } else {
      rows = rows.filter((item) => (kind === "hidden" ? base.hidden.has(item.id) : !base.hidden.has(item.id)));
    }
    if (sourceKey) {
      const members = new Set(sources.get(sourceKey)?.items ?? []);
      rows = rows.filter((item) => members.has(item.id));
    }
    const tagIds = (input.tag_ids as string[] | undefined) ?? [];
    rows = rows.filter((item) => tagIds.every((tagId) => base.links.get(`${tagId}.${item.id}`)?.linked === true));
    const when = (item: { id: string; created_at_ms: number }) => {
      if (subjectId) return whenOf(item.id, books.get(bookKey(subjectId, item.id))!);
      return item.created_at_ms;
    };
    return [...rows].sort((a, b) => when(b) - when(a) || (a.id < b.id ? -1 : 1)).map((item) => ({ item, when: when(item) }));
  }

  function startRun(kind: string, operationId: string | null, report: Record<string, unknown>, apply: (changes: Change[]) => void) {
    if (!operationId) throw new Error("runs need an operation id");
    const changes: Change[] = [];
    ownRuns.set(operationId, changes);
    base.runs.set(operationId, { run_id: operationId, kind, reads: 0, runningReads: open.runningReads, cancelled: false, total: 1, report, changes: [], failWith: null, apply: () => apply(changes) });
    return { run_id: operationId };
  }

  /** A book_sync run: every linked source brings its items; a group's sources bring items whose title names a member. */
  function syncRun(subjectIds: string[]) {
    const id = nextId("5");
    const report = { subjects: subjectIds.length, sources: 0, subscriptions: 0, members_read: 0, in_library: 0, not_downloaded: 0, added_to_book: 0, left_book: 0, changed: 0, unchanged: 0, refused_over_limit: 0, chunks: 1, cancelled: false, elapsed_ms: 4 };
    startRun("book_sync", id, report, () => {
      for (const subjectId of subjectIds) {
        for (const key of linkedSources(subjectId)) {
          const source = sources.get(key);
          if (!source || !source.subscriptions.length) continue;
          report.sources += 1;
          for (const item of source.items) {
            const current = books.get(bookKey(subjectId, item)) ?? { sources: [], group_sources: [], added: false, hidden: false, upload_at_ms: null, rev: 0 };
            if (current.sources.includes(key)) { report.unchanged += 1; continue; }
            if (!inBook(current)) report.added_to_book += 1;
            books.set(bookKey(subjectId, item), { ...current, sources: [...current.sources, key], rev: current.rev + 1 });
            report.changed += 1;
          }
        }
      }
    });
    open.lastSync = id;
    return id;
  }

  function handle(command: string, input: Record<string, unknown>, operationId: string | null): unknown {
    const queued = failures[command]?.shift();
    if (queued) throw queued;
    const subjectFilter = (input.subject_id as string | null | undefined) ?? null;
    const sourceFilter = (input.source_key as string | null | undefined) ?? null;
    switch (command) {
      case "sourcebook.gallery.page": {
        if (!subjectFilter && !sourceFilter) {
          const answer = base.handle(command, input, operationId) as { rows: Array<Record<string, unknown>> };
          return { ...answer, rows: answer.rows.map((row) => withWho(row, null)) };
        }
        const rows = bookView(input);
        const cursor = input.cursor as { item_id: string } | null;
        const start = cursor ? rows.findIndex((row) => row.item.id === cursor.item_id) + 1 : 0;
        const page = rows.slice(start, start + Math.min(Number(input.limit), 30));
        const last = page.at(-1);
        const kindOf = (path: string) => (path.endsWith(".mkv") ? "video" : "image");
        return {
          rows: page.map(({ item }) => withWho({ ...item, kind: kindOf(item.media_path), sb_full: false, sb_hidden: base.hidden.has(item.id), sb_has_note: false, sb_tag_ids: [], sb_tag_more: 0 }, subjectFilter)),
          next_cursor: start + page.length < rows.length && last ? { created_at_ms: last.item.created_at_ms, item_id: last.item.id, ...(subjectFilter ? { book_when_ms: last.when } : {}) } : null,
          plan: subjectFilter ? "book_when" : "source_items", chunks: 1, scanned: page.length, elapsed_ms: 1,
          // Like the host's open-sync: at most once per subject here (the host: once per 10 minutes).
          ...(subjectFilter && !cursor ? { sync_run_id: open.syncOnPage && !pageSynced.has(subjectFilter) ? (pageSynced.add(subjectFilter), syncRun([subjectFilter])) : null } : {}),
        };
      }
      case "sourcebook.gallery.count":
        if (!subjectFilter && !sourceFilter) return base.handle(command, input, operationId);
        return { total: bookView(input).length, exact: true, elapsed_ms: 1 };
      case "sourcebook.gallery.rows": {
        const answer = base.handle(command, input, operationId) as { rows: Array<Record<string, unknown>> };
        return { ...answer, rows: answer.rows.map((row) => withWho(row, subjectFilter)) };
      }
      case "sourcebook.item.get": {
        const answer = base.handle(command, input, operationId) as Record<string, unknown>;
        const itemId = input.item_id as string;
        const rows = [...subjects.values()].map((subject) => ({ subject, book: books.get(bookKey(subject.subject_id, itemId)) })).filter((row) => row.book);
        const keys = [...new Set(rows.flatMap((row) => [...row.book!.sources, ...row.book!.group_sources]))];
        return {
          ...answer,
          books: rows.map(({ subject, book }) => ({ subject_id: subject.subject_id, in_book: inBook(book), basis: { sources: book!.sources, group_sources: book!.group_sources, added: book!.added }, hidden_in_book: book!.hidden, when_ms: whenOf(itemId, book!), when_basis: book!.upload_at_ms ? "upload" : "download", upload_at_ms: book!.upload_at_ms, rev: book!.rev })),
          sources: keys.map((key) => sources.get(key)).filter(Boolean).map((source) => ({ source_key: source!.source_key, label: source!.label, service: source!.service })),
        };
      }
      case "sourcebook.subjects.list": {
        const list = [...subjects.values()].filter((subject) => input.include_retired || subject.state === "active");
        return { subjects: list.map(entry), elapsed_ms: 1 };
      }
      case "sourcebook.subject.get": {
        const subject = subjects.get(input.subject_id as string);
        if (!subject) throw { code: "NOT_FOUND", message: "This subject is not listed." };
        const linked = linkedSources(subject.subject_id);
        const book = bookOf(subject.subject_id);
        const syncRunId = open.syncOnGet ? syncRun([subject.subject_id]) : null;
        return {
          subject: entry(subject),
          // MT-04: subject.get answers groups and members as SubjectEntry objects (subjects.list answers ids).
          groups: subject.kind === "person" ? groupsOf(subject.subject_id).map((id) => entry(subjects.get(id)!)) : [],
          members: subject.kind === "group" ? membersOf(subject.subject_id).map((id) => entry(subjects.get(id)!)) : [],
          note: notes.has(subject.subject_id) ? { ...notes.get(subject.subject_id)!, updated_at_ms: 1 } : null,
          sources: linked.map((key) => sources.get(key)!).map((source) => ({
            source_key: source.source_key, service: source.service, profile_link: source.profile_link, label: source.label, linked: true, found: source.subscriptions.length > 0,
            subscriptions: source.subscriptions.map((sub) => ({ subscription_id: sub.subscription_id, title: sub.title, active: sub.active, last_checked_at_ms: sub.last_checked_at_ms })),
            items: book.filter(({ book: row }) => row.sources.includes(source.source_key)).length, not_downloaded: 2, synced_at_ms: 1,
          })),
          book: {
            in_book: book.filter(({ book: row }) => inBook(row)).length,
            hidden_in_book: book.filter(({ book: row }) => inBook(row) && row.hidden).length,
            undated: book.filter(({ book: row }) => inBook(row) && !row.upload_at_ms).length,
            last_sync_at_ms: Date.now() - 2 * 60_000,
            sync_run_id: syncRunId,
          },
        };
      }
      case "sourcebook.subscriptions.list": {
        const query = typeof input.query === "string" ? fold(input.query) : "";
        const list = [...sources.values()]
          .filter((source) => source.subscriptions.length > 0)
          .filter((source) => !input.service || source.service === input.service)
          .filter((source) => !query || fold(source.label).includes(query) || fold(source.profile_link).includes(query));
        return {
          sources: list.map((source) => ({
            source_key: source.source_key, service: source.service, profile_link: source.profile_link, profile_id: null, label: source.label,
            subscriptions: source.subscriptions.map((sub) => ({ subscription_id: sub.subscription_id, title: sub.title, source_url: sub.source_url, active: sub.active, canonical_profile_id: null, last_checked_at_ms: sub.last_checked_at_ms })),
            twice: source.subscriptions.length > 1, linked_to: [...links.entries()].filter(([key, on]) => on && key.endsWith(`.${source.source_key}`)).map(([key]) => key.split(".")[0]),
          })),
          total: list.length, elapsed_ms: 1,
        };
      }
      case "sourcebook.subject.define": {
        if (!operationId) throw new Error("writes need an operation id");
        const names = (input.names as Array<{ name: string; match: boolean }>).map((n) => ({ name: n.name.normalize("NFC").replace(/\s+/gu, " ").trim(), match: n.match }));
        const kind = input.kind as Kind;
        if (input.subject_id === null) {
          const similar = [...subjects.values()].filter((subject) => subject.state === "active" && subject.kind === kind && fold(nameOf(subject)) === fold(names[0].name));
          if (similar.length && !input.confirm_duplicate) return { similar: similar.map(entry) };
          const subject: Subject = { subject_id: nextId("1"), kind, names, begin_date: (input.begin_date as string | null) ?? null, state: "active", merged_into: null, rev: 1 };
          subjects.set(subject.subject_id, subject);
          return { subject_id: subject.subject_id, rev: 1, created: true };
        }
        const subject = subjects.get(input.subject_id as string)!;
        if (input.expected_rev !== subject.rev) throw { code: "REV_CONFLICT", message: "The subject changed elsewhere; reload it." };
        const namesChanged = JSON.stringify(subject.names) !== JSON.stringify(names);
        Object.assign(subject, { kind, names, begin_date: (input.begin_date as string | null) ?? null, rev: subject.rev + 1 });
        // A names change of a person in a group starts her book's update (MT-04: define answers sync_run_id).
        const syncs = namesChanged && subject.kind === "person" && groupsOf(subject.subject_id).length > 0;
        return { subject_id: subject.subject_id, rev: subject.rev, created: false, sync_run_id: syncs ? syncRun([subject.subject_id]) : null };
      }
      case "sourcebook.member.set": {
        if (!operationId) throw new Error("writes need an operation id");
        const key = memberKey(input.group_id as string, input.person_id as string);
        const changed = (members.get(key) ?? false) !== input.linked;
        members.set(key, input.linked as boolean);
        return { changed, rev: 1, sync_run_id: changed ? syncRun([input.person_id as string]) : null };
      }
      case "sourcebook.source.link": {
        if (!operationId) throw new Error("writes need an operation id");
        const subjectId = input.subject_id as string;
        const changed: string[] = [];
        const unchanged: string[] = [];
        for (const link of input.profile_links as Array<{ service: string; profile_link: string }>) {
          const source = [...sources.values()].find((entry) => entry.service === link.service && entry.profile_link === link.profile_link)!;
          const key = `${subjectId}.${source.source_key}`;
          if ((links.get(key) ?? false) === input.linked) { unchanged.push(source.source_key); continue; }
          links.set(key, input.linked as boolean);
          changed.push(source.source_key);
          if (!input.linked) for (const { item, book } of bookOf(subjectId)) books.set(bookKey(subjectId, item), { ...book, sources: book.sources.filter((k) => k !== source.source_key) });
        }
        return { changed, unchanged, sync_run_id: changed.length ? syncRun([subjectId]) : null };
      }
      case "sourcebook.book.sync": return startRun("book_sync", operationId, { subjects: 1, sources: 0, subscriptions: 0, members_read: 0, in_library: 0, not_downloaded: 0, added_to_book: 0, left_book: 0, changed: 0, unchanged: 0, refused_over_limit: 0, chunks: 0, cancelled: false, elapsed_ms: 2 }, () => undefined);
      case "sourcebook.book.set": {
        if (!operationId) throw new Error("writes need an operation id");
        const subjectId = input.subject_id as string;
        const changed: string[] = [];
        const unchanged: string[] = [];
        const still: string[] = [];
        for (const item of input.item_ids as string[]) {
          const book = books.get(bookKey(subjectId, item)) ?? { sources: [], group_sources: [], added: false, hidden: false, upload_at_ms: null, rev: 0 };
          const next = { ...book };
          if (input.action === "add") next.added = true;
          if (input.action === "remove_added") next.added = false;
          if (input.action === "hide") next.hidden = true;
          if (input.action === "show") next.hidden = false;
          if (next.added === book.added && next.hidden === book.hidden) { unchanged.push(item); continue; }
          books.set(bookKey(subjectId, item), { ...next, rev: book.rev + 1 });
          changed.push(item);
          if (input.action === "remove_added" && inBook(next)) still.push(item);
        }
        return { changed, unchanged, still_from_source: still, not_found: [], journal_seqs: changed.length ? [1, changed.length] : null, retries: 0 };
      }
      case "sourcebook.bulk.apply": {
        if (!String(input.action).startsWith("book_")) return base.handle(command, input, operationId);
        const subjectId = input.subject_id as string;
        const target = input.target as { item_ids?: string[]; view?: Record<string, unknown> };
        const ids = target.item_ids ?? bookView(target.view!).map((row) => row.item.id);
        const report = { action: input.action, tag_id: "", kind: "book", items: ids.length, changed: 0, already: 0, refused_over_limit: 0, chunks: 1, cancelled: false, undo: "available", elapsed_ms: 3 };
        return startRun("bulk", operationId, report, (changes) => {
          for (const item of ids) {
            const key = bookKey(subjectId, item);
            const book = books.get(key) ?? { sources: [], group_sources: [], added: false, hidden: false, upload_at_ms: null, rev: 0 };
            const next = { ...book, added: input.action === "book_add" ? true : input.action === "book_remove_added" ? false : book.added, hidden: input.action === "book_hide" ? true : input.action === "book_show" ? false : book.hidden };
            if (next.added === book.added && next.hidden === book.hidden) { report.already += 1; continue; }
            changes.push({ kind: "book", key, before: book, after: next });
            books.set(key, { ...next, rev: book.rev + 1 });
            report.changed += 1;
          }
        });
      }
      case "sourcebook.subject.retire": {
        const subject = subjects.get(input.subject_id as string)!;
        const into = input.into_subject_id ? subjects.get(input.into_subject_id as string)! : null;
        if (into && into.kind !== subject.kind) throw { code: "INVALID_INPUT", message: "Only subjects of the same kind can be merged." };
        return startRun("subject_retire", operationId, { action: into ? "merge" : "delete", items: 0, changed: 1, already: 0, refused_over_limit: 0, chunks: 1, cancelled: false, undo: "available", elapsed_ms: 3 }, (changes) => {
          changes.push({ kind: "state", key: subject.subject_id, before: { state: subject.state, merged_into: subject.merged_into, names: subject.names }, after: null });
          if (into) {
            changes.push({ kind: "state", key: into.subject_id, before: { state: into.state, merged_into: into.merged_into, names: into.names }, after: null });
            into.names = [...into.names, ...subject.names.filter((n) => !into.names.some((m) => fold(m.name) === fold(n.name)))];
          }
          subject.state = into ? "merged" : "deleted";
          subject.merged_into = into?.subject_id ?? null;
        });
      }
      case "sourcebook.bulk.undo": {
        const changes = ownRuns.get(input.run_id as string);
        if (!changes) return base.handle(command, input, operationId);
        const report = { action: "undo", tag_id: "", kind: "book", items: changes.length, changed: 0, already: 0, refused_over_limit: 0, chunks: 1, cancelled: false, undo: "not_available", elapsed_ms: 2 };
        return startRun("bulk_undo", operationId, report, () => {
          for (const change of [...changes].reverse()) {
            if (change.kind === "book") books.set(change.key, change.before as Book);
            if (change.kind === "state") Object.assign(subjects.get(change.key)!, change.before as Partial<Subject>);
            report.changed += 1;
          }
        });
      }
      case "sourcebook.note.set": {
        if (typeof input.subject_id !== "string") return base.handle(command, input, operationId);
        const current = notes.get(input.subject_id)?.rev ?? 0;
        if (input.expected_rev !== current) throw { code: "REV_CONFLICT", message: `The note changed elsewhere (now revision ${current}); reload it.` };
        notes.set(input.subject_id, { text: input.text as string, rev: current + 1 });
        return { subject_id: input.subject_id, rev: current + 1, saved_at_ms: 1, journal_seq: base.calls.length };
      }
      default: return base.handle(command, input, operationId);
    }
  }

  const api = {
    ...base,
    handle,
    subjects, members, sources, links, books, notes, open, subjectFailures: failures,
    of: (command: string) => base.calls.filter((call: Call) => call.command === command),
    /** Seeds a subject; persons may be put into groups with `groups`. */
    subject(kind: Kind, names: string[], options: { groups?: string[]; begin?: string; match?: boolean[] } = {}) {
      const subject: Subject = { subject_id: nextId("1"), kind, names: names.map((name, index) => ({ name, match: options.match?.[index] ?? true })), begin_date: options.begin ?? null, state: "active", merged_into: null, rev: 1 };
      subjects.set(subject.subject_id, subject);
      for (const group of options.groups ?? []) members.set(memberKey(group, subject.subject_id), true);
      return subject.subject_id;
    },
    /** Seeds a profile link with its subscriptions (none: "Not found in your subscriptions") and its member items. */
    source(service: string, profileLink: string, label: string, items: string[], subscriptions = 1) {
      const key = (seq += 1, `k${String(seq).padStart(31, "0")}`);
      sources.set(key, {
        source_key: key, service, profile_link: profileLink, label, items,
        subscriptions: Array.from({ length: subscriptions }, (_, index) => ({ subscription_id: nextId("3"), title: label, source_url: `https://example.org/${label}/${index}`, active: true, last_checked_at_ms: new Date(2026, 10, 30, 14, 5 + index).getTime() })),
      });
      return key;
    },
    link(subjectId: string, sourceKey: string) {
      links.set(`${subjectId}.${sourceKey}`, true);
    },
    /** Puts items in a book directly (from a source key, by hand, hidden, with an upload date). */
    book(subjectId: string, items: string[], how: { source?: string; groupSource?: string; added?: boolean; hidden?: boolean; upload?: number | null } = {}) {
      for (const item of items) {
        const current = books.get(bookKey(subjectId, item)) ?? { sources: [], group_sources: [], added: false, hidden: false, upload_at_ms: null, rev: 0 };
        books.set(bookKey(subjectId, item), {
          sources: how.source ? [...current.sources, how.source] : current.sources,
          group_sources: how.groupSource ? [...current.group_sources, how.groupSource] : current.group_sources,
          added: how.added ?? current.added, hidden: how.hidden ?? current.hidden, upload_at_ms: how.upload === undefined ? current.upload_at_ms : how.upload, rev: current.rev + 1,
        });
      }
    },
    reset() {
      base.reset();
      subjects.clear(); members.clear(); sources.clear(); links.clear(); books.clear(); notes.clear(); ownRuns.clear();
      open.syncOnGet = false;
      open.syncOnPage = false;
      pageSynced.clear();
      open.lastSync = null;
      open.runningReads = 1;
      for (const name of Object.keys(failures)) delete failures[name];
    },
  };
  return api;
}

export type SubjectsFake = ReturnType<typeof createSubjectsFake>;
