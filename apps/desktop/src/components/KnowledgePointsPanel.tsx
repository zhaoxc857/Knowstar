import { DocExcerpt } from "@/components/DocExcerpt";
import { useCallback, useMemo, useState } from "react";
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import { BookMarked, Brain, ExternalLink, ListChecks, Search, ShieldCheck } from "lucide-react";
import { useLocation, useNavigate, useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState } from "@/components/common";
import { chunkTarget, StudyBackButton, studyState, studyTarget } from "@/components/learning/StudyNavigation";
import { SourceNotes } from "@/components/learning/SourceNotes";
import { VirtualizedList } from "@/components/VirtualizedList";
import { Badge, Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { SpecializedAgentModal } from "@/features/tutor/SpecializedAgentModal";
import { useErrorText } from "@/lib/errors";
import { api, type KnowledgePointView, type ResolvedChunk } from "@/lib/ipc";

export interface KnowledgePointsPanelProps {
  courseId?: string;
  materialId?: string;
  materialIds?: string[];
  onRefresh?: () => void;
}

function buildTransferContext(
  kp: KnowledgePointView,
  prereqs: KnowledgePointView[],
): string {
  const parts = [`Target KP: ${kp.title}`];
  if (kp.summary.trim()) {
    parts.push(`Summary: ${kp.summary.trim()}`);
  }
  if (prereqs.length > 0) {
    parts.push(`Prerequisites: ${prereqs.map((p) => p.title).join(", ")}.`);
  }
  if (kp.tags.length > 0) {
    parts.push(`Tags: ${kp.tags.join(", ")}.`);
  }
  parts.push(
    "Cross-KP Transfer & Spot-the-Flaw Defense: connect this concept with its prerequisites or neighboring topics, diagnose subtle assumption violations, and defend against counterexamples.",
  );
  return parts.join(" ");
}

export function KnowledgePointsPanel({
  courseId,
  materialId,
  materialIds,
  onRefresh,
}: KnowledgePointsPanelProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const navigate = useNavigate();
  const location = useLocation();
  const [params, setParams] = useSearchParams();
  const focused = params.get("kpId");
  const qc = useQueryClient();

  const [filter, setFilter] = useState("");
  const [resolvedChunksByKp, setResolvedChunksByKp] = useState<
    Record<string, ResolvedChunk[]>
  >({});
  const [resolvingKpId, setResolvingKpId] = useState<string | null>(null);
  const [resolveError, setResolveError] = useState<string | null>(null);
  const [feynmanLaunch, setFeynmanLaunch] = useState<{
    kp: KnowledgePointView;
    defenseMode: boolean;
  } | null>(null);

  const uniqueMaterialIds = useMemo(
    () => Array.from(new Set((materialIds ?? []).filter(Boolean))),
    [materialIds],
  );
  const usePerMaterialQueries = Boolean(!materialId && uniqueMaterialIds.length > 0);

  const singleQuery = useQuery({
    queryKey: ["knowledgePoints", { courseId: courseId ?? null, materialId: materialId ?? null }],
    queryFn: async () =>
      (await api.knowledgePointsList({
        courseId: courseId ?? null,
        materialId: materialId ?? null,
      })) ?? [],
    enabled: !usePerMaterialQueries && Boolean(courseId || materialId),
  });

  const multiQueries = useQueries({
    queries: usePerMaterialQueries
      ? uniqueMaterialIds.map((mid) => ({
          queryKey: ["knowledgePoints", { courseId: null, materialId: mid }],
          queryFn: async () =>
            (await api.knowledgePointsList({ materialId: mid })) ?? [],
        }))
      : [],
  });

  const isLoading = usePerMaterialQueries
    ? multiQueries.some((q) => q.isLoading)
    : singleQuery.isLoading;
  const queryError = usePerMaterialQueries
    ? multiQueries.find((q) => q.error)?.error
    : singleQuery.error;

  const knowledgePoints = useMemo(() => {
    if (!usePerMaterialQueries) return singleQuery.data ?? [];
    const seen = new Map<string, KnowledgePointView>();
    for (const q of multiQueries) {
      for (const kp of q.data ?? []) {
        if (!seen.has(kp.id)) {
          seen.set(kp.id, kp);
        }
      }
    }
    return Array.from(seen.values());
  }, [multiQueries, singleQuery.data, usePerMaterialQueries]);

  const kpById = useMemo(
    () => new Map(knowledgePoints.map((kp) => [kp.id, kp])),
    [knowledgePoints],
  );

  const filteredKps = useMemo(() => {
    if (focused) return knowledgePoints.filter(kp => kp.id === focused);
    const q = filter.trim().toLowerCase();
    if (!q) return knowledgePoints;
    return knowledgePoints.filter(
      (kp) =>
        kp.title.toLowerCase().includes(q) ||
        kp.summary.toLowerCase().includes(q) ||
        kp.tags.some((tag) => tag.toLowerCase().includes(q)),
    );
  }, [filter, focused, knowledgePoints]);

  const openFromPoint = (kpId: string, path: string) =>
    void navigate(path, { state: studyState(location, { kind: "point", kpId }) });

  const handleLoadSources = async (kp: KnowledgePointView) => {
    if (kp.chunkIds.length === 0) return;
    if (resolvedChunksByKp[kp.id]) {
      // If already loaded, jump directly to the first chunk if available
      const first = resolvedChunksByKp[kp.id][0];
      if (first) openFromPoint(kp.id, chunkTarget(first));
      return;
    }

    setResolvingKpId(kp.id);
    setResolveError(null);
    try {
      const resolved = ((await api.chunksResolve(kp.chunkIds)) ?? []).filter(chunk =>
        kp.chunkIds.includes(chunk.chunkId) && (!kp.materialId || kp.materialId === chunk.materialId));
      setResolvedChunksByKp((prev) => ({ ...prev, [kp.id]: resolved }));
    } catch (err) {
      setResolveError(errorText(err));
    } finally {
      setResolvingKpId(null);
    }
  };

  const handleFeynmanCompleted = useCallback(() => {
    void qc.invalidateQueries({ queryKey: ["knowledgeGraph"] });
    void qc.invalidateQueries({ queryKey: ["knowledgePoints"] });
    void qc.invalidateQueries({ queryKey: ["flashcards"] });
    void qc.invalidateQueries({ queryKey: ["mistakes"] });
    onRefresh?.();
  }, [onRefresh, qc]);

  if (isLoading) {
    return (
      <div className="py-10 text-center text-sm text-muted-foreground">
        {t("common.loading")}
      </div>
    );
  }

  if (queryError) {
    return (
      <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
        <StudyBackButton />
        {errorText(queryError)}
      </div>
    );
  }

  return (
    <div className="space-y-4" data-testid="knowledge-points-panel">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <StudyBackButton />
        {focused ? <Button type="button" variant="outline" size="sm" onClick={() => {
          const next = new URLSearchParams(params);
          next.delete("kpId");
          setFilter("");
          setParams(next, { replace: true, state: location.state });
        }}>{t("studyLinks.all")}</Button> : <div className="relative flex-1 min-w-52">
          <Search className="pointer-events-none absolute top-2.5 left-2.5 size-4 text-muted-foreground" />
          <Input
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder={t("kp.searchPlaceholder")}
            aria-label={t("kp.searchPlaceholder")}
            className="pl-8"
          />
        </div>}
        <Badge className="bg-muted">
          {t("kp.totalCount", { count: filteredKps.length })}
        </Badge>
      </div>

      {resolveError && (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">
          {resolveError}
        </div>
      )}

      {filteredKps.length === 0 ? (
        <EmptyState
          icon={BookMarked}
          title={t(focused ? "studyLinks.missing" : "kp.empty")}
          description={focused ? "" : t("kp.emptyDesc")}
        />
      ) : (
        <VirtualizedList
          items={filteredKps}
          getItemKey={(kp) => kp.id}
          estimatedItemHeight={190}
          gap={12}
          overscan={5}
          virtualizeThreshold={30}
          maxHeight="70vh"
          testId="kp-virtualized-list"
          fallbackClassName="space-y-3"
          renderItem={(kp) => {
            const prereqs = kp.prereqIds
              .map((pid) => kpById.get(pid))
              .filter((p): p is KnowledgePointView => Boolean(p));
            const resolvedSources = resolvedChunksByKp[kp.id];

            return (
              <Card data-testid={`kp-card-${kp.id}`}>
                <CardHeader className="pb-2">
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <CardTitle className="min-w-0 text-base [overflow-wrap:anywhere]"><DocExcerpt text={kp.title} /></CardTitle>
                    <div className="flex flex-wrap items-center gap-1.5">
                      <Badge className="bg-muted">
                        {t("kp.difficulty", { value: kp.difficulty })}
                      </Badge>
                      <Badge className="border-primary/40 bg-primary/10 text-primary">
                        {t("kp.importance", { value: kp.importance })}
                      </Badge>
                    </div>
                  </div>
                </CardHeader>
                <CardContent className="space-y-2.5 text-sm">
                  <p className="leading-relaxed text-muted-foreground"><DocExcerpt text={kp.summary} /></p>

                  {kp.tags.length > 0 && (
                    <div className="flex flex-wrap gap-1.5">
                      {kp.tags.map((tag) => (
                        <Badge key={tag} className="bg-muted/70 text-[11px]">
                          {tag}
                        </Badge>
                      ))}
                    </div>
                  )}

                  {prereqs.length > 0 && (
                    <div className="text-xs text-muted-foreground">
                      <span className="font-medium text-foreground">{t("kp.prereqs")}: </span>
                      <DocExcerpt text={prereqs.map((p) => p.title).join(" · ")} />
                    </div>
                  )}

                  <div className="space-y-2 pt-1">
                    <div className="flex flex-wrap items-center gap-2">
                      {kp.chunkIds.length > 0 && (
                        <Button
                          type="button"
                          size="sm"
                          variant="outline"
                          disabled={resolvingKpId === kp.id}
                          onClick={() => void handleLoadSources(kp)}
                        >
                          <ExternalLink className="size-3.5" />
                          {resolvingKpId === kp.id
                            ? t("common.loading")
                            : resolvedSources
                              ? t("kp.openFirstSource")
                              : t("kp.showSources", { count: kp.chunkIds.length })}
                        </Button>
                      )}
                      <Button type="button" size="sm" variant="outline" onClick={() => openFromPoint(kp.id,
                        studyTarget(location.pathname, "practice", materialId, { kpId: kp.id }))}>
                        <ListChecks className="size-3.5" />{t("studyLinks.practice")}
                      </Button>
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        data-testid={`kp-feynman-btn-${kp.id}`}
                        onClick={() => setFeynmanLaunch({ kp, defenseMode: false })}
                      >
                        <Brain className="size-3.5 text-emerald-600 dark:text-emerald-400" />
                        {t("agentsLearning.feynmanTeachBackTrigger")}
                      </Button>
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        data-testid={`kp-transfer-defense-btn-${kp.id}`}
                        onClick={() => setFeynmanLaunch({ kp, defenseMode: true })}
                      >
                        <ShieldCheck className="size-3.5 text-indigo-600 dark:text-indigo-400" />
                        {t("p2Learning.transferDefenseBadge")}
                      </Button>
                    </div>

                    {resolvedSources && (
                      <div className="space-y-1.5" data-testid={`kp-sources-${kp.id}`}>
                        {resolvedSources.length === 0 ? (
                          <div className="text-xs text-muted-foreground">
                            {t("kp.sourcesMissing")}
                          </div>
                        ) : (
                          resolvedSources.map((chunk) => (
                            <button
                              key={chunk.chunkId}
                              type="button"
                              onClick={() => openFromPoint(kp.id, chunkTarget(chunk))}
                              className="block w-full rounded-md border border-border bg-muted/30 p-2 text-left text-xs transition-colors hover:border-primary/50 hover:bg-accent/50"
                            >
                              <div className="font-medium text-primary">
                                {chunk.materialTitle} · <DocExcerpt text={chunk.sectionTitle} /> ·{" "}
                                {t("doc.citation.page", { page: chunk.pageStart })}
                              </div>
                              <div className="mt-0.5 line-clamp-2 text-muted-foreground">
                                <DocExcerpt text={chunk.snippet} />
                              </div>
                            </button>
                          ))
                        )}
                        {!!resolvedSources.length && kp.materialId && <SourceNotes materialId={kp.materialId}
                          chunks={resolvedSources} origin={{ kind: "point", kpId: kp.id }} />}
                      </div>
                    )}
                  </div>
                </CardContent>
              </Card>
            );
          }}
        />
      )}

      <SpecializedAgentModal
        isOpen={Boolean(feynmanLaunch)}
        onClose={() => setFeynmanLaunch(null)}
        agentId="feynman-examiner"
        title={feynmanLaunch?.kp.title ?? null}
        scopeKind="kp"
        scopeId={feynmanLaunch?.kp.id ?? null}
        kpId={feynmanLaunch?.kp.id ?? null}
        defenseMode={feynmanLaunch?.defenseMode ?? false}
        transferContext={
          feynmanLaunch?.defenseMode
            ? buildTransferContext(
                feynmanLaunch.kp,
                feynmanLaunch.kp.prereqIds
                  .map((pid) => kpById.get(pid))
                  .filter((p): p is KnowledgePointView => Boolean(p)),
              )
            : null
        }
        onCompleted={handleFeynmanCompleted}
      />
    </div>
  );
}
