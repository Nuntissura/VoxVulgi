import { useEffect, useRef, useState } from "react";
import { SB_IDS, groupDigits, idFor } from "./galleryModel";
import { toSourcebookError } from "./sourcebookApi";
import type { SetStatus } from "./UnplacedShelf";
import {
  MAX_ATTACHMENTS,
  MAX_PICTURE_BYTES,
  PART_BYTES,
  PASTE_REFUSED,
  PICTURE_TYPES,
  addAttachment,
  fromBase64,
  isOneLink,
  localDayText,
  putAttachmentPart,
  readAttachment,
  setAttachment,
  sha256Hex,
  sizeText,
  toBase64,
  type AttachmentAddAnswer,
  type EventAttachment,
} from "./calendarApi";

/**
 * WP-0362 attachments (VV-0362-POLICY-037, 038, TD-040, TD-041; decision attachments; mock-up states event, event-attach): the
 * paste event only (its clipboardData; no clipboard permission and no clipboard read call): one picture file (PNG, JPEG, WebP
 * or GIF) becomes a picture attachment, text that is exactly one http or https link a link attachment, anything else is refused
 * with one sentence and nothing is saved. A picture travels through the command registry in parts of at most 65,536 raw bytes
 * (sourcebook.calendar.attachment.part), then sourcebook.calendar.attachment.add with its SHA-256 and size. Links are text with
 * Copy and are never opened; pictures load through sourcebook.calendar.attachment.read (the first six until "Show all
 * attachments"). Remove marks an attachment removed and keeps its file, with Undo.
 */
export type PasteContent = { kind: "picture"; file: File } | { kind: "link"; link: string } | { kind: "refused" };

/** What a paste holds, from its clipboardData alone. */
export function pasteContent(data: Pick<DataTransfer, "files" | "getData"> | null | undefined): PasteContent {
  if (!data) return { kind: "refused" };
  const files = Array.from(data.files ?? []);
  if (files.length === 1 && (PICTURE_TYPES as readonly string[]).includes(files[0].type)) return { kind: "picture", file: files[0] };
  if (files.length) return { kind: "refused" };
  const text = data.getData("text/plain") ?? "";
  return isOneLink(text) ? { kind: "link", link: text.trim() } : { kind: "refused" };
}

/** True when a paste lands in a field that takes text itself (the add line, the link field, a note). */
export function pasteInField(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null;
  if (!element || typeof element.tagName !== "string") return false;
  return ["INPUT", "TEXTAREA", "SELECT"].includes(element.tagName) || element.isContentEditable === true;
}

export const PICTURE_TOO_LARGE = "A pasted picture is at most 10 MiB.";
export const ATTACHMENTS_FULL = `An event holds at most ${MAX_ATTACHMENTS} attachments; remove one first.`;

/** Sends a picture in parts and adds it to the event. `onPart` reports parts sent. */
export async function uploadPicture(eventId: string, file: Blob, onPart?: (sent: number, total: number) => void, newId: () => string = () => crypto.randomUUID()): Promise<AttachmentAddAnswer> {
  if (file.size <= 0 || file.size > MAX_PICTURE_BYTES) throw new Error(PICTURE_TOO_LARGE);
  const bytes = new Uint8Array(await file.arrayBuffer());
  const sha256 = await sha256Hex(bytes);
  const total = Math.max(1, Math.ceil(bytes.length / PART_BYTES));
  const uploadId = newId();
  onPart?.(0, total);
  for (let index = 0; index < total; index += 1) {
    await putAttachmentPart(uploadId, index, total, toBase64(bytes.subarray(index * PART_BYTES, (index + 1) * PART_BYTES)));
    onPart?.(index + 1, total);
  }
  return addAttachment({ event_id: eventId, upload_id: uploadId, sha256, size: bytes.length });
}

/** Saves what a paste holds on an event; the status line says what happened (with Undo) or why nothing was saved. */
export async function attachPasted(eventId: string, content: PasteContent, setStatus: SetStatus, onPart?: (sent: number, total: number) => void): Promise<boolean> {
  if (content.kind === "refused") { setStatus({ text: PASTE_REFUSED, tone: "stop" }); return false; }
  try {
    const added = content.kind === "link" ? await addAttachment({ event_id: eventId, link: content.link }) : await uploadPicture(eventId, content.file, onPart);
    setStatus({
      text: added.kind === "link" ? "Saved: link attached." : `Saved: picture attached (${sizeText(added.size)}).`,
      tone: "ok",
      undo: async () => { await setAttachment(added.attachment_id, "removed"); return "Undone: the attachment is removed; its file stays."; },
    });
    return true;
  } catch (error) {
    const failure = toSourcebookError(error);
    setStatus({ text: failure.message, tone: "stop", code: failure.code });
    return false;
  }
}

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** Reads a picture attachment in parts of at most 65,536 bytes and makes it an object URL. */
async function pictureUrl(attachment: EventAttachment): Promise<string> {
  const parts: Uint8Array[] = [];
  let offset = 0;
  let type = attachment.type ?? "png";
  for (let calls = 0; calls < 200; calls += 1) {
    const answer = await readAttachment(attachment.attachment_id, offset, PART_BYTES);
    const bytes = fromBase64(answer.data_base64);
    parts.push(bytes);
    offset += bytes.length;
    type = answer.type || type;
    if (answer.eof || !bytes.length) break;
  }
  const mime = type.includes("/") ? type : `image/${type === "jpg" ? "jpeg" : type}`;
  return URL.createObjectURL(new Blob(parts as BlobPart[], { type: mime }));
}

const SHOWN_PICTURES = 6;

export function EventAttachments({ eventId, attachments, active, setStatus, onChanged }: {
  eventId: string;
  attachments: readonly EventAttachment[];
  /** The page is on screen: Ctrl+V attaches to this event. */
  active: boolean;
  setStatus: SetStatus;
  onChanged: () => void;
}) {
  const live = attachments.filter((entry) => entry.state === "active");
  const [formOpen, setFormOpen] = useState(false);
  const [link, setLink] = useState("");
  const [refused, setRefused] = useState<string | null>(null);
  const [sending, setSending] = useState<{ sent: number; total: number } | null>(null);
  const [showAll, setShowAll] = useState(false);
  const [urls, setUrls] = useState<ReadonlyMap<string, string>>(() => new Map());
  const [large, setLarge] = useState<string | null>(null);
  const [copied, setCopied] = useState<{ id: string; ok: boolean } | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const changed = useRef(onChanged);
  changed.current = onChanged;

  const save = async (content: PasteContent) => {
    setRefused(null);
    if (content.kind === "refused") { setRefused(PASTE_REFUSED); return; }
    if (live.length >= MAX_ATTACHMENTS) { setRefused(ATTACHMENTS_FULL); return; }
    const ok = await attachPasted(eventId, content, (status) => { if (status?.tone === "stop") setRefused(status.text); setStatus(status); }, (sent, total) => setSending({ sent, total }));
    setSending(null);
    if (ok) { setLink(""); setFormOpen(false); changed.current(); }
  };
  const saveRef = useRef(save);
  saveRef.current = save;

  useEffect(() => {
    if (!active) return;
    const onPaste = (event: ClipboardEvent) => {
      if (pasteInField(event.target)) return;
      event.preventDefault();
      void saveRef.current(pasteContent(event.clipboardData));
    };
    document.addEventListener("paste", onPaste);
    return () => document.removeEventListener("paste", onPaste);
  }, [active, eventId]);

  // The first six pictures (all after Show all attachments) load as object URLs, released when the page goes.
  const pictures = live.filter((entry) => entry.kind === "picture");
  const wanted = (showAll ? pictures : pictures.slice(0, SHOWN_PICTURES)).map((entry) => entry.attachment_id).join("\n");
  useEffect(() => {
    let alive = true;
    const made: string[] = [];
    for (const entry of pictures.filter((picture) => wanted.split("\n").includes(picture.attachment_id))) {
      if (urls.has(entry.attachment_id)) continue;
      pictureUrl(entry).then((url) => {
        if (!alive) { URL.revokeObjectURL(url); return; }
        made.push(url);
        setUrls((current) => new Map(current).set(entry.attachment_id, url));
      }).catch(() => undefined);
    }
    return () => { alive = false; };
  }, [wanted]);
  const urlsRef = useRef(urls);
  urlsRef.current = urls;
  useEffect(() => () => { for (const url of urlsRef.current.values()) URL.revokeObjectURL(url); }, []);

  async function remove(entry: EventAttachment) {
    try {
      await setAttachment(entry.attachment_id, "removed");
      setStatus({ text: "Removed the attachment; its file stays.", tone: "ok", undo: async () => { await setAttachment(entry.attachment_id, "active"); changed.current(); return "Undone: the attachment is back."; } });
      changed.current();
    } catch (error) {
      const failure = toSourcebookError(error);
      setStatus({ text: failure.message, tone: "stop", code: failure.code });
    }
  }

  let pictureNumber = 0;
  return <section className="sb-evsec" aria-label="Attached" data-testid="sb-event-attachments">
    <h3>Attached: {groupDigits(live.length)}
      <button type="button" className="sb-btn-small" aria-expanded={formOpen} data-agent-action-id={SB_IDS.eventAttach} data-agent-effect-class="read_only" onClick={() => { setFormOpen((open) => !open); setRefused(null); }}>Attach…</button>
    </h3>
    {refused ? <div className="sb-attrefuse" role="alert" data-testid="sb-event-attach-refused">{refused}</div> : null}
    {live.map((entry, index) => {
      const n = index + 1;
      if (entry.kind === "link") {
        const id = idFor(SB_IDS.eventAttachmentCopy, String(n));
        return <div key={entry.attachment_id} className="sb-attrow" data-testid="sb-event-attachment">
          <span>Link</span><span className="sb-attlink">{entry.link}</span>
          <button type="button" className="sb-btn-small" aria-label="Copy link" data-agent-action-id={id} data-agent-effect-class="read_only" onClick={() => void copyText(entry.link ?? "").then((ok) => setCopied({ id, ok }))}>Copy</button>
          {copied?.id === id ? <span className={copied.ok ? "sb-ok" : "sb-warn"} role="status">{copied.ok ? "Copied" : "Could not copy"}</span> : null}
          <button type="button" className="sb-btn-small" data-agent-action-id={idFor(SB_IDS.eventAttachmentRemove, String(n))} data-agent-effect-class="reversible_state_change" onClick={() => void remove(entry)}>Remove</button>
        </div>;
      }
      pictureNumber += 1;
      const url = urls.get(entry.attachment_id);
      const hiddenPicture = !showAll && pictureNumber > SHOWN_PICTURES;
      return <div key={entry.attachment_id} className="sb-attrow" data-testid="sb-event-attachment">
        <button type="button" className="sb-attthumb" aria-label="Show the pasted picture large" aria-pressed={large === entry.attachment_id} data-agent-action-id={idFor(SB_IDS.eventAttachmentOpen, String(n))} data-agent-effect-class="read_only"
          onClick={() => setLarge((current) => (current === entry.attachment_id ? null : entry.attachment_id))}>
          {url ? <img src={url} alt="" draggable={false} /> : <span className="sb-muted">{hiddenPicture ? "…" : "Loading"}</span>}
        </button>
        <span>Picture · {entry.type ?? "?"} · {sizeText(entry.size)} · added {localDayText(entry.added_at_ms)}</span>
        <button type="button" className="sb-btn-small" data-agent-action-id={idFor(SB_IDS.eventAttachmentRemove, String(n))} data-agent-effect-class="reversible_state_change" onClick={() => void remove(entry)}>Remove</button>
        {large === entry.attachment_id && url ? <img className="sb-attlarge" src={url} alt="Pasted picture" draggable={false} /> : null}
      </div>;
    })}
    {!showAll && pictures.length > SHOWN_PICTURES ? <button type="button" className="sb-btn-small" data-agent-action-id={SB_IDS.eventAttachmentsAll} data-agent-effect-class="read_only" onClick={() => setShowAll(true)}>Show all attachments</button> : null}
    {sending ? <div className="sb-runline" role="status" data-testid="sb-event-attach-progress"><span className="sb-spin" aria-hidden="true" />Attaching the picture: part {groupDigits(sending.sent)} of {groupDigits(sending.total)}…</div> : null}
    {formOpen ? <div className="sb-attform" role="group" aria-label="Attach">
      <label htmlFor="sb-event-attach-link-input">Link</label>
      <input id="sb-event-attach-link-input" type="text" value={link} placeholder="https://…" spellCheck={false} data-agent-action-id={SB_IDS.eventAttachLink} data-agent-effect-class="read_only" data-agent-input-kind="text"
        onChange={(event) => setLink(event.currentTarget.value)} onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); void save(link.trim() ? (isOneLink(link) ? { kind: "link", link: link.trim() } : { kind: "refused" }) : { kind: "refused" }); } }} />
      <button type="button" data-agent-action-id={SB_IDS.eventAttachChoose} data-agent-effect-class="read_only" onClick={() => fileRef.current?.click()}>Choose picture…</button>
      <input ref={fileRef} type="file" accept={PICTURE_TYPES.join(",")} hidden aria-hidden="true" tabIndex={-1}
        onChange={(event) => { const file = event.currentTarget.files?.[0]; event.currentTarget.value = ""; if (file) void save((PICTURE_TYPES as readonly string[]).includes(file.type) ? { kind: "picture", file } : { kind: "refused" }); }} />
      <button type="button" className="btn-primary" disabled={!link.trim() || sending !== null} data-agent-action-id={SB_IDS.eventAttachSave} data-agent-effect-class="reversible_state_change"
        onClick={() => void save(isOneLink(link) ? { kind: "link", link: link.trim() } : { kind: "refused" })}>Save</button>
      <button type="button" data-agent-action-id={SB_IDS.eventAttachCancel} data-agent-effect-class="read_only" onClick={() => { setFormOpen(false); setLink(""); setRefused(null); }}>Cancel</button>
    </div> : null}
    <div className="sb-pastezone" role="note" aria-label="Paste target"><strong>Ctrl+V</strong><span>on this page attaches a link or a picture; text is not read.</span></div>
  </section>;
}
