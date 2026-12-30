import { useEffect, useId, useMemo, useRef, useState } from "react";
import { DocExcerpt } from "@/components/DocExcerpt";
import { useQuery } from "@tanstack/react-query";
import { useStore } from "zustand";
import { ArrowLeft, BookOpenCheck, ChevronRight, Layers, Link2, NotebookPen, ScanSearch, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { activeReferenceIds } from "@/features/quickNotes/noteLinks";
import type { NoteSession, NoteState } from "@/features/quickNotes/noteSession";
import { figureApi, type PageLink } from "@/lib/figureIpc";
import { VisualReviewer } from "./VisualReviewer";

type NoteAnchor = Pick<PageLink, "id" | "page" | "end" | "title"> & { kind: "note"; image: boolean };
type Connection = NoteAnchor | PageLink;

export function noteAnchors({ note, bodyMarkdown, pending }: Pick<NoteState, "note" | "bodyMarkdown" | "pending">, materialId: string) {
  if (note && (note.materialId !== materialId || note.deletedAt != null || note.sourceStatus !== "available")) return [];
  const active = activeReferenceIds(bodyMarkdown);
  const anchors: NoteAnchor[] = [];
  for (const item of [...note?.refs ?? [], ...pending]) {
    if (item.sourceMaterialId !== materialId || !item.pageStart ||
        item.kind === "tutor" || (item.sourceStatus && item.sourceStatus !== "available")) continue;
    if (!active.delete(item.id)) continue;
    anchors.push({ kind: "note", id: item.id, page: item.pageStart, end: item.pageEnd ?? item.pageStart,
      title: item.quoteSnapshot?.trim() || "", image: item.kind === "image" });
  }
  return anchors;
}

export function linksOnPage(links: Connection[], page: number) {
  const found = new Map<string, Connection>();
  for (const item of links) {
    if (item.page <= page && page <= item.end) found.set(item.kind + ":" + item.id, item);
  }
  return [...found.values()];
}

const icons = { note: NotebookPen, figure: ScanSearch, card: Layers, mistake: BookOpenCheck };

interface Props {
  session: NoteSession;
  defaultTitle: string;
  sourceHash: string;
  page: number;
  openNote: (id: string) => void;
}

export function PageConnections({ session, defaultTitle, sourceHash, page, openNote }: Props) {
  const { t, i18n } = useTranslation();
  const zh = i18n.language.startsWith("zh");
  const materialId = session.materialId;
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
  const items = useMemo(() => linksOnPage([...anchors, ...query.data ?? []], page), [anchors, query.data, page]);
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
  const loading = query.isFetching || state.status === "loading" || state.status === "initial";
  const error = query.isError || state.status === "loadError";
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
            void query.refetch(); void session.load(defaultTitle);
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
            const title = item.kind === "note" && !item.title
              ? item.image ? (zh ? "截图" : "Screenshot") : (zh ? "页码引用" : "Page reference") : item.title;
            return <li key={key} className="min-w-0">
              <button type="button" disabled={pending} aria-expanded={item.kind === "note" ? undefined : visible}
                className="flex w-full items-center gap-2.5 px-3 py-3 text-left hover:bg-muted/60 focus-visible:outline-primary"
                onClick={() => {
                  if (item.kind === "note") { setOpen(false); openNote(item.id); }
                  else setExpanded(visible ? undefined : key);
                }}>
                <Icon className="size-4 shrink-0 text-primary-text" />
                <span className="shrink-0 text-xs text-muted-foreground">{labels[item.kind]}</span>
                <span className="line-clamp-2 min-w-0 flex-1 leading-relaxed [overflow-wrap:anywhere]"><DocExcerpt text={title} /></span>
                <ChevronRight className={"size-4 shrink-0 text-muted-foreground " + (visible ? "rotate-90" : "")} />
              </button>
              {visible && item.kind !== "note" && <div className="px-3 pb-3">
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
