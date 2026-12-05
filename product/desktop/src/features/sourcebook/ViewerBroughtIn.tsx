import { useEffect, useState } from "react";
import { SB_IDS, groupDigits, idFor } from "./galleryModel";
import { readSourcebookItem, type ItemBroughtIn, type OldListRow } from "./sourcebookApi";
import { LANE_WORDS, LEDGER_WORDS, OLD_LIST_NOTE, basisPhrase, claimDayText, type AdoptLane } from "./adoptApi";

/**
 * WP-0365 viewer block (VV-0365-POLICY-028, TD-039): "Brought in: <old job> · Kept · Date from the old list: 4 Apr 2026
 * (from the seed name)" and the disclosure "Old list" with each list row's old page link, picture link, old title or
 * label, old file name, source family and account. Links are shown as text with Copy; VoxVulgi never opens them. The
 * block sits in the viewer's scrolling facts panel, so the picture keeps its WP-0360 D1 height.
 */
type Field = { key: string; label: string; value: string; link: boolean };

/** The rows of one old list row, in the mock-up's order and with its labels (VV-0365-POLICY-042 g); empty fields are left out. */
export function oldListFields(row: OldListRow): Field[] {
  const source = row.source ?? {};
  const fields: Array<Field | null> = [
    textField("old_page", "Old page", source.source_status_url ?? source.source_url, true),
    textField("picture_link", "Picture link", source.direct_url, true),
    textField("old_title", "Old title", source.source_page_title ?? source.event_label, false),
    textField("old_file_name", "Old file name", row.original_filename ?? row.canonical_filename, false),
    textField("source_family", "Source family", source.source_family, false),
    textField("account", "Account", source.source_account, false),
  ];
  return fields.filter((field): field is Field => field !== null);
}

function textField(key: string, label: string, value: string | null | undefined, link: boolean): Field | null {
  const text = typeof value === "string" ? value.trim() : "";
  return text ? { key, label, value: text, link } : null;
}

/** "media items list, line 1,204". */
export const oldRowHead = (row: Pick<OldListRow, "ledger" | "line">) => `${LEDGER_WORDS[row.ledger] ?? row.ledger} list, line ${groupDigits(row.line)}`;

/** "Kept", or "Your rejects (also kept)" for a picture found in two folders. */
export function laneText(entry: Pick<ItemBroughtIn, "lane" | "lanes">): string {
  const primary = LANE_WORDS[entry.lane as AdoptLane] ?? entry.lane;
  const others = (entry.lanes ?? []).filter((lane) => lane !== entry.lane).map((lane) => (LANE_WORDS[lane as AdoptLane] ?? lane).toLowerCase());
  return others.length ? `${primary} (also ${others.join(", ")})` : primary;
}

/** "Date from the old list: 4 Apr 2026 (from the seed name)", never a confirmed date (VV-0365-POLICY-017). */
export function claimedText(entry: Pick<ItemBroughtIn, "claim_day" | "claim_day_basis">): string {
  const day = claimDayText(entry.claim_day);
  if (!day) return "No date in the old list";
  const basis = basisPhrase(entry.claim_day_basis);
  return `Date from the old list: ${day}${basis ? ` ${basis}` : ""}`;
}

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

export function ViewerBroughtIn({ itemId }: { itemId: string }) {
  const [state, setState] = useState<{ itemId: string; entries: ItemBroughtIn[] } | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [copied, setCopied] = useState<{ id: string; ok: boolean } | null>(null);
  useEffect(() => {
    let live = true;
    setOpen(null);
    setCopied(null);
    readSourcebookItem(itemId)
      .then((answer) => { if (live) setState({ itemId, entries: Array.isArray(answer.brought_in) ? answer.brought_in : [] }); })
      .catch(() => { if (live) setState({ itemId, entries: [] }); });
    return () => { live = false; };
  }, [itemId]);
  const entries = state?.itemId === itemId ? state.entries : [];
  if (!entries.length) return null;
  let copyNumber = 0;
  return <dl className="sb-facts sb-bifacts" data-testid="sb-viewer-brought-in" data-agent-action-id={SB_IDS.viewerBroughtIn} data-agent-effect-class="read_only">
    {entries.map((entry) => {
      const rows = entry.claims ?? [];
      const dropped = Math.max(0, entry.claims_dropped ?? 0);
      const isOpen = open === entry.batch_id;
      return <div key={entry.batch_id} className="sb-fact">
        <dt>Brought in</dt>
        <dd className="sb-biline">
          <span className="sb-batchname" title={entry.label}>{entry.label}</span>
          <span className="sb-sep"> · </span>{laneText(entry)}
          <span className="sb-sep"> · </span><span className="sb-bi-claimed">{claimedText(entry)}</span>
          {rows.length ? <details className="sb-oldlist" open={isOpen}>
            <summary data-agent-action-id={SB_IDS.viewerOldList} data-agent-effect-class="read_only" aria-expanded={isOpen}
              onClick={(event) => { event.preventDefault(); setOpen(isOpen ? null : entry.batch_id); }}>
              Old list ({groupDigits(rows.length)} {rows.length === 1 ? "row" : "rows"}{dropped ? `; ${groupDigits(dropped)} more not kept` : ""})
            </summary>
            {isOpen ? <>
              {rows.map((row) => <div key={`${row.ledger}-${row.line}`} className="sb-oldrow" data-testid="sb-viewer-old-row">
                <div className="sb-oldhead">{oldRowHead(row)}</div>
                <dl>
                  {oldListFields(row).map((field) => {
                    if (!field.link) return <div key={field.key} className="sb-fact"><dt>{field.label}</dt><dd className={field.key === "old_file_name" ? "sb-oldlink" : undefined}>{field.value}</dd></div>;
                    copyNumber += 1;
                    const id = idFor(SB_IDS.viewerBroughtInCopy, `${field.key}.${copyNumber}`);
                    return <div key={field.key} className="sb-fact"><dt>{field.label}</dt><dd>
                      <span className="sb-oldlink">{field.value}</span>
                      <button type="button" aria-label={field.key === "old_page" ? "Copy old page link" : "Copy picture link"} data-agent-action-id={id} data-agent-effect-class="read_only"
                        onClick={() => void copyText(field.value).then((ok) => setCopied({ id, ok }))}>Copy</button>
                      {copied?.id === id ? <span className={copied.ok ? "sb-savestate" : "sb-saveerror"} role="status">{copied.ok ? "Copied" : "Could not copy"}</span> : null}
                    </dd></div>;
                  })}
                </dl>
              </div>)}
              <p className="sb-oldnote">{OLD_LIST_NOTE}</p>
            </> : null}
          </details> : null}
        </dd>
      </div>;
    })}
  </dl>;
}
