import { useEffect, useState } from "react";
import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";
import { useStore } from "zustand";
import { ArrowLeft, BookMarked, BookOpen, Download, ListChecks, NotebookPen, Search, Sparkles, Trash2 } from "lucide-react";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import { EmptyState, PageHeader } from "@/components/common";
import { StudyBackButton, studyPath, studyTarget } from "@/components/learning/StudyNavigation";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/form";
import { ConfirmModal } from "@/components/ConfirmModal";
import { LearningSpaceTabs } from "@/components/LearningSpaceTabs";
import { useErrorText } from "@/lib/errors";
import { api } from "@/lib/ipc";
import { quickNotesApi, type QuickNoteSummary } from "@/lib/quickNotesIpc";
import { cn } from "@/lib/utils";
import { useNoteSession } from "./noteSession";
import { useNoteNavigation } from "./useNoteNavigation";
import { QuickNoteEditor } from "./QuickNoteEditor";
import { PaperColors, paperStyle, useNotePaper } from "./NotePaper";

const limit = 50;
const action = "inline-flex shrink-0 items-center gap-1 rounded-md px-2 py-1.5 text-xs hover:bg-muted disabled:opacity-50 [&_svg]:size-3.5";

function excerptText(markdown: string) {
  // SQLite returns a prefix, which may end partway through a reference URL.
  return markdown
    .replace(/!?\[([^\]\n]*)\]\(ks-note-ref:[\da-f-]+\)/gi, "$1")
    .replace(/!?\[([^\]\n]*)\]\(ks[^)\n]*$/i, "$1…")
    .replace(/^[ \t]*(?:>[ \t]*|#{1,6}[ \t]+|[-*+][ \t]+)/gm, "")
    .replace(/\*\*(.+?)\*\*/g, "$1")
    .replace(/\$([^$\n]+)\$/g, "$1")
    .replace(/\\([\\`*_{}[\]()#+.:!|<>~$&=-])/g, "$1")
    .replaceAll("&#183;", "·")
    .replace(/\n{2,}/g, "\n")
    .trim();
}

function NoteItem({ note, selected, onOpen }: {
  note: QuickNoteSummary;
  selected: string | null;
  onOpen: () => void;
}) {
  const { t, i18n } = useTranslation();
  const paper = useNotePaper(note.materialId);
  const current = selected === note.materialId;
  const source = [note.courseTitle, !note.title.includes(note.materialTitleSnapshot) && note.materialTitleSnapshot]
    .filter(Boolean).join(" · ");
  const date = <time className="shrink-0 text-[11px] tabular-nums">{new Date(note.updatedAt).toLocaleDateString(i18n.language)}</time>;
  const status = note.sourceStatus !== "available" && <span className="text-xs">{t(`quickNotes.${note.sourceStatus}`)}</span>;
  const excerpt = excerptText(note.excerpt);

  if (selected) return (
    <button type="button" data-paper={paper.color} style={paperStyle(paper)} aria-current={current} onClick={onOpen}
      className={cn("block w-full rounded-lg p-3 text-left text-xs text-muted-foreground hover:bg-foreground/5",
        current && "bg-foreground/7 hover:bg-foreground/7")}>
      <span className="flex items-center gap-2">
        <span aria-hidden className="ks-paper-mark shrink-0" />
        <span className="flex-1 truncate text-sm font-medium text-foreground">{note.title}</span>
        {date}
      </span>
      {source && <span className="my-1 block truncate">{source}</span>}
      <span className="line-clamp-2 break-words">{excerpt}</span>
      {status}
    </button>
  );

  return (
    <button type="button" data-paper={paper.color} style={paperStyle(paper)} onClick={onOpen}
      className="ks-note-paper ks-paper-preview relative flex min-h-56 min-w-0 flex-col overflow-hidden text-left">
      <span className="ks-paper-band flex w-full items-center gap-2 px-4 py-2 text-xs text-muted-foreground">
        <span className="flex-1 truncate">{source || note.materialTitleSnapshot}</span>
        {date}
      </span>
      <span className="ks-paper-body flex flex-1 flex-col pb-2">
        <span className="mx-4 mt-3 line-clamp-2 shrink-0 text-[15px] font-semibold leading-snug [overflow-wrap:anywhere]">{note.title}</span>
        <span className="mx-4 my-2 line-clamp-5 whitespace-pre-line text-sm leading-6 [overflow-wrap:anywhere]">{excerpt}</span>
        {status && <span className="mt-auto px-4 pb-3">{status}</span>}
      </span>
      <span aria-hidden className="ks-paper-fold pointer-events-none absolute bottom-0 right-0 size-5" />
    </button>
  );
}

function Detail({ id, path, refId, onMoved }: { id: string; path?: string; refId: string | null; onMoved: (deleted: boolean) => void }) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const session = useNoteSession(id);
  const openAfterSave = useNoteNavigation(session);
  const paper = useNotePaper(id);
  const { note, status, backups } = useStore(session.state);
  const client = useQueryClient();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [focusRef, setFocusRef] = useState(refId ? { id: refId } : undefined);
  useEffect(() => { void session.load(t("common.untitled")); }, [session, t]);
  useEffect(() => {
    if (note) void client.invalidateQueries({ queryKey: ["quick-notes"] });
  }, [note, client]);

  async function run(task: "export" | "delete") {
    if (!note || busy) return;
    setBusy(true);
    setMessage("");
    try {
      if (task === "export") {
        if (!await session.flush()) return;
        const path = await quickNotesApi.export(note.id);
        if (path) setMessage(t("quickNotes.exported", { path }));
      } else if (await session.setDeleted(true)) onMoved(true);
    } catch (error) {
      setMessage(errorText(error));
    } finally {
      setConfirm(false);
      setBusy(false);
    }
  }

  if (!note && status === "idle" && !backups.length) {
    return <p className="p-4 text-sm text-muted-foreground">{t("quickNotes.empty")}</p>;
  }
  return <section data-paper={paper.color} style={paperStyle(paper)} className="ks-note-paper flex h-full min-h-0 min-w-0 flex-col overflow-hidden">
    {note && <div className="ks-paper-band flex flex-wrap items-center gap-1 px-2 py-1">
      <span className="min-w-0 flex-1 truncate px-1 text-xs text-muted-foreground" title={note.materialTitleSnapshot}>{note.materialTitleSnapshot}</span>
      {!note.deletedAt && <PaperColors key={id} materialId={id} />}
      {note.sourceStatus !== "missing" && <button className={action} disabled={busy}
        onClick={() => void openAfterSave("/reader/" + encodeURIComponent(id))}><BookOpen />{t("quickNotes.source")}</button>}
      {!note.deletedAt && <>
        {note.sourceStatus === "available" && path && <>
          <button className={action} disabled={busy}
            onClick={() => void openAfterSave(studyTarget(path, "knowledgePoints", id))}>
            <BookMarked />{t("workspace.tabs.knowledgePoints")}
          </button>
          <button className={action} disabled={busy}
            onClick={() => void openAfterSave(studyTarget(path, "practice", id))}>
            <ListChecks />{t("workspace.tabs.practice")}
          </button>
        </>}
        {note.sourceStatus === "available" && <button className={action} disabled={busy}
          onClick={() => useTutorDrawerStore.getState().openTutor({
            scopeType: "material", scopeId: id, materialId: id, label: note.materialTitleSnapshot,
          })}><Sparkles />{t("tutor.askAction")}</button>}
        <button className={action} disabled={busy} onClick={() => void run("export")}><Download />{t("quickNotes.export")}</button>
        <button className={cn(action, "hover:text-destructive")} disabled={busy} aria-label={t("common.delete")}
          title={t("common.delete")} onClick={() => setConfirm(true)}><Trash2 /></button>
      </>}
    </div>}
    <div className="ks-paper-body flex min-h-0 flex-1 flex-col">
      {message && <p role="status" className="break-all px-3 py-2 text-xs">{message}</p>}
      <QuickNoteEditor session={session} defaultTitle={t("common.untitled")} onRefresh={() => onMoved(false)}
        focusRef={focusRef} onFocused={() => setFocusRef(undefined)} />
    </div>
    <ConfirmModal isOpen={confirm} title={t("quickNotes.confirmDelete")} description={t("quickNotes.deleteInfo")}
      onCancel={() => setConfirm(false)} isPending={busy} onConfirm={() => void run("delete")} />
  </section>;
}

export function NotesPage() {
  const { t } = useTranslation();
  const [params, setParams] = useSearchParams();
  const [deleted, setDeleted] = useState(false);
  const [search, setSearch] = useState("");
  const [query, setQuery] = useState("");
  const [courseId, setCourse] = useState("");
  const [materialId, setMaterial] = useState("");
  const selected = params.get("material");
  const client = useQueryClient();
  const courses = useQuery({ queryKey: ["courses", "notes"], queryFn: () => api.courseList(true) });
  const materials = useQuery({ queryKey: ["materials", "notes"], queryFn: () => api.materialList({}) });
  useEffect(() => {
    const timeout = window.setTimeout(() => setQuery(search.trim()), 220);
    return () => window.clearTimeout(timeout);
  }, [search]);
  const list = useInfiniteQuery({
    queryKey: ["quick-notes", query, courseId, materialId, deleted],
    initialPageParam: 0,
    staleTime: 0,
    queryFn: ({ pageParam }) => quickNotesApi.list({
      query: query || undefined, courseId: courseId || undefined, materialId: materialId || undefined,
      deleted, limit, offset: pageParam,
    }),
    getNextPageParam: (last, _, offset) => last.length === limit ? offset + limit : undefined,
  });
  const notes = list.data?.pages.flat() ?? [];
  const file = materials.data?.find(m => m.id === selected && m.parseStatus === "ready");
  const course = file && courses.data?.find(c => c.id === file.courseId);
  const path = course ? studyPath(course.id, course.isImplicit) : undefined;
  const refId = params.get("ref");
  const select = (id?: string) => setParams(id ? { material: id } : {}, { replace: true });
  return <div className="flex h-full min-h-96 flex-col gap-4 @container">
    <LearningSpaceTabs activeTab="notes" />
    <PageHeader
      title={t("learningSpace.tabs.notes")}
      leading={selected && (
        <Button type="button" size="icon" variant="outline" className="size-8 shrink-0" onClick={() => select()}
          title={t("quickNotes.backToNotes")} aria-label={t("quickNotes.backToNotes")}><ArrowLeft /></Button>
      )}
      actions={
        <div className="flex min-w-0 flex-1 basis-[28rem] flex-wrap items-center justify-end gap-2">
          <StudyBackButton />
          <div className="relative min-w-36 flex-1 @lg:max-w-xs">
            <Search aria-hidden className="pointer-events-none absolute top-1/2 left-3 z-10 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <Input type="search" className="h-8 pl-9" maxLength={200} aria-label={t("quickNotes.search")}
              placeholder={t("quickNotes.search")} value={search} onChange={e => setSearch(e.target.value)} />
          </div>
          <Select className="h-8 min-w-0 max-w-32" value={courseId} aria-label={t("quickNotes.courses")}
            onChange={e => { setCourse(e.target.value); setMaterial(""); }}>
            <option value="">{t("quickNotes.courses")}</option>
            {courses.data?.filter(c => !c.isImplicit).map(c => <option key={c.id} value={c.id}>{c.title}</option>)}
          </Select>
          <Select className="h-8 min-w-0 max-w-40" value={materialId} aria-label={t("quickNotes.materials")}
            onChange={e => setMaterial(e.target.value)}>
            <option value="">{t("quickNotes.materials")}</option>
            {materials.data?.filter(m => !courseId || m.courseId === courseId).map(m => <option key={m.id} value={m.id}>{m.title}</option>)}
          </Select>
          <Button type="button" size="sm" aria-pressed={deleted} variant={deleted ? "subtle" : "outline"}
            onClick={() => { select(); setDeleted(!deleted); }}><Trash2 />{t("quickNotes.trash")}</Button>
        </div>
      }
    />
    <div className={cn("grid min-h-0 flex-1 grid-rows-1 gap-3", selected &&
      "grid-rows-[minmax(6rem,30%)_1fr] @xl:grid-cols-[minmax(12rem,32%)_1fr] @xl:grid-rows-1")}>
      <div className={cn("min-h-0 overflow-y-auto", selected ? "space-y-1 pr-1" :
        "grid grid-cols-[repeat(auto-fill,minmax(min(100%,16rem),1fr))] content-start gap-4 p-1")}>
        {notes.map(n => <NoteItem key={n.id} note={n} selected={selected} onOpen={() => select(n.materialId)} />)}
        {list.isError ? <button onClick={() => void list.refetch()} className={cn(action, "col-span-full justify-self-center")}>
          {t("quickNotes.loadError")} {t("quickNotes.retry")}
        </button> : !notes.length && <div className="col-span-full">
          {selected || list.isPending ? (
            <p className="p-2 text-sm text-muted-foreground">{t(list.isPending ? "common.loading" : "quickNotes.noResults")}</p>
          ) : (
            <EmptyState icon={NotebookPen} title={t("quickNotes.noResults")}
              description={!deleted && !query && !materialId && !courseId ? t("quickNotes.empty") : ""} />
          )}
        </div>}
        {list.hasNextPage && <button className={cn(action, "col-span-full justify-self-center")} disabled={list.isFetchingNextPage}
          onClick={() => void list.fetchNextPage()}>{t("quickNotes.more")}</button>}
      </div>
      {selected && <Detail key={JSON.stringify([selected, refId])} id={selected} path={path} refId={refId} onMoved={removed => {
        if (removed) select();
        else setDeleted(false);
        void client.invalidateQueries({ queryKey: ["quick-notes"] });
      }} />}
    </div>
  </div>;
}
