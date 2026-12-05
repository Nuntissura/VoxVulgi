import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { BroughtInTab } from "./BroughtInTab";
import { Gallery, useGallery } from "./Gallery";
import { SourcebookHelp } from "./SourcebookHelp";
import { SubjectsTab } from "./SubjectsTab";
import { Viewer } from "./Viewer";
import { SB_IDS, setSourcebookSurface } from "./galleryModel";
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

export type SourcebookTab = "gallery" | "subjects" | "brought_in";

/**
 * WP-0361 (VV-0361-POLICY-019): the tabs Gallery and Subjects; the page keeps opening on Gallery. Open book and
 * Everything from this source on the subject page show the Gallery with that Subject or source filter. WP-0365
 * (VV-0365-POLICY-023, TD-048): the third tab Brought in; the page mounts the viewer for its No event yet shelf too.
 */
export function SourcebookPage({ visible }: { visible: boolean }) {
  const [tab, setTab] = useState<SourcebookTab>("gallery");
  const [openSubject, setOpenSubject] = useState<string | null>(null);
  const gallery = useGallery(visible && tab === "gallery");
  const [helpOpen, setHelpOpen] = useState(false);
  const { rootRef, height } = useContentHeight(visible);
  const viewerHost = useViewerHost(rootRef);
  const [headSlot, setHeadSlot] = useState<HTMLSpanElement | null>(null);
  // The snapshot settle answer reads which tab shows: no gallery grid, no tiles to wait for (decision mt05-gaps, 11).
  useEffect(() => {
    setSourcebookSurface({ visible, tab });
    return () => setSourcebookSurface({ visible: false, tab });
  }, [visible, tab]);
  const tabButton = (which: SourcebookTab, label: string, id: string) =>
    <button type="button" role="tab" aria-selected={tab === which} data-agent-action-id={id} data-agent-effect-class="read_only" onClick={() => setTab(which)}>{label}</button>;
  return <div ref={rootRef} className="sb-page" data-testid="sb-page-gallery" data-tab={tab} style={height === null ? undefined : { height }}>
    <div className="sb-head">
      <h1 className="sb-title">Sourcebook</h1>
      <div className="sb-tabs" role="tablist" aria-label="Sourcebook tabs">
        {tabButton("gallery", "Gallery", SB_IDS.tab)}
        {tabButton("subjects", "Subjects", SB_IDS.tabSubjects)}
        {tabButton("brought_in", "Brought in", SB_IDS.tabBroughtIn)}
      </div>
      <span className="sb-spacer" />
      <span className="sb-head-slot" ref={setHeadSlot} />
      <button type="button" className="sb-help-btn" aria-label="Help for this tab" aria-expanded={helpOpen} data-agent-action-id={tab === "subjects" ? SB_IDS.helpSubjects : tab === "brought_in" ? SB_IDS.helpBroughtIn : SB_IDS.help} data-agent-effect-class="read_only" onClick={() => setHelpOpen((open) => !open)}>?</button>
    </div>
    {helpOpen ? <SourcebookHelp closeActionId={SB_IDS.helpClose} onClose={() => setHelpOpen(false)} /> : null}
    {tab === "gallery"
      ? <Gallery gallery={gallery} visible={visible} />
      : tab === "brought_in"
      ? <BroughtInTab
        gallery={gallery}
        visible={visible}
        headSlot={headSlot}
        onShowGallery={() => setTab("gallery")}
        renderViewer={(shelf, scope) => (viewerHost ? createPortal(<Viewer gallery={shelf} scope={scope} />, viewerHost) : null)}
      />
      : <SubjectsTab
        gallery={gallery}
        visible={visible}
        openId={openSubject}
        onOpenSubject={setOpenSubject}
        onOpenBook={(subjectId) => { gallery.showBook(subjectId); setTab("gallery"); }}
        onOpenSource={(sourceKey, label) => { gallery.showSource(sourceKey, label); setTab("gallery"); }}
      />}
    {gallery.viewer && visible && tab === "gallery" && viewerHost ? createPortal(<Viewer gallery={gallery} />, viewerHost) : null}
  </div>;
}
