import { useEffect, useState } from "react";
import { readLocalStorageBaseline, UI_PREFERENCES_CHANGED, verifiedLocalStorageSet } from "../../lib/persist";

const key = "voxvulgi.v1.library.saved_views";
export type LibraryAvailability = "all" | "present" | "missing" | "unreachable" | "slow" | "unknown";
export function isLibraryAvailability(value: unknown): value is LibraryAvailability {
  return value === "all" || value === "present" || value === "missing" || value === "unreachable" || value === "slow" || value === "unknown";
}

export type MediaLibraryView = {
  search: string;
  type: "all" | "video" | "image" | "audio" | "favorites" | "other";
  source: "all" | "youtube" | "instagram" | "tiktok" | "local";
  fileStatus: "available" | "operator_deleted" | "all";
  group: "flat" | "container";
  layout: "list" | "cards";
  sort: "date" | "title";
  direction: "asc" | "desc";
  singles: "mixed" | "top" | "bottom";
  singleVideoOnly: boolean;
  availability: LibraryAvailability;
  subscriptionId: string;
  looseVideosOnly?: boolean;
  dateFrom: string;
  dateThrough: string;
};

type SavedView = { name: string; view: MediaLibraryView };

function isLibraryView(value: unknown): value is MediaLibraryView {
  if (!isRecord(value)) return false;
  const fields = value;
  return typeof fields.search === "string" && fields.search.length <= 512
    && (fields.type === "all" || fields.type === "video" || fields.type === "image" || fields.type === "audio" || fields.type === "favorites" || fields.type === "other")
    && (fields.source === "all" || fields.source === "youtube" || fields.source === "instagram" || fields.source === "tiktok" || fields.source === "local")
    && (fields.fileStatus === "available" || fields.fileStatus === "operator_deleted" || fields.fileStatus === "all")
    && (fields.group === "flat" || fields.group === "container")
    && (fields.layout === "list" || fields.layout === "cards")
    && (fields.sort === "date" || fields.sort === "title")
    && (fields.direction === "asc" || fields.direction === "desc")
    && (fields.singles === "mixed" || fields.singles === "top" || fields.singles === "bottom")
    && typeof fields.singleVideoOnly === "boolean"
    && (fields.looseVideosOnly === undefined || typeof fields.looseVideosOnly === "boolean")
    && isLibraryAvailability(fields.availability)
    && typeof fields.subscriptionId === "string" && fields.subscriptionId.length <= 160
    && isDateField(fields.dateFrom) && isDateField(fields.dateThrough);
}

function isDateField(value: unknown): value is string {
  return typeof value === "string" && (value === "" || /^\d{4}-\d{2}-\d{2}$/.test(value));
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function decode(raw: string | null): SavedView[] {
  if (raw === null) return [];
  const value: unknown = JSON.parse(raw);
  if (!Array.isArray(value) || value.length > 20) throw new Error("Saved views could not be read.");
  const entries: unknown[] = value;
  const views: SavedView[] = [];
  for (const entry of entries) {
    if (!entry || typeof entry !== "object" || !("name" in entry) || !("view" in entry)
      || typeof entry.name !== "string" || !entry.name.trim() || entry.name.length > 64 || !isLibraryView(entry.view)) {
      throw new Error("Saved views could not be read.");
    }
    views.push({ name: entry.name, view: entry.view });
  }
  return views;
}

type Props = { current: MediaLibraryView; onApply: (view: MediaLibraryView) => void; disabled?: boolean };

export function MediaLibrarySavedViews({ current, onApply, disabled }: Props) {
  const [views, setViews] = useState<SavedView[]>([]);
  const [name, setName] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const read = () => {
      try { setViews(decode(readLocalStorageBaseline(key).value)); }
      catch (failure) { setError(String(failure)); }
    };
    read();
    window.addEventListener(UI_PREFERENCES_CHANGED, read);
    return () => window.removeEventListener(UI_PREFERENCES_CHANGED, read);
  }, []);

  async function change(update: (previous: SavedView[]) => SavedView[]) {
    setPending(true);
    setError(null);
    try {
      const baseline = readLocalStorageBaseline(key);
      if (!baseline.available) throw new Error("Saved views are unavailable. Reload the app and try again.");
      const next = update(decode(baseline.value));
      await verifiedLocalStorageSet(key, JSON.stringify(next), { value: baseline.value });
      setViews(next);
      setName("");
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    } finally {
      setPending(false);
    }
  }

  function save() {
    const normalized = name.trim();
    if (!normalized) return;
    void change((previous) => {
      if (previous.length >= 20) throw new Error("Remove a saved view before adding another.");
      if (current.search.length > 512) throw new Error("Shorten the search to 512 characters before saving it.");
      if (previous.some((entry) => entry.name.toLowerCase() === normalized.toLowerCase())) throw new Error("Use a different name for this view.");
      return [...previous, { name: normalized, view: current }];
    });
  }

  return <details className="media-library-saved-views">
    <summary>Saved views</summary>
    <div className="media-library-saved-views-body">
      {views.length === 0 && <span>No saved views yet.</span>}
      {views.map((entry) => <div className="row" key={entry.name}>
        <button type="button" disabled={disabled || pending} onClick={() => onApply(entry.view)}>{entry.name}</button>
        <button type="button" disabled={disabled || pending} aria-label={`Remove saved view ${entry.name}`} onClick={() => void change((previous) => previous.filter((view) => view.name !== entry.name))}>Remove</button>
      </div>)}
      <form className="row" onSubmit={(event) => { event.preventDefault(); save(); }}>
        <input value={name} aria-label="Name for current view" maxLength={64} disabled={disabled || pending} onChange={(event) => setName(event.currentTarget.value)} />
        <button type="submit" disabled={disabled || pending || !name.trim()}>Save current view</button>
      </form>
      {error && <p role="alert">{error}</p>}
    </div>
  </details>;
}
