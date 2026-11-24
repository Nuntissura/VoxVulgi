import type { ReactNode } from "react";
import "./ArchiverWorkspace.css";

const mediaCategories = [
  { value: "all", label: "All" },
  { value: "video", label: "Videos" },
  { value: "image", label: "Images" },
  { value: "audio", label: "Audio" },
  { value: "favorites", label: "Favorites" },
] as const;
type MediaCategory = (typeof mediaCategories)[number]["value"] | "other";

type MediaLibraryToolsProps = {
  query: string;
  onQueryChange: (value: string) => void;
  busy: boolean;
  children: ReactNode;
  libraryControls?: {
    category: MediaCategory;
    onCategoryChange: (value: MediaCategory) => void;
    activeFilters: string[];
    onResetFilters: () => void;
    primaryActions: ReactNode;
    savedViews?: ReactNode;
  };
};

export function MediaLibraryTools({ query, onQueryChange, busy, children, libraryControls }: MediaLibraryToolsProps) {
  const search = <label className="media-library-search">
    <span>Search saved media</span>
    <input type="search" value={query} disabled={busy} onChange={(event) => onQueryChange(event.currentTarget.value)} placeholder="Titles, channels, filenames, links and metadata…" aria-label="Search all saved media" data-agent-action-id="library.search" data-agent-effect-class="read_only" data-agent-input-kind="text" />
  </label>;

  if (!libraryControls) return <div className="media-library-tools">
    {search}
    <details><summary>Filters, sorting and view</summary>{children}</details>
  </div>;

  return (
    <div className="media-library-tools media-library-tools--workspace">
      <div className="media-library-categories" role="group" aria-label="Media type">
        {mediaCategories.map(({ value, label }) => <button key={value} type="button" disabled={busy} aria-pressed={libraryControls.category === value} data-agent-action-id={`library.category.${value}`} data-agent-effect-class="read_only" onClick={() => libraryControls.onCategoryChange(value)}>{label}</button>)}
      </div>
      {search}
      <div className="media-library-primary-actions" role="group" aria-label="Library controls">
        {libraryControls.primaryActions}
        {libraryControls.savedViews}
      </div>
      <details className="media-library-filter-disclosure">
        <summary>Filters{libraryControls.activeFilters.length ? ` (${libraryControls.activeFilters.length})` : ""}</summary>
        <div className="media-library-filters">{children}</div>
      </details>
      {libraryControls.activeFilters.length > 0 && <div className="media-library-active-filters">
        <span>Filters: {libraryControls.activeFilters.join(" · ")}</span>
        <button type="button" disabled={busy} data-agent-action-id="library.filters.reset" data-agent-effect-class="read_only" onClick={libraryControls.onResetFilters}>Reset filters</button>
      </div>}
    </div>
  );
}

type MediaLibraryResultState =
  | { kind: "pending"; showingPrevious: boolean }
  | { kind: "failed"; message: string; retry: () => void }
  | { kind: "ready"; total: number };

export function MediaLibraryResultStatus({ state }: { state: MediaLibraryResultState }) {
  if (state.kind === "failed") return <div className="media-library-result-status" role="alert">
    <span>Could not load media: {state.message}</span>
    <button type="button" data-agent-action-id="library.results.retry" data-agent-effect-class="read_only" onClick={state.retry}>Retry</button>
  </div>;
  if (state.kind === "pending") return <p className="media-library-result-status" role="status">
    {state.showingPrevious ? "Searching… Showing previous results." : "Loading library results…"}
  </p>;
  return <p className="media-library-result-status" role="status">
    {state.total.toLocaleString()} {state.total === 1 ? "matching item" : "matching items"}
  </p>;
}
