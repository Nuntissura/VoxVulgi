import type { LibraryItem } from "../../components/archiver/libraryTypes";
import type { GalleryEventMark } from "./calendarApi";
import type { RowBook } from "./sourcebookApi";

export type GalleryKind = "all" | "pictures" | "videos" | "favourites" | "hidden";
export type MediaKind = "image" | "video" | "audio" | "other";
/**
 * A gallery row: lean from sourcebook.gallery.page (sb_full false: no canonical service, title as stored, a
 * `kind`), or full from sourcebook.gallery.rows (the engine's hydrated library row, sb_full true).
 */
export type GalleryItem = LibraryItem & {
  scrape_id?: string | null; sb_hidden?: boolean; sb_has_note?: boolean; sb_full?: boolean; kind?: MediaKind | null;
  /** WP-0360 tile marks: linked tags of kind tag (at most 8, newest link first) and how many more; "note" for a note-only Find hit. */
  sb_tag_ids?: string[]; sb_tag_more?: number; sb_match?: string | null;
  /** WP-0361 marks: up to 3 subjects whose book holds the item and how many more; with a Subject filter, that book's row. */
  sb_who?: string[]; sb_who_more?: number; sb_book?: RowBook | null;
  /** WP-0362 (VV-0362-TD-034): the event the item sits on (confirmed or by date), or null. */
  sb_event?: GalleryEventMark | null;
};

export const SB_IDS = {
  navigation: "navigation.sourcebook",
  tab: "sb-tab-gallery",
  help: "sb-help-gallery",
  helpClose: "sb-help-gallery-close",
  find: "sb-gallery-find",
  captions: "sb-gallery-captions",
  size: "sb-gallery-size",
  slideshow: "sb-gallery-slideshow",
  viewerClose: "sb-viewer-close",
  viewerPrevious: "sb-viewer-previous",
  viewerNext: "sb-viewer-next",
  viewerSlideshow: "sb-viewer-slideshow",
  viewerFavourite: "sb-viewer-favourite",
  viewerHelp: "sb-viewer-help",
  viewerHelpClose: "sb-viewer-help-close",
  viewerNote: "sb-viewer-note",
  viewerNoteSave: "sb-viewer-note-save",
  viewerNoteUndo: "sb-viewer-note-undo",
  viewerNoteReload: "sb-viewer-note-reload",
  viewerHide: "sb-viewer-hide",
  viewerUnhide: "sb-viewer-unhide",
  viewerHideUndo: "sb-viewer-hide-undo",
  // WP-0364 interface.frontend.ids (Options > Diagnostics > Sourcebook safety copy; gallery Send to Facial…).
  safetyCheck: "sb-safety-check",
  safetyRestoreOpen: "sb-safety-restore-open",
  safetyRestorePreview: "sb-safety-restore-preview",
  safetyRestoreRun: "sb-safety-restore-run",
  safetyRestorePartial: "sb-safety-restore-partial",
  safetyRestoreCancel: "sb-safety-restore-cancel",
  safetyRestoreMore: "sb-safety-restore-more",
  safetyUpkeepRun: "sb-safety-upkeep-run",
  facial: "sb-gallery-facial",
  facialMake: "sb-gallery-facial-make",
  facialCancel: "sb-gallery-facial-cancel",
  facialCopyPath: "sb-gallery-facial-copy-path",
  // WP-0360 interface.frontend.ids and VV-0360-TD-037; ids ending in "." are prefixes for a tag, album or item id.
  tagMenu: "sb-gallery-tag-menu",
  albumMenu: "sb-gallery-album-menu",
  select: "sb-gallery-select",
  filterTag: "sb-gallery-filter-tag.",
  filterAlbum: "sb-gallery-filter-album.",
  tagView: "sb-gallery-tag-view",
  albumView: "sb-gallery-album-view",
  albumNew: "sb-gallery-album-new",
  albumNewName: "sb-album-new-name",
  tagsManage: "sb-gallery-tags-manage",
  albumsManage: "sb-gallery-albums-manage",
  tagFilterSearch: "sb-tag-filter-search",
  albumFilterSearch: "sb-album-filter-search",
  filterRemove: "sb-gallery-filter-remove.",
  filtersClear: "sb-gallery-filters-clear",
  tilePick: "sb-gallery-tile-pick.",
  selectionTag: "sb-selection-tag",
  selectionUntag: "sb-selection-untag",
  selectionAlbumAdd: "sb-selection-album-add",
  selectionAlbumRemove: "sb-selection-album-remove",
  selectionHide: "sb-selection-hide",
  selectionHideUndo: "sb-selection-hide-undo",
  selectionClear: "sb-selection-clear",
  tagPicker: "sb-tag-picker",
  albumPicker: "sb-album-picker",
  runConfirm: "sb-gallery-run-confirm",
  runCancel: "sb-gallery-run-cancel",
  runUndo: "sb-gallery-run-undo",
  tagsRename: "sb-tags-rename.",
  tagsRenameInput: "sb-tags-rename-input.",
  tagsRenameCancel: "sb-tags-rename-cancel.",
  tagsRenameUndo: "sb-tags-rename-undo",
  tagsMerge: "sb-tags-merge.",
  tagsMergeTarget: "sb-tags-merge-target.",
  tagsMergeConfirm: "sb-tags-merge-confirm.",
  tagsMergeCancel: "sb-tags-merge-cancel.",
  tagsDelete: "sb-tags-delete.",
  tagsDeleteConfirm: "sb-tags-delete-confirm.",
  tagsDeleteCancel: "sb-tags-delete-cancel.",
  tagsDrawerClose: "sb-tags-drawer-close",
  viewerTagInput: "sb-viewer-tag-input",
  viewerAlbumInput: "sb-viewer-album-input",
  viewerTagAdd: "sb-viewer-tag-add",
  viewerAlbumAdd: "sb-viewer-album-add",
  viewerTagRemove: "sb-viewer-tag-remove.",
  viewerAlbumRemove: "sb-viewer-album-remove.",
  viewerTagUndo: "sb-viewer-tag-undo",
  viewerMoveStart: "sb-viewer-move-start",
  viewerMoveEarlier: "sb-viewer-move-earlier",
  viewerMoveLater: "sb-viewer-move-later",
  viewerMoveEnd: "sb-viewer-move-end",
  // WP-0361 interface.frontend.ids with VV-0361-TD-047; ids ending in "." are prefixes for a subject id, source key,
  // service or name index. The three subject note button ids are this microtask's (the contract names the field only).
  tabSubjects: "sb-tab-subjects",
  helpSubjects: "sb-help-subjects",
  subjectsFilter: "sb-subjects-filter",
  subjectsNew: "sb-subjects-new",
  subjectsNewSave: "sb-subjects-new-save",
  subjectsRow: "sb-subjects-row.",
  subjectNewName: "sb-subject-new-name",
  subjectNewKind: "sb-subject-new-kind",
  subjectNewCancel: "sb-subject-new-cancel",
  subjectBack: "sb-subject-back",
  subjectEdit: "sb-subject-edit",
  subjectNameAdd: "sb-subject-name-add",
  subjectNameRemove: "sb-subject-name-remove.",
  subjectNameUp: "sb-subject-name-up.",
  subjectNameMatch: "sb-subject-name-match.",
  subjectNameInput: "sb-subject-name-input.",
  subjectKind: "sb-subject-kind",
  subjectBegin: "sb-subject-begin",
  subjectSave: "sb-subject-save",
  subjectNamesCancel: "sb-subject-names-cancel",
  subjectUndo: "sb-subject-undo",
  subjectGroupAdd: "sb-subject-group-add",
  subjectGroupRemove: "sb-subject-group-remove.",
  subjectMemberAdd: "sb-subject-member-add",
  subjectMemberRemove: "sb-subject-member-remove.",
  subjectNote: "sb-subject-note",
  subjectNoteSave: "sb-subject-note-save",
  subjectNoteUndo: "sb-subject-note-undo",
  subjectNoteReload: "sb-subject-note-reload",
  subjectLinkOpen: "sb-subject-link-open",
  subjectUnlink: "sb-subject-unlink.",
  subjectSourceView: "sb-subject-source-view.",
  subjectSync: "sb-subject-sync",
  bookUpdateCancel: "sb-book-update-cancel",
  subjectOpenBook: "sb-subject-open-book",
  subjectDelete: "sb-subject-delete",
  subjectDeleteConfirm: "sb-subject-delete-confirm",
  subjectDeleteCancel: "sb-subject-delete-cancel.",
  subjectMerge: "sb-subject-merge",
  subjectMergeTarget: "sb-subject-merge-target.",
  subjectMergeConfirm: "sb-subject-merge-confirm",
  subjectMergeCancel: "sb-subject-merge-cancel.",
  linkFilter: "sb-link-filter",
  linkService: "sb-link-service.",
  linkPick: "sb-link-pick.",
  linkConfirm: "sb-link-confirm",
  linkClose: "sb-link-close",
  subjectMenu: "sb-gallery-subject-menu",
  subjectFilterSearch: "sb-subject-filter-search",
  filterSubject: "sb-gallery-filter-subject.",
  filterSubjectRemove: "sb-gallery-filter-subject-remove",
  filterSourceRemove: "sb-gallery-filter-source-remove",
  selectionBookAdd: "sb-selection-book-add",
  selectionBookHide: "sb-selection-book-hide",
  selectionBookShow: "sb-selection-book-show",
  selectionBookRemove: "sb-selection-book-remove",
  bookPicker: "sb-book-picker",
  viewerBookInput: "sb-viewer-book-input",
  viewerBookAdd: "sb-viewer-book-add",
  viewerBookRemove: "sb-viewer-book-remove.",
  viewerBookHide: "sb-viewer-book-hide",
  viewerBookShow: "sb-viewer-book-show",
  viewerBookUndo: "sb-viewer-book-undo",
  viewerSourceView: "sb-viewer-source-view.",
  // WP-0365 interface.frontend with VV-0365-TD-048 (which replaces sb-adopt-batch-<n> and sb-adopt-check-again by the
  // batch-id forms); ids ending in "." or "-" are prefixes for a batch id, list name, lane, YYYYMMDD day or copy field.
  // Decision D-2026-12-05-wp0365-mt05-points (4): Browse… (the native folder picker) has no agent id, so no sb-adopt-browse.
  tabBroughtIn: "sb-tab-brought-in",
  helpBroughtIn: "sb-help-brought-in",
  adoptOpen: "sb-adopt-open",
  adoptFolder: "sb-adopt-folder",
  adoptCheck: "sb-adopt-check",
  adoptCancel: "sb-adopt-cancel",
  adoptStop: "sb-adopt-stop",
  adoptCopy: "sb-adopt-copy",
  adoptUnlisted: "sb-adopt-unlisted",
  adoptBook: "sb-adopt-book",
  adoptStart: "sb-adopt-start",
  adoptShowNames: "sb-adopt-show-names.",
  adoptAccounts: "sb-adopt-accounts",
  adoptBatch: "sb-adopt-batch.",
  adoptBatchCheck: "sb-adopt-batch-check.",
  shelfLane: "sb-shelf-lane-",
  shelfDay: "sb-shelf-day-",
  shelfSelectDay: "sb-shelf-select-day-",
  viewerBroughtIn: "sb-viewer-brought-in",
  viewerOldList: "sb-viewer-old-list",
  viewerBroughtInCopy: "sb-viewer-brought-in-copy.",
  // WP-0373 pause of all Sourcebook fetching, MT-03 (Options > Diagnostics > Sourcebook fetching).
  fetchPause: "sb-fetch-pause",
  // WP-0373 MT-01: "Add a source…" on the subject page (the button, the three fields, Add and Cancel) and Unlink on a row of the
  // other-sources list (a prefix for a source key). The area is sb-source, so none starts with a WP-0361 prefix (sb-subject,
  // sb-subjects, sb-link, sb-book); the block sits above the WP-0363 and WP-0362 blocks.
  sourceAddOpen: "sb-source-add-open",
  sourceAddKind: "sb-source-add-kind",
  sourceAddLink: "sb-source-add-link",
  sourceAddNote: "sb-source-add-note",
  sourceAddSave: "sb-source-add-save",
  sourceAddCancel: "sb-source-add-cancel",
  sourceUnlink: "sb-source-unlink.",
  // WP-0363 decision ui-ids (interface.ui_ids): the row's depth mark (a prefix for an event id), Check again on the event page and
  // the subject page's out-of-reach block and pick list (prefixes for a source key end in "."). Above the WP-0362 block, whose keys
  // from tabCalendar to the end belong to WP-0362; none starts with sb-subject, sb-subjects, sb-link or sb-book.
  calRowDepth: "sb-cal-row-depth-",
  eventDepthCheck: "sb-event-depth-check",
  oorOpen: "sb-oor-open",
  oorFilter: "sb-oor-filter",
  oorPick: "sb-oor-pick.",
  oorConfirm: "sb-oor-confirm",
  oorClose: "sb-oor-close",
  oorUnlink: "sb-oor-unlink.",
  tabTasks: "sb-tab-tasks",
  tabSources: "sb-tab-sources",
  taskHelp: "sb-task-help",
  sourcesHelp: "sb-sources-help",
  // WP-0362 decision ui-ids with decision s0-gaps (8, 9): the Calendar tab, the event page, No event yet, attach from batch, the
  // viewer's events and the gallery's Event, When and Where filters. Ids ending in "-" or "." are prefixes for an event id, a
  // YYYYMMDD day, a field name, a year-month or a 1-based number; every id is unique on its screen.
  tabCalendar: "sb-tab-calendar",
  calHelp: "sb-cal-help",
  calHelpClose: "sb-cal-help-close",
  calWho: "sb-cal-who",
  calSwitchEvents: "sb-cal-switch-events",
  calSwitchUnplaced: "sb-cal-switch-unplaced",
  calShowAll: "sb-cal-show-all",
  calShowAllLink: "sb-cal-show-all-link",
  calAddLine: "sb-cal-add-line",
  calAddSave: "sb-cal-add-save",
  calChipDrop: "sb-cal-chip-drop-",
  calStrip: "sb-cal-strip-",
  calMoreYears: "sb-cal-more-years",
  calNewerYears: "sb-cal-strip-newer",
  calStripOneLine: "sb-cal-strip-one-line",
  calStripShow: "sb-cal-strip-show",
  calRow: "sb-cal-row-",
  calRowConfirm: "sb-cal-row-confirm-",
  calRowConfirmNamed: "sb-cal-row-confirm-named-",
  calAroundClear: "sb-cal-around-clear",
  calImportOpen: "sb-cal-import-open",
  calImportFolder: "sb-cal-import-folder",
  calImportCheck: "sb-cal-import-check",
  calImportStop: "sb-cal-import-stop",
  calImportCancel: "sb-cal-import-cancel",
  calImportNotEvents: "sb-cal-import-not-events",
  calImportSubject: "sb-cal-import-subject",
  calImportStart: "sb-cal-import-start",
  calImportConfirmAuthority: "sb-cal-import-confirm-authority",
  calImportRemove: "sb-cal-import-remove",
  calFolded: "sb-cal-folded-",
  calNotesFolder: "sb-cal-notes-folder",
  calNotesFolderPath: "sb-cal-notes-folder-path",
  calNotesFolderSave: "sb-cal-notes-folder-save",
  calNotesFolderCancel: "sb-cal-notes-folder-cancel",
  calNotesRefresh: "sb-cal-notes-refresh",
  calNotesMatch: "sb-cal-notes-match-",
  calSync: "sb-cal-sync",
  eventBack: "sb-event-back",
  eventEdit: "sb-event-edit-",
  eventSave: "sb-event-save",
  eventConfirm: "sb-event-confirm",
  eventUnconfirm: "sb-event-unconfirm",
  eventDelete: "sb-event-delete",
  eventDeleteConfirm: "sb-event-delete-confirm",
  eventDeleteCancel: "sb-event-delete-cancel",
  eventMerge: "sb-event-merge",
  eventMergeFilter: "sb-event-merge-filter",
  eventMergePick: "sb-event-merge-pick-",
  eventMergeCancel: "sb-event-merge-cancel",
  eventConfirmNamed: "sb-event-confirm-named",
  eventLookOthers: "sb-event-look-others",
  eventAttach: "sb-event-attach",
  eventAttachLink: "sb-event-attach-link",
  eventAttachChoose: "sb-event-attach-choose",
  eventAttachSave: "sb-event-attach-save",
  eventAttachCancel: "sb-event-attach-cancel",
  eventAttachmentRemove: "sb-event-attachment-remove-",
  eventAttachmentCopy: "sb-event-attachment-copy-",
  eventAttachmentOpen: "sb-event-attachment-open-",
  eventAttachmentsAll: "sb-event-attachments-all",
  eventOldRows: "sb-event-old-rows",
  unplacedDay: "sb-unplaced-day-",
  unplacedPlace: "sb-unplaced-place-",
  unplacedMore: "sb-unplaced-more-",
  shelfPlace: "sb-shelf-place-",
  adoptAttachEvents: "sb-adopt-attach-events",
  adoptAttachSubject: "sb-adopt-attach-subject",
  adoptAttachDays: "sb-adopt-attach-days",
  adoptAttachStart: "sb-adopt-attach-start",
  adoptAttachCancel: "sb-adopt-attach-cancel",
  viewerEvent: "sb-viewer-event",
  viewerEventYes: "sb-viewer-event-yes",
  viewerEventNo: "sb-viewer-event-no",
  viewerEventUndo: "sb-viewer-event-undo",
  galleryFilterEvent: "sb-gallery-filter-event",
  galleryEventPick: "sb-gallery-filter-event.",
  galleryEventSearch: "sb-gallery-event-search",
  galleryFilterWhen: "sb-gallery-filter-when",
  galleryWhenFrom: "sb-gallery-when-from",
  galleryWhenTo: "sb-gallery-when-to",
  galleryWhenApply: "sb-gallery-when-apply",
  galleryWhenClear: "sb-gallery-when-clear",
  galleryFilterWhere: "sb-gallery-filter-where",
  galleryWherePlace: "sb-gallery-where-place",
  galleryWhereApply: "sb-gallery-where-apply",
  galleryWhereClear: "sb-gallery-where-clear",
  galleryEventRemove: "sb-gallery-filter-event-remove",
  galleryWhenRemove: "sb-gallery-filter-when-remove",
  galleryWhereRemove: "sb-gallery-filter-where-remove",
  statusUndo: "sb-status-undo",
} as const;

/** WP-0362: the n-th (1-based) of several same controls on one screen: the plain id for the first, `<id>-<n>` after it. */
export const nthId = (id: string, n: number) => (n <= 1 ? id : `${id}-${n}`);

/** The agent id of a per-tag, per-album or per-item control: an SB_IDS prefix plus the id. */
export const idFor = (prefix: string, id: string) => `${prefix}${id}`;

/** "All" is pictures and videos only (WP-0359 lead decision all-kind); "Hidden" lists the items hidden everywhere. */
export const GALLERY_KINDS: ReadonlyArray<{ kind: GalleryKind; label: string; mediaType: "all" | "image" | "video" | "favorites" | "hidden"; actionId: string }> = [
  { kind: "all", label: "All", mediaType: "all", actionId: "sb-gallery-kind-all" },
  { kind: "pictures", label: "Pictures", mediaType: "image", actionId: "sb-gallery-kind-pictures" },
  { kind: "videos", label: "Videos", mediaType: "video", actionId: "sb-gallery-kind-videos" },
  { kind: "favourites", label: "Favourites", mediaType: "favorites", actionId: "sb-gallery-kind-favourites" },
  { kind: "hidden", label: "Hidden", mediaType: "hidden", actionId: "sb-gallery-kind-hidden" },
];

export const CAPTIONS_KEY = "voxvulgi.v1.sourcebook.gallery.captions";
export const TILE_SIZE_KEY = "voxvulgi.v1.sourcebook.gallery.tile_size";
export const TILE_SIZE = { min: 100, max: 320, step: 4, default: 168 } as const;
export const SLIDESHOW_INTERVAL_MS = 4_000;
export const FIND_DELAY_MS = 250;

/** Same pattern as classifySafeAgentActions; ids outside it are not agent-operable. */
export const AGENT_ACTION_ID_PATTERN = /^[a-z0-9][a-z0-9._-]{2,127}$/;
export const tileActionId = (itemId: string) => `sb-gallery-tile.${itemId}`;

/** WP-0357 collection predicates; the gallery reads through galleryCollection.ts since WP-0359. */
export function galleryPredicates(kind: GalleryKind, query: string, favouriteIds: readonly string[]) {
  const mediaType = GALLERY_KINDS.find((entry) => entry.kind === kind)?.mediaType ?? "all";
  return {
    fileStatus: "available",
    mediaType,
    query: query.trim() ? query : null,
    sortBy: "date",
    direction: "desc",
    favoriteItemIds: kind === "favourites" ? [...favouriteIds] : null,
  };
}

const IMAGE_EXTENSIONS = ["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "svg", "avif", "heic"];
const AUDIO_EXTENSIONS = ["mp3", "wav", "flac", "aac", "m4a", "ogg"];
const VIDEO_EXTENSIONS = ["mp4", "mkv", "webm", "mov", "avi"];

function extensionOf(path: string): string {
  const dot = path.lastIndexOf(".");
  return dot >= 0 ? path.slice(dot + 1).toLowerCase() : "";
}

/** Mirrors the engine's media_kind (surreal_desktop_library.rs) so a tile matches the kind filters. */
export function mediaKind(item: Pick<LibraryItem, "media_path" | "width" | "height" | "video_codec" | "audio_codec"> & { kind?: string | null }): MediaKind {
  // A lean page row carries the server's kind (the same rule); full rows are classified here.
  if (item.kind === "image" || item.kind === "video" || item.kind === "audio" || item.kind === "other") return item.kind;
  const extension = extensionOf(item.media_path ?? "");
  if (IMAGE_EXTENSIONS.includes(extension)) return "image";
  if (AUDIO_EXTENSIONS.includes(extension)) return "audio";
  if ((item.width != null && item.height != null) || item.video_codec || VIDEO_EXTENSIONS.includes(extension)) return "video";
  if (item.audio_codec) return "audio";
  return "other";
}

export const kindWord = (kind: MediaKind) => ({ image: "Picture", video: "Video", audio: "Audio", other: "File" })[kind];
export const hasTile = (kind: MediaKind) => kind === "image" || kind === "video";

export function sourceLabel(item: Pick<LibraryItem, "canonical_service">): string {
  switch ((item.canonical_service ?? "").toLowerCase()) {
    case "youtube": return "YouTube";
    case "instagram": return "Instagram";
    case "tiktok": return "TikTok";
    default: return "Local file";
  }
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/**
 * "1,284": digits grouped by commas without Intl. Options must not initialize a locale formatter while it
 * renders (WP-0340 measured 1.8 s for a cold Date.toLocaleString there), and the panel lives in Options.
 */
export function groupDigits(value: number | null | undefined): string {
  const number = Number(value ?? 0);
  if (!Number.isFinite(number)) return "0";
  const sign = number < 0 ? "-" : "";
  return sign + String(Math.trunc(Math.abs(number))).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

/** Local-time date such as "29 Nov 2026". */
export function formatDay(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms) || ms <= 0) return "";
  const date = new Date(ms);
  return `${date.getDate()} ${MONTHS[date.getMonth()]} ${date.getFullYear()}`;
}

export function itemTitle(item: Pick<LibraryItem, "title" | "media_path">): string {
  const title = (item.title ?? "").trim();
  if (title) return title;
  const path = item.media_path ?? "";
  return path.slice(Math.max(path.lastIndexOf("\\"), path.lastIndexOf("/")) + 1) || "Untitled";
}

/** WP-0361: a book view dates a tile by its book date, "up" (uploaded) or "dl" (downloaded) after it (VV-0361-POLICY-027). */
export function bookDateText(book: Pick<RowBook, "when_ms" | "when_basis"> | null | undefined): string {
  const day = formatDay(book?.when_ms);
  return day ? `${day} ${book?.when_basis === "upload" ? "up" : "dl"}` : "";
}

export function captionLines(item: GalleryItem, inBook = false): { title: string; line: string } {
  // A lean row has no canonical service yet; its line shows the date alone until the full row arrives.
  const source = item.sb_full === false ? "" : sourceLabel(item);
  // WP-0362 (VV-0362-POLICY-040): an item on an event is dated by the event's day ("by date" until confirmed) and placed by its city.
  const event = item.sb_event ?? null;
  const date = event ? `${event.day_text}${event.state === "by_date" ? " by date" : ""}` : inBook && item.sb_book ? bookDateText(item.sb_book) : formatDay(item.created_at_ms);
  return { title: itemTitle(item), line: [source, date, event?.city ?? ""].filter(Boolean).join(" · ") };
}

/** m:ss or h:mm:ss; empty when the length is unknown. */
export function durationText(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms) || ms <= 0) return "";
  const total = Math.round(ms / 1000);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = String(total % 60).padStart(2, "0");
  return hours > 0 ? `${hours}:${String(minutes).padStart(2, "0")}:${seconds}` : `${minutes}:${seconds}`;
}

export type ViewerFact = { label: string; value: string; link?: string };

export function pageLink(sourceUri: string | null | undefined): string | null {
  const value = (sourceUri ?? "").trim();
  return /^https?:\/\//i.test(value) ? value : null;
}

/**
 * What the library knows about one item, in the viewer's order (A08). WP-0361: `date` (the upload or download
 * date of the item's books, VV-0361-POLICY-045 g) takes the place of the Downloaded row.
 */
export function viewerFacts(item: GalleryItem, date: ViewerFact | null = null): ViewerFact[] {
  const kind = mediaKind(item);
  const dimensions = item.width && item.height ? `${item.width} × ${item.height}` : "";
  const length = kind === "video" ? durationText(item.duration_ms) : "";
  const link = pageLink(item.source_uri);
  const facts: ViewerFact[] = [
    { label: "Title", value: itemTitle(item) },
    { label: "Source", value: sourceLabel(item), ...(link ? { link } : {}) },
    date ?? { label: "Downloaded", value: formatDay(item.created_at_ms) || "Not known" },
    { label: "Size", value: [dimensions, length].filter(Boolean).join(" · ") || "Not known" },
    { label: "Kind", value: kindWord(kind) },
  ];
  const scrapeId = (item.scrape_id ?? "").trim();
  if (scrapeId) facts.push({ label: "Scrape id", value: scrapeId });
  return facts;
}

export type SlideStep = { kind: "show"; index: number } | { kind: "wait"; index: number } | null;

/** The next picture after `from`, skipping videos and other kinds; null at the end; "wait" when a row is not loaded yet. */
export function nextSlideshowIndex(from: number, total: number, kindAt: (index: number) => MediaKind | undefined): SlideStep {
  for (let index = Math.max(-1, from) + 1; index < total; index += 1) {
    const kind = kindAt(index);
    if (kind === undefined) return { kind: "wait", index };
    if (kind === "image") return { kind: "show", index };
  }
  return null;
}

export function tileColumns(gridWidth: number, tileSize: number, gap: number): number {
  return Math.max(1, Math.floor(gridWidth / (tileSize + gap)));
}

/** WP-0360 decision native-snapshot: the bridge asks the WebView to settle before a native capture of Sourcebook. */
export const SNAPSHOT_SETTLE_EVENT = "agent-snapshot-settle";
/** `reason` "no_gallery": the Sourcebook page shows a tab without the gallery grid, so there are no tiles to wait for. */
export type SnapshotSettleAnswer = { requestId: string; settled: boolean; waitedMs: number; reason?: "no_gallery" };

/** WP-0361: which Sourcebook tab is on screen; SourcebookPage keeps it current (decision D-2026-12-04-wp0361-mt05-gaps, 11). */
const sourcebookSurface = { visible: false, tab: "gallery", shelf: false, calendarTiles: false };
export function setSourcebookSurface(next: { visible: boolean; tab: string }) {
  sourcebookSurface.visible = next.visible;
  sourcebookSurface.tab = next.tab;
}
/** WP-0365 (VV-0365-TD-039): the Brought in tab's No event yet shelf is mounted; its tiles use the gallery's settle signal. */
export function setSourcebookShelf(mounted: boolean) {
  sourcebookSurface.shelf = mounted;
}
/**
 * WP-0362 (VV-0362-TD-047): a Calendar tile grid (the list's rows, an event's pictures, No event yet) is mounted as the registry's
 * grid; until then the Calendar answers no_gallery.
 */
export function setSourcebookCalendarTiles(mounted: boolean) {
  sourcebookSurface.calendarTiles = mounted;
}
/**
 * True while the Sourcebook page is shown on a tab without the gallery grid (Subjects, a subject's page, the Brought in tab
 * until its shelf mounts, and the Calendar until a tile grid of it mounts).
 */
export const galleryGridAbsent = (): boolean =>
  sourcebookSurface.visible && sourcebookSurface.tab !== "gallery" && !(sourcebookSurface.tab === "brought_in" && sourcebookSurface.shelf) &&
  !(sourcebookSurface.tab === "calendar" && sourcebookSurface.calendarTiles);

/**
 * Answers one `agent-snapshot-settle {request_id}`: after the tiles-settled wait while the gallery is the
 * current or pending page, at once with settled true elsewhere. WP-0361: on a Sourcebook tab without the gallery
 * grid it answers at once with settled true and reason "no_gallery" (logged for /agent/dump), instead of letting
 * the bridge wait its full limit. A failed answer is logged; the bridge then captures after its own 3,500 ms limit.
 */
export async function answerSnapshotSettle(requestId: string, deps: {
  current: () => boolean;
  wait: (timeoutMs: number) => Promise<boolean>;
  timeoutMs: number;
  answer: (answer: SnapshotSettleAnswer) => Promise<unknown>;
  now?: () => number;
  /** Defaults to galleryGridAbsent; App.tsx passes nothing for it. */
  noGallery?: () => boolean;
}): Promise<SnapshotSettleAnswer> {
  const now = deps.now ?? (() => performance.now());
  const started = now();
  const current = deps.current();
  const noGallery = current && (deps.noGallery ?? galleryGridAbsent)();
  if (noGallery) console.log("[Sourcebook] snapshot settle: no gallery grid on this tab; answered at once (no_gallery)");
  const settled = current && !noGallery ? await deps.wait(deps.timeoutMs) : true;
  const result: SnapshotSettleAnswer = { requestId, settled, waitedMs: Math.max(0, Math.round(now() - started)), ...(noGallery ? { reason: "no_gallery" as const } : {}) };
  try {
    await deps.answer(result);
  } catch (error) {
    console.error("[Agent Bridge] snapshot settle answer failed", error);
  }
  return result;
}

export function clampTileSize(value: unknown): number {
  const size = Math.round(Number(value));
  if (!Number.isFinite(size)) return TILE_SIZE.default;
  return Math.min(TILE_SIZE.max, Math.max(TILE_SIZE.min, size));
}
