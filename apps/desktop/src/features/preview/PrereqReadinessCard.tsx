import { useState } from "react";
import { DocExcerpt } from "@/components/DocExcerpt";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertCircle, CheckCircle2, ExternalLink, HelpCircle, RefreshCw, Sparkles } from "lucide-react";
import { useNavigate } from "react-router";
import { useTranslation } from "react-i18next";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import { api, type PrereqItem } from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

export interface PrereqReadinessCardProps {
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  hasReadyMaterials: boolean;
  outLang: string;
  addonSkillIds?: string[];
}

export function PrereqReadinessCard({
  scopeKind,
  scopeId,
  courseId,
  materialId,
  planId,
  hasReadyMaterials,
  outLang,
  addonSkillIds,
}: PrereqReadinessCardProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);

  const [remediatingKpId, setRemediatingKpId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [jumpingKpId, setJumpingKpId] = useState<string | null>(null);

  const prereqQuery = useQuery({
    queryKey: [
      "prereqCheck",
      {
        courseId: courseId ?? null,
        materialId: materialId ?? null,
        planId: planId ?? null,
      },
    ],
    queryFn: () =>
      api.previewPrereqCheck({
        courseId: courseId ?? null,
        materialId: materialId ?? null,
        planId: planId ?? null,
      }),
    enabled: Boolean(courseId || materialId || planId),
  });

  const handleRemediate = async (item?: PrereqItem) => {
    setActionError(null);
    const key = item?.kpId ?? "__all__";
    setRemediatingKpId(key);
    try {
      const task = await api.taskStartSkill(
        {
          skillId: "ks.preview.prereq-check",
          scopeKind,
          scopeId,
          outLang,
          customPrompt: item
            ? t("preview.prereq.remediatePrompt", { title: item.kpTitle })
            : null,
          title: item ? `${t("preview.prereq.title")} — ${item.kpTitle}` : null,
          ...(addonSkillIds && addonSkillIds.length > 0 ? { addonSkillIds } : {}),
        },
        (ev) => applyTaskEventToCache(qc, ev),
      );
      await qc.invalidateQueries({ queryKey: ["tasks"] });
      openDrawer(task.id);
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setRemediatingKpId(null);
    }
  };

  const handleJumpSource = async (item: PrereqItem) => {
    if (item.chunkIds.length === 0) return;
    setActionError(null);
    setJumpingKpId(item.kpId);
    try {
      const resolved = await api.chunksResolve([item.chunkIds[0]]);
      if (resolved.length > 0) {
        const hit = resolved[0];
        navigate(
          `/reader/${hit.materialId}?page=${Math.max(1, hit.pageStart)}&chunkId=${encodeURIComponent(hit.chunkId)}`,
        );
      } else {
        setActionError(t("kp.sourcesMissing"));
      }
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setJumpingKpId(null);
    }
  };

  const report = prereqQuery.data;

  const statusBadgeClass = (status: string) => {
    if (status === "mastered" || status === "ready") {
      return "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300";
    }
    if (status === "needs_review") {
      return "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300";
    }
    return "bg-muted text-muted-foreground";
  };

  return (
    <Card data-testid="prereq-readiness-card">
      <CardHeader className="pb-3">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <CardTitle className="flex items-center gap-2 text-base">
              {t("preview.prereq.title")}
              {report && (
                <Badge
                  data-testid="prereq-overall-status"
                  className={statusBadgeClass(report.overallStatus)}
                >
                  {t(`preview.prereq.status.${report.overallStatus}`)}
                </Badge>
              )}
            </CardTitle>
            <CardDescription>{t("preview.prereq.desc")}</CardDescription>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={prereqQuery.isFetching}
              onClick={() => void prereqQuery.refetch()}
            >
              <RefreshCw className="size-3.5" />
              {t("preview.prereq.recheck")}
            </Button>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              data-testid="prereq-generate-report-btn"
              disabled={!hasReadyMaterials || remediatingKpId !== null}
              onClick={() => void handleRemediate()}
            >
              <Sparkles className="size-3.5" />
              {remediatingKpId === "__all__"
                ? t("preview.prereq.remediating")
                : t("preview.prereq.generateReport")}
            </Button>
          </div>
        </div>
      </CardHeader>

      <CardContent className="space-y-3">
        {actionError && (
          <div
            role="alert"
            className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
          >
            {actionError}
          </div>
        )}

        {prereqQuery.isLoading ? (
          <div className="py-4 text-sm text-muted-foreground">{t("common.loading")}</div>
        ) : prereqQuery.error ? (
          <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">
            {errorText(prereqQuery.error)}
          </div>
        ) : !report || report.items.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("preview.prereq.empty")}</p>
        ) : (
          <>
            <div className="flex flex-wrap gap-2 text-xs">
              <Badge className={statusBadgeClass("mastered")}>
                {t("preview.prereq.counts.mastered", { count: report.masteredCount })}
              </Badge>
              <Badge className={statusBadgeClass("needs_review")}>
                {t("preview.prereq.counts.needsReview", { count: report.needsReviewCount })}
              </Badge>
              <Badge className="bg-muted">
                {t("preview.prereq.counts.untested", { count: report.untestedCount })}
              </Badge>
            </div>

            <div className="space-y-2">
              {report.items.map((item) => {
                const Icon =
                  item.status === "mastered"
                    ? CheckCircle2
                    : item.status === "needs_review"
                      ? AlertCircle
                      : HelpCircle;
                return (
                  <div
                    key={item.kpId}
                    data-testid={`prereq-item-${item.kpId}`}
                    className="ks-glass-surface flex flex-wrap items-center justify-between gap-2 rounded-xl border p-3"
                  >
                    <div className="min-w-0 space-y-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <Icon className="size-4 shrink-0 text-muted-foreground" />
                        <span className="font-medium text-sm"><DocExcerpt text={item.kpTitle} /></span>
                        <Badge className={statusBadgeClass(item.status)}>
                          {t(`preview.prereq.itemStatus.${item.status}`)}
                        </Badge>
                        <span className="text-xs text-muted-foreground">
                          {item.pastAttempts > 0 && item.pastAccuracy !== null
                            ? t("preview.prereq.accuracy", {
                                pct: Math.round(item.pastAccuracy * 100),
                                count: item.pastAttempts,
                              })
                            : t("preview.prereq.noAttempts")}
                        </span>
                      </div>
                      {item.requiredByTitles.length > 0 && (
                        <p className="text-xs text-muted-foreground">
                          {t("preview.prereq.requiredBy", {
                            titles: item.requiredByTitles.join(" · "),
                          })}
                        </p>
                      )}
                    </div>

                    <div className="flex flex-wrap items-center gap-1.5">
                      {item.chunkIds.length > 0 && (
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          disabled={jumpingKpId === item.kpId}
                          onClick={() => void handleJumpSource(item)}
                        >
                          <ExternalLink className="size-3.5" />
                          {t("kp.openFirstSource")}
                        </Button>
                      )}
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        data-testid={`prereq-remediate-${item.kpId}`}
                        disabled={!hasReadyMaterials || remediatingKpId !== null}
                        onClick={() => void handleRemediate(item)}
                      >
                        <Sparkles className="size-3.5" />
                        {remediatingKpId === item.kpId
                          ? t("preview.prereq.remediating")
                          : t("preview.prereq.remediate")}
                      </Button>
                    </div>
                  </div>
                );
              })}
            </div>
          </>
        )}
      </CardContent>
    </Card>
  );
}
