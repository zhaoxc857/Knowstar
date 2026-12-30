import { useEffect, useId, useMemo, useRef, useState } from "react";
import { DocExcerpt } from "@/components/DocExcerpt";
import { useQuery } from "@tanstack/react-query";
import { useStore } from "zustand";
import { ArrowLeft, BookMarked, BookOpenCheck, ChevronRight, ExternalLink, Layers, Link2, ListChecks, NotebookPen, ScanSearch, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { studyTarget } from "@/components/learning/StudyNavigation";
import { noteAnchors, type NoteAnchor } from "@/features/quickNotes/noteLinks";
import type { NoteSession } from "@/features/quickNotes/noteSession";
import type { ReaderSource } from "@/features/quickNotes/noteSources";
import { useNoteNavigation } from "@/features/quickNotes/useNoteNavigation";
import { api } from "@/lib/ipc";
import { figureApi, type PageLink } from "@/lib/figureIpc";
import { VisualReviewer } from "./VisualReviewer";

export { noteAnchors };
type StudyLink = Pick<PageLink, "id" | "page" | "end" | "title"> & { kind: "concept" | "question"; path: string };
type Connection = NoteAnchor | PageLink | StudyLink;

export function linksOnPage(links: Connection[], page: number) {
  const found = new Map<string, Connection>();
  for (const item of links) {
    if (item.page <= page && page <= item.end) found.set(item.kind + ":" + item.id, item);
  }
  return [...found.values()];
}

const icons = { note: NotebookPen, figure: ScanSearch, card: Layers, mistake: BookOpenCheck, concept: BookMarked, question: ListChecks };

// Only a resolved citation locates a concept. A question related through that
// concept is useful practice but is not presented as a direct citation.
async function conceptLinks(materialId: string, courseId: string) {
  const points = (await api.knowledgePointsList({ materialId }))
    .filter(kp => kp.materialId === materialId && kp.courseId === courseId);
  const ids = [...new Set(points.flatMap(kp => kp.chunkIds))];
  if (!ids.length) return [];
  const chunks = new Map((await api.chunksResolve(ids))
    .filter(c => c.materialId === materialId && c.pageStart > 0 && c.pageEnd >= c.pageStart)
    .map(c => [c.chunkId, c]));
  return points.flatMap(kp => kp.chunkIds.flatMap(id => {
    const c = chunks.get(id);
    return c && (!kp.sectionId || kp.sectionId === c.sectionId)
      ? [{ id: kp.id, title: kp.title, page: c.pageStart, end: c.pageEnd }] : [];
  }));
}

interface Props {
  session: NoteSession;
  defaultTitle: string;
  sourceHash: string;
  page: number;
  study?: ReaderSource["study"];
  openNote: (id: string) => void;
}

export function PageConnections({ session, defaultTitle, sourceHash, page, study, openNote }: Props) {
  const { t, i18n } = useTranslation();
  const zh = i18n.language.startsWith("zh");
  const materialId = session.materialId;
  const openAfterSave = useNoteNavigation(session);
  const id = useId();
  const label = zh ? "本页关联" : "On this page";
  const labels = zh ? { note: "笔记", card: "闪卡", figure: "图卡", mistake: "相关错题" }
    : { note: "Note", card: "Card", figure: "Image", mistake: "Related mistake" };
  const [open, setOpen] = useState(false);
  const [expanded, setExpanded] = useState<string>();
  const [pending, setPending] = useState(false);
  const panel = useRef<HTMLElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const state = useStore(session.state);
  // Keep notes lazy on first read. Follow the live draft once the editor or this panel is opened.
  useEffect(() => {
    if (open) void session.load(defaultTitle);
  }, [open, session, defaultTitle]);
  const anchors = useMemo(() => noteAnchors(state, materialId), [state, materialId]);
  const query = useQuery({
    queryKey: ["flashcards", "pageLinks", materialId, sourceHash],
    queryFn: () => figureApi.links(materialId, sourceHash),
    enabled: !!sourceHash && (open || state.status !== "initial"),
    retry: false,
  });
  const courseId = study?.courseId;
  const concepts = useQuery({
    queryKey: ["knowledgePoints", "pageLinks", courseId, materialId, sourceHash],
    enabled: open && !!courseId, retry: false,
    queryFn: () => conceptLinks(materialId, courseId!),
  });
  const points = useMemo(() => concepts.data?.filter(c => c.page <= page && page <= c.end) ?? [], [concepts.data, page]);
  const questions = useQuery({
    queryKey: ["questions", "pageLinks", courseId, materialId, sourceHash],
    enabled: open && points.length > 0, retry: false,
    queryFn: () => api.questionsList({ materialId }),
  });
  const path = study?.path;
  const items = useMemo(() => {
    const links: Connection[] = [...anchors, ...query.data ?? []];
    if (path && points.length) {
      const ids = new Set(points.map(p => p.id));
      for (const p of points) links.push({ ...p, kind: "concept",
        path: studyTarget(path, "knowledgePoints", materialId, { kpId: p.id }) });
      for (const q of questions.data ?? []) {
        if (q.materialId !== materialId || q.courseId !== courseId || !q.kpIds.some(id => ids.has(id))) continue;
        links.push({ id: q.id, title: q.stem, page, end: page, kind: "question",
          path: studyTarget(path, "practice", materialId, { questionId: q.id }) });
      }
    }
    return linksOnPage(links, page);
  }, [anchors, query.data, page, path, materialId, courseId, points, questions.data]);
  const figure = items.find(item => item.kind === "figure" && expanded === "figure:" + item.id);
  useEffect(() => {
    if (panel.current) {
      panel.current.scrollTop = 0;
      panel.current.focus({ preventScroll: true });
    }
  }, [open, figure?.id, page]);
  useEffect(() => {
    if (!open) return;
    function outside(e: PointerEvent) {
      if (e.target instanceof Node && !panel.current?.contains(e.target) && !button.current?.contains(e.target)) setOpen(false);
    }
    document.addEventListener("pointerdown", outside);
    return () => document.removeEventListener("pointerdown", outside);
  }, [open]);
  const close = () => { setOpen(false); button.current?.focus(); };
  const loading = query.isFetching || concepts.isFetching || questions.isFetching || state.status === "loading" || state.status === "initial";
  const error = query.isError || concepts.isError || (points.length > 0 && questions.isError) || state.status === "loadError";
  return <>
    <Button type="button" ref={button} variant={open ? "secondary" : "ghost"} size="sm"
      className="relative shrink-0 gap-1" aria-expanded={open} aria-controls={open ? id : undefined}
      data-testid="reader-page-links" title={label} aria-label={label}
      onClick={() => { setExpanded(undefined); setOpen(!open); }}>
      <Link2 /><span className="hidden @min-[960px]/reader:inline">{label}</span>
      {!!items.length && <span className="rounded-full bg-primary/10 px-1 text-[11px] tabular-nums text-primary-text">
        {items.length}
      </span>}
    </Button>
    {open && <aside ref={panel} id={id} role="dialog" aria-label={label} tabIndex={-1}
      className="absolute right-2 top-full z-40 mt-1 max-h-[min(78dvh,670px)] w-[min(420px,calc(100%-1rem))] overflow-auto overscroll-contain rounded-xl border border-border bg-background text-sm shadow-lg outline-none"
      onKeyDown={e => { if (e.key === "Escape" && !e.nativeEvent.isComposing) { e.stopPropagation(); close(); } }}>
      <div className="sticky top-0 z-10 flex items-center gap-2 border-b border-border bg-background px-3 py-2">
        {figure ? <Button type="button" size="sm" variant="ghost" className="-ml-2" disabled={pending}
          onClick={() => setExpanded(undefined)}>
          <ArrowLeft />{zh ? "返回本页关联" : "Back to links"}
        </Button> : <>
          <strong>{t("quickNotes.page", { page })}</strong>
          <span className="text-xs text-muted-foreground">{label} · {items.length}</span>
        </>}
        <Button type="button" size="icon" variant="ghost" className="ml-auto size-8"
          aria-label={zh ? "关闭关联" : "Close links"} onClick={close}><X /></Button>
      </div>
      {figure ? <VisualReviewer card={figure} openBook onRated={close} onPendingChange={setPending} /> : <>
        {error && <p role="alert" className="px-4 py-3 text-xs text-destructive">
          {zh ? "部分关联加载失败。" : "Some links could not be loaded."}
          <button type="button" className="ml-2 underline" onClick={() => {
            if (query.isError) void query.refetch();
            if (state.status === "loadError") void session.load(defaultTitle);
            if (concepts.isError) void concepts.refetch();
            if (questions.isError && points.length) void questions.refetch();
          }}>{t("quickNotes.retry")}</button>
        </p>}
        {!items.length && !error && <p className="p-4 text-xs leading-5 text-muted-foreground" role="status">
          {loading ? t("common.loading") : zh ? "选中文字记入随手记，或把本页截图制成图卡，之后就能在这里找到。" :
            "Save a quote or create a card from this page to find it here."}
        </p>}
        <ul className="divide-y divide-border">
          {items.map(item => {
            const key = item.kind + ":" + item.id;
            const visible = key === expanded;
            const Icon = icons[item.kind];
            const expandable = item.kind !== "note" && !("path" in item);
            const title = item.kind === "note" && !item.title
              ? item.image ? (zh ? "截图" : "Screenshot") : (zh ? "页码引用" : "Page reference") : item.title;
            return <li key={key} className="flex min-w-0 flex-wrap items-center">
              <button type="button" disabled={pending} aria-expanded={expandable ? visible : undefined}
                className="flex min-w-0 flex-1 items-center gap-2.5 px-3 py-3 text-left hover:bg-muted/60 focus-visible:outline-primary"
                onClick={() => {
                  if (item.kind === "note") { setOpen(false); openNote(item.id); }
                  else if ("path" in item) void openAfterSave(item.path, { kind: "reader", page });
                  else setExpanded(visible ? undefined : key);
                }}>
                <Icon className="size-4 shrink-0 text-primary-text" />
                <span className="shrink-0 text-xs text-muted-foreground">
                  {item.kind === "concept" ? t("workspace.tabs.knowledgePoints") : item.kind === "question" ? t("studyLinks.related") : labels[item.kind]}
                </span>
                <span className="line-clamp-2 min-w-0 flex-1 leading-relaxed [overflow-wrap:anywhere]"><DocExcerpt text={title} /></span>
                <ChevronRight className={"size-4 shrink-0 text-muted-foreground " + (visible ? "rotate-90" : "")} />
              </button>
              {item.kind === "note" && <Button type="button" size="icon" variant="ghost" className="mr-1 shrink-0"
                title={t("learningSpace.tabs.notes")} aria-label={t("studyLinks.openNote", { page: item.page })}
                onClick={() => void openAfterSave("/notes?" + new URLSearchParams({ material: materialId, ref: item.id }),
                  { kind: "reader", page })}>
                <ExternalLink />
              </Button>}
              {visible && expandable && <div className="min-w-0 basis-full px-3 pb-3">
                <p className="whitespace-pre-wrap rounded-lg bg-muted/60 p-3 text-sm [overflow-wrap:anywhere]">
                  <DocExcerpt text={item.detail || (zh ? "可在错题本中查看作答记录。" : "See your attempts in Mistakes.")} />
                </p>
              </div>}
            </li>;
          })}
        </ul>
      </>}
    </aside>}
  </>;
}
