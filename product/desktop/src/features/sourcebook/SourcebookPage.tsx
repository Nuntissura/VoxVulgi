import { useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Gallery, useGallery } from "./Gallery";
import { SourcebookHelp } from "./SourcebookHelp";
import { Viewer } from "./Viewer";
import { SB_IDS } from "./galleryModel";
import "./sourcebook.css";

/** The page fills the app content area so the grid, not the page, is the only scroller. */
function useContentHeight(visible: boolean) {
  const rootRef = useRef<HTMLDivElement>(null);
  const [height, setHeight] = useState<number | null>(null);
  useLayoutEffect(() => {
    const root = rootRef.current;
    const content = root?.closest<HTMLElement>(".content");
    if (!root || !content || !visible) return;
    const measure = () => {
      const offset = root.getBoundingClientRect().top - content.getBoundingClientRect().top + content.scrollTop;
      const next = Math.max(240, Math.floor(content.clientHeight - offset - 2));
      setHeight((current) => (current === next ? current : next));
    };
    measure();
    const Observer = content.ownerDocument.defaultView?.ResizeObserver;
    if (!Observer) return;
    const observer = new Observer(measure);
    observer.observe(content);
    return () => observer.disconnect();
  }, [visible]);
  return { rootRef, height };
}

/**
 * The viewer is rendered into the app shell, outside the scrolling `main.content`. On screen it then
 * stacks above the top bar (z-index 50 against the bar's 1), and html2canvas, which clips a fixed
 * element to its nearest positioned scrolling ancestor, draws the whole viewer in an agent snapshot.
 */
function useViewerHost(rootRef: { current: HTMLDivElement | null }) {
  const [host, setHost] = useState<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const root = rootRef.current;
    setHost(root?.closest<HTMLElement>(".app-shell") ?? root?.ownerDocument.body ?? null);
  }, [rootRef]);
  return host;
}

export function SourcebookPage({ visible }: { visible: boolean }) {
  const gallery = useGallery(visible);
  const [helpOpen, setHelpOpen] = useState(false);
  const { rootRef, height } = useContentHeight(visible);
  const viewerHost = useViewerHost(rootRef);
  return <div ref={rootRef} className="sb-page" data-testid="sb-page-gallery" style={height === null ? undefined : { height }}>
    <div className="sb-head">
      <h1 className="sb-title">Sourcebook</h1>
      <div className="sb-tabs" role="tablist" aria-label="Sourcebook tabs">
        <button type="button" role="tab" aria-selected="true" data-agent-action-id={SB_IDS.tab} data-agent-effect-class="read_only">Gallery</button>
      </div>
      <span className="sb-spacer" />
      <button type="button" className="sb-help-btn" aria-label="Help for this tab" aria-expanded={helpOpen} data-agent-action-id={SB_IDS.help} data-agent-effect-class="read_only" onClick={() => setHelpOpen((open) => !open)}>?</button>
    </div>
    {helpOpen ? <SourcebookHelp closeActionId={SB_IDS.helpClose} onClose={() => setHelpOpen(false)} /> : null}
    <Gallery gallery={gallery} visible={visible} />
    {gallery.viewer && visible && viewerHost ? createPortal(<Viewer gallery={gallery} />, viewerHost) : null}
  </div>;
}
