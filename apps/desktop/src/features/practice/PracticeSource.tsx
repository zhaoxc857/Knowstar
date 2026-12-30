import { useState } from "react";
import { type QueryClient, useQueryClient } from "@tanstack/react-query";
import { BookOpen, ChevronDown } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { useLocation, useNavigate } from "react-router";
import { chunkTarget, studyState, type StudyOrigin } from "@/components/learning/StudyNavigation";
import { SourceNotes } from "@/components/learning/SourceNotes";
import { DocExcerpt } from "@/components/DocExcerpt";
import { ReviewPagePreview } from "@/components/review/ReviewPagePreview";
import { api, type KnowledgePointView, type QuestionView } from "@/lib/ipc";
import { materialImportQueue } from "@/lib/materialImportQueue";

interface Hint {
  assisted: boolean;
  pending: boolean;
  request: () => Promise<unknown>;
}
interface Props {
  question: QuestionView;
  kpById: Map<string, KnowledgePointView>;
  hint?: Hint;
  origin?: StudyOrigin;
}

// A topic name or the order of questions in a guide is not evidence of
// which slide a student should see. No lookup until an explicit click.
export function PracticeSource({ question, kpById, hint, origin }: Props) {
  const { generation, restoring } = useStore(materialImportQueue(useQueryClient()).workspace);
  const { courseId, materialId, sectionId, kpIds } = question;
  if (restoring || !sectionId || !materialId) return null;
  const ids = new Set<string>();
  for (const id of kpIds) {
    const kp = kpById.get(id);
    if (kp?.id === id && kp.courseId === courseId && kp.materialId === materialId && kp.sectionId === sectionId) {
      for (const chunkId of kp.chunkIds) ids.add(chunkId);
    }
  }
  if (!ids.size) return null;
  return <SourceToggle key={JSON.stringify([generation, question.id, materialId, sectionId, ...ids])}
    ids={[...ids]} materialId={materialId} sectionId={sectionId} generation={generation} hint={hint} origin={origin} />;
}

interface Scope {
  ids: string[];
  materialId: string;
  sectionId: string;
  generation: number;
}

async function resolveSource(qc: QueryClient, { ids, materialId, sectionId, generation }: Scope) {
  const [sources, chunks] = await Promise.all([
    qc.fetchQuery({
      queryKey: ["reviewSourceList", generation, [materialId]],
      queryFn: () => api.reviewSourceList({ materialIds: [materialId] }),
      retry: false, staleTime: 0,
    }),
    qc.fetchQuery({
      queryKey: ["chunksResolve", generation, materialId, sectionId, ids],
      queryFn: () => api.chunksResolve(ids),
      retry: false, staleTime: 0,
    }),
  ]);
  const source = sources.find((s) => s.materialId === materialId);
  if (!source) return null;
  const selected = chunks.filter((row) => {
    const page = source.pages[row.pageStart - 1];
    return ids.includes(row.chunkId) && row.materialId === materialId && row.sectionId === sectionId
      && row.pageStart === row.pageEnd && page?.page === row.pageStart && page.readerPage === row.pageStart
      && (page.state === "ready" || page.state === "partial");
  });
  if (!selected.length) return null;
  // Multiple pages for a concept are separate excerpts, not grounds for
  // presenting any one page as the unique source.
  const single = source.pdfPreview && selected.every((row) => row.pageStart === selected[0].pageStart);
  if (!single && !selected.some((row) => row.snippet.trim())) return null;
  return { source, selected, single };
}

type Resolved = NonNullable<Awaited<ReturnType<typeof resolveSource>>>;

function SourceToggle({ hint, origin, ...scope }: Scope & Pick<Props, "hint" | "origin">) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const [panel, setPanel] = useState<Resolved | "loading" | "missing" | null>(null);
  const expanded = panel !== null;
  async function toggle(button: HTMLButtonElement) {
    if (expanded) {
      setPanel(null);
      return;
    }
    setPanel("loading");
    const page = await resolveSource(qc, scope).catch(() => null);
    // The learner may have submitted, changed questions or restored another
    // workspace while the lookup ran. Never start a stale assisted attempt.
    if (!button.isConnected) return;
    if (!page) {
      setPanel("missing");
      return;
    }
    if (hint && !hint.assisted) {
      try {
        await hint.request();
      } catch {
        // The attempt controller reports failures and owns the retry token.
        setPanel(null);
        return;
      }
    }
    setPanel(page);
  }
  return (
    <section className="min-w-0 space-y-2 text-xs">
      <button type="button" data-testid={hint ? "quiz-source-hint" : "quiz-source-toggle"}
        aria-expanded={expanded} disabled={panel === "loading" || hint?.pending}
        className="flex min-h-8 items-center gap-1.5 font-medium text-primary hover:underline disabled:opacity-60"
        onClick={(event) => { void toggle(event.currentTarget); }}>
        <BookOpen className="size-4" aria-hidden />
        {hint ? t(hint.assisted ? "practice.runner.sourceAssisted" : "practice.runner.sourceHint")
          : t("kp.showSources", { count: scope.ids.length })}
        <ChevronDown className={expanded ? "size-4 rotate-180" : "size-4"} aria-hidden />
      </button>
      {panel === "loading" && <p role="status">{t("doc.citation.loading")}</p>}
      {panel === "missing" && <p role="status" className="text-muted-foreground">{t("doc.citation.missing")}</p>}
      {panel && typeof panel === "object" && (!hint || hint.assisted) && <SourcePage {...panel} origin={origin} />}
    </section>
  );
}

function SourcePage({ source, selected, single, origin }: Resolved & Pick<Props, "origin">) {
  const { t } = useTranslation();
  const excerpts = selected.map((row) => (
    <div key={row.chunkId} className="max-w-full overflow-x-auto py-1">
      <div className="font-medium">{source.title} · {t("doc.citation.page", { page: row.pageStart })}</div>
      <DocExcerpt text={row.snippet} />
    </div>
  ));
  const page = selected[0].pageStart;
  const label = source.title + " · " + t("doc.citation.page", { page });
  return (
    <div className="space-y-2 rounded-lg border p-3 leading-relaxed" data-testid="quiz-source-page">
      {single ? (
        <>
          <div className="font-medium">{label}</div>
          <ReviewPagePreview key={source.revision} materialId={source.materialId}
            page={page} count={source.pageCount} name={label} fallback={excerpts} />
        </>
      ) : excerpts}
      {origin && <SourceLinks selected={selected} origin={origin} />}
    </div>
  );
}

function SourceLinks({ selected, origin }: Pick<Resolved, "selected"> & { origin: StudyOrigin }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const location = useLocation();
  const pages = new Map(selected.map(chunk => [chunk.pageStart, chunk]));
  return <>
    <div className="flex flex-wrap gap-2">
      {[...pages.values()].map(chunk => <button type="button" key={chunk.chunkId}
        className="inline-flex min-h-7 items-center gap-1 text-primary-text hover:underline"
        onClick={() => void navigate(chunkTarget(chunk), { state: studyState(location, origin) })}>
        <BookOpen className="size-3.5" />{t("studyLinks.openPage", { page: chunk.pageStart })}
      </button>)}
    </div>
    <SourceNotes chunks={selected} materialId={selected[0].materialId} origin={origin} />
  </>;
}
