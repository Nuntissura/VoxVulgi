import "./ArchiverWorkspace.css";

type LibraryResultNavigationProps = {
  offset: number;
  count: number;
  total: number;
  loading: boolean;
  hasMore: boolean;
  actionPrefix: string;
  onPrevious: () => void;
  onNext: () => void;
};

export function LibraryResultNavigation({ offset, count, total, loading, hasMore, actionPrefix, onPrevious, onNext }: LibraryResultNavigationProps) {
  return (
    <nav className="library-result-navigation" aria-label="Saved media result pages">
      <span role="status">Showing {count === 0 ? 0 : offset + 1}–{count === 0 ? 0 : offset + count} of {total} matches</span>
      <button type="button" disabled={loading || offset === 0} data-agent-action-id={`${actionPrefix}.previous`} data-agent-effect-class="read_only" onClick={onPrevious}>Previous</button>
      <button type="button" disabled={loading || !hasMore} data-agent-action-id={`${actionPrefix}.next`} data-agent-effect-class="read_only" onClick={onNext}>{loading ? "Loading…" : "Next"}</button>
      <small>Search covers all saved media.</small>
    </nav>
  );
}
