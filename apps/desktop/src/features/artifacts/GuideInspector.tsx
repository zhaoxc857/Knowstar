import { DocExcerpt } from "@/components/DocExcerpt";
import { useMemo, useState } from "react";
import { useStore } from "zustand";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { BookOpen, Check, ChevronDown, ExternalLink, FileSearch, ListOrdered } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { buildCitationReaderUrl } from "@/components/CitationLink";
import { ConfirmModal } from "@/components/ConfirmModal";
import { applyTaskEventToCache, bindWorkspace } from "@/components/TaskDrawer";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { estimatedPrice } from "@/lib/cost";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { useErrorText } from "@/lib/errors";
import { api, isAppError, type ArtifactDetail, type ResolvedChunk, type RunSkillRequest } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { GuideUnits, type GuideUnit } from "./GuideUnits";
import { useGuideCopy } from "./guideCopy";

interface Point {
  id: string;
  title: string;
  cited: boolean;
  source: ResolvedChunk | null;
}

function inspection(metadata: string) {
  try {
    const meta = JSON.parse(metadata);
    return {
      points: Array.isArray(meta?.guideCoverage) ? meta.guideCoverage as Point[] : null,
      canRewrite: meta?.guideCanRewrite === true,
    };
  } catch {
    return { points: null, canRewrite: false };
  }
}

function Coverage({ points }: { points: Point[] }) {
  const copy = useGuideCopy();
  const { t } = useTranslation();
  const [filter, setFilter] = useState<"all" | "uncited" | "unlinked">("all");
  const [search, setSearch] = useState("");
  const uncited = points.filter((p) => !p.cited && p.source).length;
  const unlinked = points.filter((p) => !p.source).length;
  const matches = points.filter((p) =>
    (filter === "all" || (filter === "unlinked" ? !p.source : !p.cited && p.source))
    && p.title.toLowerCase().includes(search.trim().toLowerCase()),
  );

  if (!points.length) return <p className="ks-hint">{copy.noTopics}</p>;
  return (
    <div className="space-y-3">
      <p className="ks-hint">{copy.basis}</p>
      <div className="flex flex-wrap items-center gap-1.5">
        {(["all", "uncited", "unlinked"] as const).map((key) => (
          <Button
            key={key}
            size="sm"
            variant={filter === key ? "subtle" : "ghost"}
            aria-pressed={filter === key}
            className="px-2 text-xs"
            onClick={() => setFilter(key)}
          >
            {copy[key]} {key === "all" ? points.length : key === "uncited" ? uncited : unlinked}
          </Button>
        ))}
        {points.length > 6 && (
          <Input className="ml-auto h-8 min-w-32 max-w-48 flex-1 text-xs" type="search" placeholder={copy.search}
            aria-label={copy.search} value={search} onChange={(e) => setSearch(e.target.value)} />
        )}
      </div>
      <ul className="max-h-80 divide-y divide-border overflow-y-auto">
        {matches.map(({ id, title, source, cited }) => (
          <li key={id} className="py-2.5">
            <div className="flex flex-wrap items-start justify-between gap-1.5">
              <span className="min-w-0 text-sm font-medium [overflow-wrap:anywhere]">{title}</span>
              <span className={cn("inline-flex items-center gap-1 text-xs", cited ? "text-emerald-700 dark:text-emerald-400" :
                "text-amber-800 dark:text-amber-300")}>
                {cited && <Check className="size-3.5" aria-hidden />}
                {cited ? copy.cited : source ? copy.uncited : copy.unlinked}
              </span>
            </div>
            {source && (
              <>
                <p className="mt-1 line-clamp-2 select-text text-xs leading-relaxed text-muted-foreground [overflow-wrap:anywhere]"><DocExcerpt text={source.snippet} /></p>
                <Link className="mt-1 inline-flex max-w-full items-center gap-1 text-xs text-primary-text hover:underline" to={buildCitationReaderUrl(source)}>
                  <BookOpen aria-hidden className="size-3.5 shrink-0" />
                  <span className="sr-only">{copy.source} </span>
                  <span className="truncate">{source.materialTitle}</span>
                  <span className="shrink-0">{t("doc.citation.page", { page: source.pageStart })}</span>
                  <ExternalLink aria-hidden className="size-3 shrink-0" />
                </Link>
              </>
            )}
          </li>
        ))}
      </ul>
      {!matches.length && <p className="ks-hint">{!search.trim() && !uncited && !unlinked ? copy.noGaps : copy.noMatch}</p>}
    </div>
  );
}

export function GuideInspector({ artifact }: { artifact: ArtifactDetail }) {
  const { generation, restoring } = useStore(materialImportQueue(useQueryClient()).workspace);
  if (restoring) return null;
  return <GuideInspection key={generation} artifact={artifact} />;
}

function GuideInspection({ artifact }: { artifact: ArtifactDetail }) {
  const { summary, metadataJson } = artifact;
  const { points, canRewrite } = useMemo(() => inspection(metadataJson), [metadataJson]);
  const [panel, setPanel] = useState<"sources" | "units" | null>(null);
  const copy = useGuideCopy();
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const current = bindWorkspace(qc);
  const detail = useQuery({
    queryKey: ["task", summary.taskId],
    queryFn: () => api.taskGet(summary.taskId!),
    enabled: panel === "units" && canRewrite && Boolean(summary.taskId),
    retry: false,
  });
  const saved = detail.data;
  const quote = useMutation({
    retry: false,
    mutationFn: async (unit: GuideUnit) => {
      if (!saved || !canRewrite || saved.task.artifactId !== summary.id) throw new Error(copy.loadError);
      const request: RunSkillRequest = {
        skillId: summary.skillId,
        scopeKind: saved.task.scopeKind,
        scopeId: saved.task.scopeId,
        rewriteGuideUnit: { artifactId: summary.id, unitIndex: unit.index },
      };
      const estimate = await api.skillEstimateCost(request);
      const price = estimatedPrice(estimate);
      const cost = price ? t("generate.estimateCostCny", { cost: price }) : t("generate.costUnavailable");
      const description = `${copy.rewriteInfo} ${cost}`;
      return {
        request: estimate.chapterQuoteId ? { ...request, chapterQuoteId: estimate.chapterQuoteId } : request,
        description,
        title: `${copy.rewrite} · ${unit.title}`,
      };
    },
  });
  const start = useMutation({
    retry: false,
    mutationFn: (request: RunSkillRequest) => {
      if (!current()) throw new Error(copy.loadError);
      return api.taskStartSkill(request, (event) => {
        if (current()) applyTaskEventToCache(qc, event);
      });
    },
    onSuccess: (task) => {
      if (!current()) return;
      void qc.invalidateQueries({ queryKey: ["tasks"] });
      useTaskDrawerStore.getState().openDrawer(task.id);
    },
    onSettled: () => quote.reset(),
  });

  const quoteErrorCode = isAppError(quote.error) ? quote.error.code : null;
  const cited = points?.filter((point) => point.cited).length ?? 0;
  if (!points && !canRewrite) return <p className="ks-hint">{copy.unavailable}</p>;
  return (
    <section className="min-w-0 rounded-xl border border-border bg-card text-foreground">
      <div className="flex flex-wrap items-center justify-between gap-1.5 p-2">
        {points && (
          <Button variant={panel === "sources" ? "subtle" : "ghost"} size="sm" aria-expanded={panel === "sources"}
            className="min-h-8 h-auto flex-wrap gap-x-1.5 gap-y-1 whitespace-normal px-2 text-xs"
            onClick={() => setPanel(panel === "sources" ? null : "sources")}>
            <FileSearch aria-hidden />{copy.inspect}
            {points.length > 0 && (
              <>
                <span className="font-semibold tabular-nums">{cited}/{points.length}</span>
                {points.length > cited && (
                  <span className="rounded-md bg-amber-500/10 px-1.5 py-0.5 text-amber-800 dark:text-amber-300">
                    {copy.missing} {points.length - cited}
                  </span>
                )}
              </>
            )}
            <ChevronDown aria-hidden className={cn("transition-transform", panel === "sources" && "rotate-180")} />
          </Button>
        )}
        {canRewrite && summary.taskId && (
          <Button variant={panel === "units" ? "subtle" : "ghost"} size="sm" aria-expanded={panel === "units"} className="gap-1.5 px-2 text-xs"
            onClick={() => setPanel(panel === "units" ? null : "units")}>
            <ListOrdered aria-hidden />{copy.units}
            <ChevronDown aria-hidden className={cn("transition-transform", panel === "units" && "rotate-180")} />
          </Button>
        )}
      </div>
      {panel && (
        <div className="border-t border-border px-4 py-3">
          {panel === "sources" && points && <Coverage points={points} />}
          {panel === "units" && (saved?.guideUnits?.length && saved.task.artifactId === summary.id ? (
            <GuideUnits
              detail={saved}
              citations={artifact.citations}
              estimating={quote.isPending ? quote.variables?.index : undefined}
              busy={(!quote.isIdle && !quote.isError) || start.isPending}
              onRewrite={(unit) => { start.reset(); quote.mutate(unit); }}
            />
          ) : <p className="ks-hint">{detail.isLoading ? t("common.loading") : copy.loadError}</p>)}
        </div>
      )}
      {quote.isError && (
        <p role="alert" className="p-3 text-xs text-destructive">
          {quoteErrorCode === "role_not_configured" || quoteErrorCode === "no_api_key" ? (
            <Link to="/settings?tab=models" className="font-medium text-primary-text hover:underline">
              {t("generate.configureModel")}
            </Link>
          ) : quoteErrorCode ? t(`errors.${quoteErrorCode}`, { defaultValue: copy.quoteFailed }) : copy.quoteFailed}
        </p>
      )}
      {start.error && <p role="alert" className="p-3 text-xs text-destructive">{errorText(start.error)}</p>}
      {quote.data && (
        <ConfirmModal
          isOpen
          title={quote.data.title}
          description={quote.data.description}
          variant="default"
          confirmLabel={copy.confirm}
          isPending={start.isPending}
          onCancel={() => quote.reset()}
          onConfirm={() => { if (quote.data && !start.isPending) start.mutate(quote.data.request); }}
        />
      )}
    </section>
  );
}
