import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { BroughtInTab } from "./BroughtInTab";
import { CalendarTab } from "./CalendarTab";
import { Gallery, useGallery } from "./Gallery";
import { SourcebookHelp } from "./SourcebookHelp";
import { SubjectsTab } from "./SubjectsTab";
import { SourcesTab, TasksTab } from "./ResearchTabs";
import { type ResearchPosition } from "./SubjectDig";
import { Viewer } from "./Viewer";
import { SB_IDS, setSourcebookSurface } from "./galleryModel";
import { openEventRequest, subscribeOpenEvent } from "./calendarApi";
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

export type SourcebookTab = "tasks" | "calendar" | "gallery" | "subjects" | "sources" | "brought_in";

export function SourcebookPage({ visible }: { visible: boolean }) {
  const [tab, setTab] = useState<SourcebookTab>("tasks");
  const [taskSubject, setTaskSubject] = useState("");
  const [taskId, setTaskId] = useState("");
  const [research, setResearch] = useState<ResearchPosition>({ event: "timeline", pages: [] });
  const [openSubject, setOpenSubject] = useState<string | null>(null);
  const [sourceSubject, setSourceSubject] = useState("");
  const [sourcePages, setSourcePages] = useState<string[]>([]);
  const [bucketId, setBucketId] = useState("");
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
  // "Open event" in any viewer (ViewerEvents): the Calendar shows that event's page.
  const openRequest = useSyncExternalStore(subscribeOpenEvent, openEventRequest);
  const handledOpen = useRef(openRequest.seq);
  useEffect(() => {
    if (openRequest.seq === handledOpen.current) return;
    handledOpen.current = openRequest.seq;
    gallery.closeViewer();
    setTab("calendar");
  }, [openRequest.seq]);
  const showSource = (key: string, label: string) => { setBucketId(""); gallery.showSource(key, label); setTab("gallery"); };
  const showSources = (id: string) => { setSourceSubject(id); setTab("sources"); };
  const showResearch = (id: string) => {
    const same = id === taskSubject;
    if (!same) setTaskId("");
    setTaskSubject(id);
    const timeline = !same ? undefined : research.event === "timeline" ? { ...research.timeline, pages: research.pages } : research.timeline;
    setResearch({ event: "", pages: [], timeline });
    setTab("tasks");
  };
  const tabButton = (which: SourcebookTab, label: string, id: string) =>
    <button type="button" role="tab" aria-selected={tab === which} id={id} aria-controls="sb-panel"
      tabIndex={tab === which || (tab === "brought_in" && which === "tasks") ? 0 : -1}
      data-agent-action-id={id} data-agent-effect-class="read_only" onClick={() => setTab(which)}>{label}</button>;
  const helpId = tab === "tasks" ? SB_IDS.taskHelp : tab === "sources" ? SB_IDS.sourcesHelp :
    tab === "calendar" ? SB_IDS.calHelp : tab === "subjects" ? SB_IDS.helpSubjects : tab === "brought_in" ? SB_IDS.helpBroughtIn : SB_IDS.help;
  return <div ref={rootRef} className="sb-page" data-testid="sb-page-gallery" data-tab={tab} style={height === null ? undefined : { height }}>
    <div className="sb-head">
      <h1 className="sb-title">Sourcebook</h1>
      <div className="sb-tabs" role="tablist" aria-label="Sourcebook tabs" onKeyDown={event => {
        const buttons = Array.from(event.currentTarget.querySelectorAll("button"));
        const index = buttons.indexOf(event.target as HTMLButtonElement);
        const next = event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1 :
          event.key === "ArrowRight" ? (index + 1) % buttons.length :
          event.key === "ArrowLeft" ? (index + buttons.length - 1) % buttons.length : null;
        if (next === null) return;
        event.preventDefault();
        buttons[next].focus();
        buttons[next].click();
      }}>
        {tabButton("tasks", "Tasks", SB_IDS.tabTasks)}
        {tabButton("calendar", "Calendar", SB_IDS.tabCalendar)}
        {tabButton("gallery", "Gallery", SB_IDS.tab)}
        {tabButton("subjects", "Subjects", SB_IDS.tabSubjects)}
        {tabButton("sources", "Sources", SB_IDS.tabSources)}
      </div>
      <span className="sb-spacer" />
      <button type="button" className="sb-toggle" aria-pressed={tab === "brought_in"} data-agent-action-id={SB_IDS.tabBroughtIn}
        data-agent-effect-class="read_only" onClick={() => setTab("brought_in")}>Import</button>
      <button type="button" className="sb-help-btn" aria-label="Help for this tab" aria-expanded={helpOpen} data-agent-action-id={helpId} data-agent-effect-class="read_only" onClick={() => setHelpOpen((open) => !open)}>?</button>
    </div>
    <span className="sb-head-slot" ref={setHeadSlot} />
    {helpOpen ? <SourcebookHelp closeActionId={tab === "calendar" ? SB_IDS.calHelpClose : SB_IDS.helpClose} calendar={tab === "calendar"} researchTab={tab === "tasks" || tab === "sources" ? tab : undefined} onClose={() => setHelpOpen(false)} /> : null}
    <div id="sb-panel" className="sb-panel" role={tab === "brought_in" ? "region" : "tabpanel"} aria-label={tab === "brought_in" ? "Import" : tab[0].toUpperCase() + tab.slice(1)}>
    {tab === "tasks"
      ? <TasksTab onOpenSources={showSources} gallery={gallery} visible={visible} subjectId={taskSubject} taskId={taskId} position={research} onPosition={setResearch}
        onOpenBucket={id => {
          gallery.clearFilters();
          gallery.clearPicks();
          gallery.setKind("all");
          gallery.setFindText("");
          gallery.showBook(taskSubject);
          setBucketId(id);
          setTab("gallery");
        }}
        onChange={(subject, task) => {
          if (subject !== taskSubject || task !== taskId) setResearch({ event: "timeline", pages: [] });
          setTaskSubject(subject);
          setTaskId(task);
        }} />
      : tab === "sources"
      ? <SourcesTab gallery={gallery} visible={visible} subjectId={sourceSubject} onChange={setSourceSubject}
          pages={sourcePages} setPages={setSourcePages} onOpenSource={showSource} onResearch={showResearch}
          onOpenIdentity={() => { setOpenSubject(sourceSubject); setTab("subjects"); }} />
      : tab === "calendar"
      ? <CalendarTab gallery={gallery} visible={visible && tab === "calendar"}
        renderViewer={(tiles, scope) => (viewerHost ? createPortal(<Viewer gallery={tiles} scope={scope} />, viewerHost) : null)} />
      : tab === "gallery"
      ? <Gallery initialBucketId={bucketId} onBucket={setBucketId} onResearch={showResearch} gallery={gallery} visible={visible} />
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
        onOpenBook={(subjectId) => { setBucketId(""); gallery.showBook(subjectId); setTab("gallery"); }}
        onOpenSources={showSources}
        onResearch={showResearch}
      />}
    </div>
    {gallery.viewer && visible && tab === "gallery" && viewerHost ? createPortal(<Viewer gallery={gallery} />, viewerHost) : null}
  </div>;
}
