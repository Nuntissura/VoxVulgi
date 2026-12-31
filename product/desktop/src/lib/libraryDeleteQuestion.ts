// The confirmation of a media delete (WP-0354 K10, K13). Network storage has no Recycle Bin, so a
// file there is deleted for good, and only when this question named it; a file whose location is
// not known now is never deleted; local files keep the chosen method.

import type { LibraryFileDeleteReceipt } from "../components/archiver/FileDeletionResults";

type PlannedFile = {
  path: string; path_key: string; storage: "local" | "network" | "unknown"; bytes: number | null;
  file_identity?: string | null;
  selected_item_ids: string[]; affected_item_ids: string[]; subscriptions: { id: string; name: string }[];
  restorable_item_ids: string[]; possible_duplicate_paths: string[];
};
export type LibraryDeletePlan = { requested: number; local: number; network: string[]; unknown: string[]; shared: string[]; files?: PlannedFile[]; known_bytes?: number };

export type LibraryDeleteQuestion = { title: string; question: string; okLabel: string; files?: PlannedFile[] };

type DeleteRequest = LibraryDeleteQuestion & {
  /** What is deleted when the question is confirmed: never a file of unknown location. */
  itemIds: string[];
  /** The records the question names as being on network storage. */
  networkIds: string[];
};

const files = (count: number) => `${count} selected media file${count === 1 ? "" : "s"}`;
const KEPT = "VoxVulgi keeps the metadata and never downloads them again by itself.";

/** `again` asks about files that were found on network storage only while they were deleted. */
export function libraryDeleteRequest(itemIds: string[], plan: LibraryDeletePlan, permanent: boolean, again = false): DeleteRequest {
  const unknown = new Set(plan.unknown);
  const network = new Set(plan.network);
  const deleted = itemIds.filter((id) => !unknown.has(id));
  const networkIds = deleted.filter((id) => network.has(id));
  if (plan.files?.length) {
    const targets = plan.files.filter(file => file.storage !== "unknown");
    const nas = targets.filter(file => file.storage === "network").length;
    const recycle = permanent ? 0 : targets.length - nas;
    const physical = targets.length;
    const affected = new Set(targets.flatMap(file => file.affected_item_ids));
    const missing = targets.filter(file => !file.restorable_item_ids.length).length;
    const size = targets.reduce((n, file) => n + (file.bytes ?? 0), 0);
    const summary = [
      recycle ? `Recycle ${recycle} local file${recycle === 1 ? "" : "s"}.` : "",
      physical > recycle ? `Permanently delete ${physical - recycle} file${physical - recycle === 1 ? "" : "s"}.` : "",
      nas ? `${nas} on network storage. No Recycle Bin.` : "",
      affected.size > physical ? `${affected.size} library records share these files.` : "",
      unknown.size ? `${unknown.size} unavailable, skipped.` : "",
      missing ? `${missing} without a replacement source.` : "",
      `${targets.some(file => file.bytes === null) ? "Known size" : "File size"} ${size < 1048576 ? size.toLocaleString() + " bytes" : (size / 1048576).toLocaleString(undefined,{maximumFractionDigits:1}) + " MiB"}.`,
      "Keep thumbnails and details. Skip automatic downloads.",
    ];
    return {
      itemIds: deleted, networkIds, files: plan.files,
      question: summary.filter(Boolean).join(" "),
      title: `Delete ${physical} file${physical === 1 ? "" : "s"}?`,
      okLabel: !recycle ? "Delete permanently" : nas ? "Recycle and delete permanently" : "Move to Recycle Bin",
    };
  }
  const onNetwork = networkIds.length;
  const local = deleted.length - onNetwork;
  let question: string;
  if (permanent) {
    const where = onNetwork > 0 ? ` ${onNetwork} of them ${onNetwork === 1 ? "is" : "are"} on network storage and ${onNetwork === 1 ? "is" : "are"} deleted there.` : "";
    question = `Permanently delete ${files(deleted.length)}? They cannot be restored from the Recycle Bin.${where}`;
  } else if (onNetwork === 0) {
    question = `Move ${files(deleted.length)} to the OS Recycle Bin? They keep using storage until the Recycle Bin is emptied.`;
  } else if (local === 0) {
    question = `Permanently delete ${files(onNetwork)}? ${onNetwork === 1 ? "It is" : "They are"} on network storage, which has no Recycle Bin, and ${onNetwork === 1 ? "is" : "are"} deleted there for good.`;
  } else {
    question = `Move ${local} selected local file${local === 1 ? "" : "s"} to the OS Recycle Bin and permanently delete ${onNetwork} on network storage? Network storage has no Recycle Bin: ${onNetwork === 1 ? "that file is" : "those files are"} deleted there for good.`;
  }
  if (again) {
    const one = itemIds.length === 1;
    question = `${one ? "One file was" : `${itemIds.length} files were`} found on network storage only while deleting and ${one ? "was" : "were"} not deleted. ${question}`;
  }
  if (unknown.size > 0) {
    const one = unknown.size === 1;
    question += ` It is not known now where ${unknown.size} of the selected files ${one ? "is" : "are"}, for example because a drive is not connected: ${one ? "it is" : "they are"} not deleted.`;
  }
  const shared = plan.shared.filter((id) => !unknown.has(id)).length;
  if (shared > 0) {
    question += ` ${shared} of these files also ${shared === 1 ? "belongs" : "belong"} to another library record, which loses its file too.`;
  }
  return {
    itemIds: deleted, networkIds, question: `${question} ${KEPT}`,
    title: permanent || onNetwork > 0 ? "Permanently delete selected media" : "Delete selected media",
    okLabel: permanent || local === 0 ? "Delete permanently" : onNetwork > 0 ? "Recycle and delete permanently" : "Move to Recycle Bin",
  };
}

export type LibraryDeleteRun = {
  canceled: boolean;
  receipts: LibraryFileDeleteReceipt[];
  deleted: number;
  already_deleted: number;
  failed: number;
  /** Files that were not deleted because their location is not known. */
  unknown: number;
  processed: number;
  error: string | null;
};

const BATCH = 500;
const ROUNDS = 3;
const NOT_CONFIRMED = "network_delete_not_confirmed";

/** Asks, deletes what was confirmed, and asks again for files found on network storage since. */
export async function deleteLibraryFiles(request: {
  itemIds: string[];
  mode: "trash" | "permanent";
  note?: string;
  call: <T>(command: string, args: Record<string, unknown>) => Promise<T>;
  ask: (question: LibraryDeleteQuestion) => Promise<boolean>;
  onProgress?: (run: LibraryDeleteRun) => void;
}): Promise<LibraryDeleteRun> {
  const run: LibraryDeleteRun = { canceled: false, receipts: [], deleted: 0, already_deleted: 0, failed: 0, unknown: 0, processed: 0, error: null };
  const unknown = new Set<string>();
  let pending = request.itemIds;
  for (let round = 0; pending.length > 0 && round < ROUNDS; round += 1) {
    let plan: LibraryDeletePlan;
    try {
      plan = await request.call<LibraryDeletePlan>("library_file_delete_plan", { itemIds: pending });
    } catch (error) {
      run.error = `Could not check where the files are, so they were not deleted. ${String(error)}`;
      run.failed += round > 0 ? pending.length : 0;
      return run;
    }
    plan.unknown.forEach((id) => unknown.add(id));
    run.unknown = unknown.size;
    const wanted = libraryDeleteRequest(pending, plan, request.mode === "permanent", round > 0);
    if (wanted.itemIds.length === 0) break;
    if (!await request.ask({ title: wanted.title, question: wanted.question + (request.note ?? ""), okLabel: wanted.okLabel, files: wanted.files })) {
      run.canceled = round === 0;
      if (round > 0) run.failed += wanted.itemIds.length;
      break;
    }
    const network = new Set(wanted.networkIds);
    const refused: string[] = [];
    for (let offset = 0; offset < wanted.itemIds.length; offset += BATCH) {
      const itemIds = wanted.itemIds.slice(offset, offset + BATCH);
      const batch = new Set(itemIds);
      try {
        const receipt = await request.call<LibraryFileDeleteReceipt>("library_file_delete", {
          itemIds, mode: request.mode, networkConfirmedItemIds: itemIds.filter((id) => network.has(id)),
          ...(plan.files && { confirmedFiles: plan.files.filter(file => file.selected_item_ids.some(id => batch.has(id))) }),
        });
        run.receipts.push(receipt);
        const again = receipt.results.filter((result) => result.outcome === NOT_CONFIRMED).map((result) => result.item_id);
        refused.push(...again);
        run.deleted += receipt.deleted;
        run.already_deleted += receipt.already_deleted;
        run.failed += receipt.failed - again.length;
        run.processed += receipt.requested - again.length;
        request.onProgress?.(run);
      } catch (error) {
        run.error = String(error);
        run.failed += refused.length;
        return run;
      }
    }
    pending = refused;
    if (round === ROUNDS - 1) run.failed += refused.length;
  }
  return run;
}
