import { useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  ChevronDown,
  Edit3,
  FlaskConical,
  Hash,
  Loader2,
  Plus,
  Save,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { ConfirmModal } from "@/components/ConfirmModal";
import { DocRenderer } from "@/components/DocRenderer";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { EmptyState } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import {
  WorkbenchDeepLinkScope,
  WorkbenchEpistemicBadge,
  WorkbenchNoticeBanner,
  asDisplayRecord,
  asDisplayStringList,
  formatJsonObjectInput,
  parseFlexibleStringList,
  parseJsonObjectOrThrow,
  useConsumeAutoRunToken,
  useWorkbenchDeepLink,
} from "@/features/research/workbenchShared";
import { useErrorText } from "@/lib/errors";
import {
  invalidateResearchExperimentMutation,
  invalidateResearchTaskOutput,
} from "@/lib/researchCacheSync";
import {
  researchWorkbenchApi,
  type EpistemicMode,
  type EpistemicValidationReport,
  type ExperimentAnalystRunResult,
  type ExperimentPlanStatus,
  type ResearchExperimentPlan,
  type ResultFact,
} from "@/lib/researchWorkbenchIpc";
import { cn } from "@/lib/utils";

const EXPERIMENT_STATUSES: readonly ExperimentPlanStatus[] = [
  "planned",
  "running",
  "analyzed",
  "verified",
] as const;

function planStatusBadgeClass(status: ExperimentPlanStatus): string {
  switch (status) {
    case "verified":
      return "border-emerald-500/45 bg-emerald-500/15 text-emerald-700 dark:text-emerald-300";
    case "analyzed":
      return "border-sky-500/45 bg-sky-500/15 text-sky-700 dark:text-sky-300";
    case "running":
      return "border-amber-500/45 bg-amber-500/15 text-amber-800 dark:text-amber-300";
    case "planned":
      return "bg-muted/75 text-muted-foreground";
  }
}

interface ExperimentFormDraft {
  id: string | null;
  title: string;
  hypothesisRef: string;
  status: ExperimentPlanStatus;
  baselinesText: string;
  ablationsText: string;
  metricsText: string;
  statsText: string;
  boundFactCodes: string[];
  interpretationMd: string;
  anomalyNotes: string;
}

export interface WorkbenchExperimentPanelProps {
  projectId: string;
  epistemicMode?: EpistemicMode;
  onEpistemicReport?: (report: EpistemicValidationReport) => void;
  autoRunToken?: number;
  onConsumeAutoRun?: () => void;
}

export function WorkbenchExperimentPanel(props: WorkbenchExperimentPanelProps) {
  return (
    <WorkbenchDeepLinkScope>
      <WorkbenchExperimentPanelInner {...props} />
    </WorkbenchDeepLinkScope>
  );
}

function WorkbenchExperimentPanelInner({
  projectId,
  epistemicMode = "grounded",
  onEpistemicReport,
  autoRunToken = 0,
  onConsumeAutoRun,
}: WorkbenchExperimentPanelProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const { searchParams, clearFocusParams } = useWorkbenchDeepLink();
  const focusedFactCode = searchParams.get("fact")?.trim().toUpperCase() || null;

  const [focus, setFocus] = useState("");
  const [actionError, setActionError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [lastRun, setLastRun] = useState<ExperimentAnalystRunResult | null>(null);
  const [draft, setDraft] = useState<ExperimentFormDraft | null>(null);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<ResearchExperimentPlan | null>(null);

  const plansQuery = useQuery({
    queryKey: ["researchExperimentPlans", projectId],
    queryFn: async () => (await researchWorkbenchApi.experimentPlansList(projectId)) ?? [],
  });

  const factsQuery = useQuery({
    queryKey: ["researchResultFacts", projectId],
    queryFn: async () => (await researchWorkbenchApi.resultFactsList(projectId)) ?? [],
  });

  const plans = useMemo(() => plansQuery.data ?? [], [plansQuery.data]);
  const facts = useMemo(() => factsQuery.data ?? [], [factsQuery.data]);
  const factByCode = useMemo(() => {
    const map = new Map<string, ResultFact>();
    for (const f of facts) {
      map.set(f.factCode.toUpperCase(), f);
    }
    return map;
  }, [facts]);

  const runAnalystMutation = useMutation({
    mutationFn: () =>
      researchWorkbenchApi.runExperimentAnalyst(
        {
          projectId,
          focus: focus.trim() || null,
          taskGoal: focus.trim() || null,
          epistemicMode,
          outLang: i18n.language,
        },
        (ev) => applyTaskEventToCache(qc, ev),
      ),
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async (res) => {
      setLastRun(res);
      const report = res.epistemicReport ?? res.outcome?.epistemicReport ?? null;
      if (report) {
        onEpistemicReport?.(report);
      }
      setNotice(
        t("researchExperiment.analystDoneNotice", {
          count: res.plans?.length ?? plans.length,
        }),
      );
      await invalidateResearchTaskOutput(qc, {
        skillId: "experiment-analyst",
        status: "completed",
        scopeKind: "research_project",
        scopeId: projectId,
      });
    },
    onError: (err) => setActionError(errorText(err)),
  });

  useConsumeAutoRunToken(
    autoRunToken,
    onConsumeAutoRun,
    !runAnalystMutation.isPending,
    () => runAnalystMutation.mutate(),
  );

  const upsertMutation = useMutation({
    mutationFn: async (formDraft: ExperimentFormDraft) => {
      const baselinesArr = parseFlexibleStringList(formDraft.baselinesText);
      const ablationsArr = parseFlexibleStringList(formDraft.ablationsText);
      const metricsArr = parseFlexibleStringList(formDraft.metricsText);
      const statsObj = parseJsonObjectOrThrow(
        formDraft.statsText,
        t("researchExperiment.invalidStatsJsonError"),
      );
      return researchWorkbenchApi.experimentPlanUpsert({
        id: formDraft.id,
        projectId,
        title: formDraft.title.trim(),
        hypothesisRef: formDraft.hypothesisRef.trim() || null,
        status: formDraft.status,
        baselines: baselinesArr,
        baselinesJson: JSON.stringify(baselinesArr),
        ablations: ablationsArr,
        ablationsJson: JSON.stringify(ablationsArr),
        metrics: metricsArr,
        metricsJson: JSON.stringify(metricsArr),
        statisticalTests: statsObj,
        statisticalTestsJson: JSON.stringify(statsObj),
        boundFactCodes: formDraft.boundFactCodes,
        boundFactCodesJson: JSON.stringify(formDraft.boundFactCodes),
        interpretationMd: formDraft.interpretationMd,
        anomalyNotes: formDraft.anomalyNotes.trim() || null,
      });
    },
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async (saved) => {
      setDraft(null);
      setNotice(t("researchExperiment.savedNotice", { title: saved.title }));
      await invalidateResearchExperimentMutation(qc, projectId);
    },
    onError: (err) =>
      setActionError(err instanceof Error && !("code" in err) ? err.message : errorText(err)),
  });

  const deleteMutation = useMutation({
    mutationFn: (id: string) => researchWorkbenchApi.experimentPlanDelete(projectId, id),
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async () => {
      setDeleteTarget(null);
      setNotice(t("researchExperiment.deletedNotice"));
      await invalidateResearchExperimentMutation(qc, projectId);
    },
    onError: (err) => {
      setDeleteTarget(null);
      setActionError(errorText(err));
    },
  });

  const openCreateDraft = () => {
    setActionError(null);
    setNotice(null);
    setAdvancedOpen(false);
    const matchedFocusFact = focusedFactCode ? factByCode.get(focusedFactCode) : undefined;
    setDraft({
      id: null,
      title: "",
      hypothesisRef: "",
      status: "planned",
      baselinesText: "",
      ablationsText: "",
      metricsText: "",
      statsText: "",
      boundFactCodes: matchedFocusFact ? [matchedFocusFact.factCode] : [],
      interpretationMd: matchedFocusFact ? `{{fact:${matchedFocusFact.factCode}}}` : "",
      anomalyNotes: "",
    });
  };

  const openEditDraft = (plan: ResearchExperimentPlan) => {
    setActionError(null);
    setNotice(null);
    const statsText = formatJsonObjectInput(plan.statisticalTests, plan.statisticalTestsJson);
    setAdvancedOpen(Boolean(statsText || plan.anomalyNotes));
    setDraft({
      id: plan.id,
      title: plan.title,
      hypothesisRef: plan.hypothesisRef ?? "",
      status: plan.status,
      baselinesText: asDisplayStringList(plan.baselines, plan.baselinesJson).join("\n"),
      ablationsText: asDisplayStringList(plan.ablations, plan.ablationsJson).join("\n"),
      metricsText: asDisplayStringList(plan.metrics, plan.metricsJson).join("\n"),
      statsText,
      boundFactCodes: asDisplayStringList(plan.boundFactCodes, plan.boundFactCodesJson),
      interpretationMd: plan.interpretationMd ?? "",
      anomalyNotes: plan.anomalyNotes ?? "",
    });
  };

  const toggleBoundFact = (factCode: string) => {
    setDraft((prev) => {
      if (!prev) return prev;
      const exists = prev.boundFactCodes.includes(factCode);
      const nextCodes = exists
        ? prev.boundFactCodes.filter((c) => c !== factCode)
        : [...prev.boundFactCodes, factCode];
      const token = `{{fact:${factCode}}}`;
      const nextInterp =
        !exists && !prev.interpretationMd.includes(token)
          ? prev.interpretationMd
            ? `${prev.interpretationMd} ${token}`
            : token
          : prev.interpretationMd;
      return {
        ...prev,
        boundFactCodes: nextCodes,
        interpretationMd: nextInterp,
      };
    });
  };

  const renderStatusLabel = (status: ExperimentPlanStatus) => {
    switch (status) {
      case "planned":
        return t("researchExperiment.statuses.planned");
      case "running":
        return t("researchExperiment.statuses.running");
      case "analyzed":
        return t("researchExperiment.statuses.analyzed");
      case "verified":
        return t("researchExperiment.statuses.verified");
    }
  };

  const activeEpistemicReport =
    lastRun?.epistemicReport ?? lastRun?.outcome?.epistemicReport ?? null;

  return (
    <div className="space-y-4" data-testid="workbench-experiment-panel">
      <WorkbenchNoticeBanner
        error={actionError}
        notice={notice}
        errorTestId="experiment-error-banner"
        noticeTestId="experiment-notice-banner"
        showNoticeIcon
        rounded="xl"
      />

      {focusedFactCode && (
        <div
          role="status"
          data-testid="experiment-focused-fact-banner"
          className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-primary/40 bg-primary/10 px-3 py-2 text-xs text-primary"
        >
          <span className="flex items-center gap-1.5 font-medium">
            <Hash className="size-3.5 shrink-0" />
            {t("researchFlow.handoffs.focusedFactBanner", { code: focusedFactCode })}
          </span>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            data-testid="experiment-clear-fact-focus-btn"
            className="h-6 px-2 text-xs"
            onClick={() => clearFocusParams(["fact"])}
          >
            <X className="size-3" />
            {t("researchFlow.handoffs.clearFocus")}
          </Button>
        </div>
      )}

      {/* Stage 4 Specialized Agent Runner: Experiment Analyst */}
      <Card data-testid="experiment-analyst-card">
        <CardHeader className="pb-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <CardTitle className="flex items-center gap-2 text-base">
                <Sparkles className="size-4 text-primary" />
                {t("researchExperiment.analystCardTitle")}
              </CardTitle>
              <CardDescription className="mt-0.5 text-xs">
                {t("researchExperiment.analystCardDesc")}
              </CardDescription>
            </div>
            <WorkbenchEpistemicBadge
              report={activeEpistemicReport}
              testId="experiment-epistemic-badge"
            />
          </div>
        </CardHeader>
        <CardContent className="space-y-3 text-xs">
          <div className="flex flex-col gap-2 sm:flex-row">
            <Input
              data-testid="experiment-analyst-focus-input"
              value={focus}
              onChange={(e) => setFocus(e.target.value)}
              placeholder={t("researchExperiment.focusPlaceholder")}
              className="flex-1 text-xs"
            />
            <Button
              type="button"
              size="sm"
              data-testid="run-experiment-analyst-btn"
              disabled={runAnalystMutation.isPending}
              onClick={() => runAnalystMutation.mutate()}
            >
              {runAnalystMutation.isPending ? (
                <Loader2 className="size-3.5 animate-spin" />
              ) : (
                <FlaskConical className="size-3.5" />
              )}
              {runAnalystMutation.isPending
                ? t("researchExperiment.runningAnalyst")
                : t("researchExperiment.runAnalystBtn")}
            </Button>
          </div>

          {lastRun?.outcome?.finalText && (
            <div
              data-testid="experiment-analyst-report"
              className="ks-glass-surface space-y-1.5 rounded-xl border border-[var(--ks-glass-border)] p-3.5"
            >
              <div className="text-xs font-semibold text-foreground">
                {t("researchExperiment.analystSummaryTitle")}
              </div>
              <DocRenderer
                content={
                  activeEpistemicReport?.sanitizedText?.trim() || lastRun.outcome.finalText
                }
                autoResolveCitations={false}
              />
            </div>
          )}
        </CardContent>
      </Card>

      {/* Experiment Matrix & Attribution Ledger */}
      <Card data-testid="experiment-plans-ledger">
        <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3 pb-3">
          <div>
            <CardTitle className="flex items-center gap-2 text-base">
              <FlaskConical className="size-4 text-primary" />
              {t("researchExperiment.title")}
            </CardTitle>
            <CardDescription className="mt-0.5 text-xs">
              {t("researchExperiment.desc")}
            </CardDescription>
          </div>
          <Button
            type="button"
            size="sm"
            data-testid="experiment-new-plan-btn"
            onClick={openCreateDraft}
          >
            <Plus className="size-3.5" />
            {t("researchExperiment.newPlanBtn")}
          </Button>
        </CardHeader>

        <CardContent className="space-y-4 text-xs">
          {draft && (
            <div
              data-testid="experiment-plan-form"
              className="ks-glass-surface space-y-3 rounded-2xl border border-[var(--ks-glass-border)] p-4"
            >
              <div className="flex items-center justify-between">
                <span className="text-sm font-semibold text-foreground">
                  {draft.id
                    ? t("researchExperiment.formEditTitle")
                    : t("researchExperiment.formCreateTitle")}
                </span>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => setDraft(null)}
                >
                  {t("common.cancel")}
                </Button>
              </div>

              <div className="grid gap-3 md:grid-cols-[2fr_1.5fr_1fr]">
                <div className="space-y-1">
                  <Label className="text-xs">{t("researchExperiment.titleLabel")}</Label>
                  <Input
                    data-testid="experiment-title-input"
                    value={draft.title}
                    onChange={(e) =>
                      setDraft((prev) => (prev ? { ...prev, title: e.target.value } : prev))
                    }
                    placeholder={t("researchExperiment.titlePlaceholder")}
                    className="h-8 text-xs"
                  />
                </div>
                <div className="space-y-1">
                  <Label className="text-xs">{t("researchExperiment.hypothesisRefLabel")}</Label>
                  <Input
                    data-testid="experiment-hypothesis-input"
                    value={draft.hypothesisRef}
                    onChange={(e) =>
                      setDraft((prev) =>
                        prev ? { ...prev, hypothesisRef: e.target.value } : prev,
                      )
                    }
                    placeholder={t("researchExperiment.hypothesisRefPlaceholder")}
                    className="h-8 text-xs"
                  />
                </div>
                <div className="space-y-1">
                  <Label className="text-xs">{t("researchExperiment.statusLabel")}</Label>
                  <Select
                    data-testid="experiment-status-select"
                    value={draft.status}
                    onChange={(e) =>
                      setDraft((prev) =>
                        prev ? { ...prev, status: e.target.value as ExperimentPlanStatus } : prev,
                      )
                    }
                    className="h-8 text-xs"
                  >
                    {EXPERIMENT_STATUSES.map((st) => (
                      <option key={st} value={st}>
                        {renderStatusLabel(st)}
                      </option>
                    ))}
                  </Select>
                </div>
              </div>

              <div className="grid gap-3 md:grid-cols-3">
                <div className="space-y-1">
                  <Label className="text-xs">{t("researchExperiment.baselinesLabel")}</Label>
                  <Textarea
                    rows={3}
                    data-testid="experiment-baselines-input"
                    value={draft.baselinesText}
                    onChange={(e) =>
                      setDraft((prev) =>
                        prev ? { ...prev, baselinesText: e.target.value } : prev,
                      )
                    }
                    placeholder={t("researchExperiment.baselinesPlaceholder")}
                    className="text-xs"
                  />
                </div>
                <div className="space-y-1">
                  <Label className="text-xs">{t("researchExperiment.ablationsLabel")}</Label>
                  <Textarea
                    rows={3}
                    data-testid="experiment-ablations-input"
                    value={draft.ablationsText}
                    onChange={(e) =>
                      setDraft((prev) =>
                        prev ? { ...prev, ablationsText: e.target.value } : prev,
                      )
                    }
                    placeholder={t("researchExperiment.ablationsPlaceholder")}
                    className="text-xs"
                  />
                </div>
                <div className="space-y-1">
                  <Label className="text-xs">{t("researchExperiment.metricsLabel")}</Label>
                  <Textarea
                    rows={3}
                    data-testid="experiment-metrics-input"
                    value={draft.metricsText}
                    onChange={(e) =>
                      setDraft((prev) =>
                        prev ? { ...prev, metricsText: e.target.value } : prev,
                      )
                    }
                    placeholder={t("researchExperiment.metricsPlaceholder")}
                    className="text-xs"
                  />
                </div>
              </div>

              {/* Bound Result Facts Selector */}
              <div className="space-y-1.5" data-testid="experiment-bound-facts-selector">
                <Label className="text-xs">{t("researchExperiment.boundFactsLabel")}</Label>
                {facts.length === 0 ? (
                  <p className="text-[11px] text-muted-foreground">
                    {t("researchExperiment.noFactsHint")}
                  </p>
                ) : (
                  <div className="flex flex-wrap gap-1.5">
                    {facts.map((fact) => {
                      const selected = draft.boundFactCodes.includes(fact.factCode);
                      return (
                        <button
                          key={fact.id}
                          type="button"
                          data-testid={`experiment-fact-chip-${fact.factCode}`}
                          aria-pressed={selected}
                          onClick={() => toggleBoundFact(fact.factCode)}
                          className={cn(
                            "inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 font-mono text-[11px] transition-colors",
                            selected
                              ? "ks-glass-pill border-emerald-500/50 bg-emerald-500/15 text-emerald-800 dark:text-emerald-200"
                              : "ks-glass-surface border-[var(--ks-glass-border)] text-muted-foreground hover:text-foreground",
                          )}
                        >
                          <Hash className="size-3" />
                          <span>{fact.factCode}</span>
                          <span className="font-sans text-[10px] opacity-85">
                            {fact.metric}: {fact.value}
                            {fact.unit ? (fact.unit === "%" ? "%" : ` ${fact.unit}`) : ""}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>

              <div className="space-y-1">
                <Label className="text-xs">{t("researchExperiment.interpretationLabel")}</Label>
                <Textarea
                  rows={3}
                  data-testid="experiment-interpretation-input"
                  value={draft.interpretationMd}
                  onChange={(e) =>
                    setDraft((prev) =>
                      prev ? { ...prev, interpretationMd: e.target.value } : prev,
                    )
                  }
                  placeholder={t("researchExperiment.interpretationPlaceholder")}
                  className="text-xs"
                />
              </div>

              <details
                open={advancedOpen}
                className="ks-glass-surface rounded-xl border border-[var(--ks-glass-border)] p-3"
              >
                <summary
                  data-testid="experiment-advanced-toggle"
                  onClick={(e) => {
                    e.preventDefault();
                    setAdvancedOpen((prev) => !prev);
                  }}
                  className="flex cursor-pointer list-none items-center justify-between font-medium text-foreground"
                >
                  <span>{t("common.advancedOptions")}</span>
                  <ChevronDown className="size-3.5 text-muted-foreground" />
                </summary>
                <div className="mt-3 grid gap-3 md:grid-cols-2">
                  <div className="space-y-1">
                    <Label className="text-xs">{t("researchExperiment.statsLabel")}</Label>
                    <Textarea
                      rows={3}
                      data-testid="experiment-stats-input"
                      value={draft.statsText}
                      onChange={(e) =>
                        setDraft((prev) => (prev ? { ...prev, statsText: e.target.value } : prev))
                      }
                      placeholder={t("researchExperiment.statsPlaceholder")}
                      className="font-mono text-xs"
                    />
                  </div>
                  <div className="space-y-1">
                    <Label className="text-xs">{t("researchExperiment.anomalyNotesLabel")}</Label>
                    <Textarea
                      rows={3}
                      data-testid="experiment-anomaly-input"
                      value={draft.anomalyNotes}
                      onChange={(e) =>
                        setDraft((prev) =>
                          prev ? { ...prev, anomalyNotes: e.target.value } : prev,
                        )
                      }
                      placeholder={t("researchExperiment.anomalyNotesPlaceholder")}
                      className="text-xs"
                    />
                  </div>
                </div>
              </details>

              <div className="flex justify-end gap-2">
                <Button
                  type="button"
                  size="sm"
                  data-testid="experiment-save-btn"
                  disabled={!draft.title.trim() || upsertMutation.isPending}
                  onClick={() => upsertMutation.mutate(draft)}
                >
                  {upsertMutation.isPending ? (
                    <Loader2 className="size-3.5 animate-spin" />
                  ) : (
                    <Save className="size-3.5" />
                  )}
                  {t("common.save")}
                </Button>
              </div>
            </div>
          )}

          {/* Experiment Plans List */}
          {plans.length === 0 ? (
            <EmptyState
              icon={FlaskConical}
              title={t("researchExperiment.emptyTitle")}
              description={t("researchExperiment.emptyDesc")}
            />
          ) : (
            <div className="space-y-3" data-testid="experiment-plans-list">
              {plans.map((plan) => {
                const baselines = asDisplayStringList(plan.baselines, plan.baselinesJson);
                const ablations = asDisplayStringList(plan.ablations, plan.ablationsJson);
                const metrics = asDisplayStringList(plan.metrics, plan.metricsJson);
                const boundCodes = asDisplayStringList(
                  plan.boundFactCodes,
                  plan.boundFactCodesJson,
                );
                const statsObj = asDisplayRecord(
                  plan.statisticalTests,
                  plan.statisticalTestsJson,
                );
                const bindsFocusedFact =
                  Boolean(focusedFactCode) &&
                  boundCodes.some((c) => c.toUpperCase() === focusedFactCode);

                return (
                  <div
                    key={plan.id}
                    data-testid={`experiment-plan-card-${plan.id}`}
                    data-focused-fact={bindsFocusedFact ? "true" : undefined}
                    className={cn(
                      "ks-glass-surface space-y-3 rounded-2xl border border-[var(--ks-glass-border)] p-4",
                      bindsFocusedFact && "border-primary/60 ring-1 ring-primary/40",
                    )}
                  >
                    <div className="flex flex-wrap items-start justify-between gap-2">
                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-sm font-semibold text-foreground">
                            {plan.title}
                          </span>
                          <Badge
                            data-testid={`experiment-status-badge-${plan.id}`}
                            className={cn("text-[10px]", planStatusBadgeClass(plan.status))}
                          >
                            {renderStatusLabel(plan.status)}
                          </Badge>
                          {plan.hypothesisRef && (
                            <Badge className="border-primary/35 bg-primary/10 text-[10px] text-primary">
                              {plan.hypothesisRef}
                            </Badge>
                          )}
                          <Badge className="bg-muted/75 text-[10px] text-muted-foreground">
                            {t("researchExperiment.baselinesBadge", { count: baselines.length })}
                          </Badge>
                          <Badge className="bg-muted/75 text-[10px] text-muted-foreground">
                            {t("researchExperiment.ablationsBadge", { count: ablations.length })}
                          </Badge>
                          <Badge className="bg-muted/75 text-[10px] text-muted-foreground">
                            {t("researchExperiment.boundFactsBadge", { count: boundCodes.length })}
                          </Badge>
                        </div>
                      </div>

                      <div className="flex items-center gap-1">
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon"
                          aria-label={t("common.edit")}
                          data-testid={`experiment-edit-btn-${plan.id}`}
                          onClick={() => openEditDraft(plan)}
                        >
                          <Edit3 className="size-3.5" />
                        </Button>
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon"
                          aria-label={t("common.delete")}
                          data-testid={`experiment-delete-btn-${plan.id}`}
                          onClick={() => setDeleteTarget(plan)}
                        >
                          <Trash2 className="size-3.5 text-destructive" />
                        </Button>
                      </div>
                    </div>

                    {boundCodes.length > 0 && (
                      <div className="flex flex-wrap gap-1.5">
                        {boundCodes.map((code) => {
                          const resolved = factByCode.get(code.toUpperCase());
                          const isObserved = resolved?.status === "observed";
                          return (
                            <Badge
                              key={code}
                              data-testid={`experiment-bound-badge-${plan.id}-${code}`}
                              className={cn(
                                "font-mono text-[10px]",
                                isObserved
                                  ? "border-emerald-500/40 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300"
                                  : "border-amber-500/40 bg-amber-500/12 text-amber-800 dark:text-amber-300",
                              )}
                            >
                              {`{{fact:${code}}}`}
                              {resolved ? ` = ${resolved.value}${resolved.unit === "%" ? "%" : resolved.unit ? ` ${resolved.unit}` : ""}` : ""}
                            </Badge>
                          );
                        })}
                      </div>
                    )}

                    {plan.interpretationMd?.trim() && (
                      <div className="rounded-xl border border-border/60 p-3">
                        <DocRenderer content={plan.interpretationMd} autoResolveCitations={false} />
                      </div>
                    )}

                    {plan.anomalyNotes && (
                      <div className="flex items-start gap-2 rounded-xl border border-amber-500/35 bg-amber-500/10 px-3 py-2 text-[11px] text-amber-900 dark:text-amber-200">
                        <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                        <div>
                          <span className="mr-1 font-semibold">
                            {t("researchExperiment.anomalyNotesLabel")}:
                          </span>
                          <span>{plan.anomalyNotes}</span>
                        </div>
                      </div>
                    )}

                    {(baselines.length > 0 ||
                      ablations.length > 0 ||
                      metrics.length > 0 ||
                      Object.keys(statsObj).length > 0) && (
                      <details className="rounded-xl border border-border/60 px-3 py-2">
                        <summary
                          data-testid={`experiment-details-toggle-${plan.id}`}
                          className="flex cursor-pointer list-none items-center justify-between text-[11px] font-medium text-muted-foreground hover:text-foreground"
                        >
                          <span>
                            {t("researchExperiment.baselinesLabel")} ·{" "}
                            {t("researchExperiment.ablationsLabel")} ·{" "}
                            {t("researchExperiment.statsLabel")}
                          </span>
                          <ChevronDown className="size-3.5" />
                        </summary>
                        <div className="mt-2.5 grid gap-3 md:grid-cols-3">
                          {baselines.length > 0 && (
                            <div>
                              <div className="font-semibold text-foreground">
                                {t("researchExperiment.baselinesLabel")}
                              </div>
                              <ul className="mt-1 list-disc space-y-0.5 pl-4 text-muted-foreground">
                                {baselines.map((b, idx) => (
                                  <li key={idx}>{b}</li>
                                ))}
                              </ul>
                            </div>
                          )}
                          {ablations.length > 0 && (
                            <div>
                              <div className="font-semibold text-foreground">
                                {t("researchExperiment.ablationsLabel")}
                              </div>
                              <ul className="mt-1 list-disc space-y-0.5 pl-4 text-muted-foreground">
                                {ablations.map((a, idx) => (
                                  <li key={idx}>{a}</li>
                                ))}
                              </ul>
                            </div>
                          )}
                          {metrics.length > 0 && (
                            <div>
                              <div className="font-semibold text-foreground">
                                {t("researchExperiment.metricsLabel")}
                              </div>
                              <ul className="mt-1 list-disc space-y-0.5 pl-4 text-muted-foreground">
                                {metrics.map((m, idx) => (
                                  <li key={idx}>{m}</li>
                                ))}
                              </ul>
                            </div>
                          )}
                          {Object.keys(statsObj).length > 0 && (
                            <pre className="ks-glass-field overflow-x-auto rounded-lg border border-border/60 p-2 font-mono text-[11px] md:col-span-3">
                              {JSON.stringify(statsObj, null, 2)}
                            </pre>
                          )}
                        </div>
                      </details>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </CardContent>
      </Card>

      <ConfirmModal
        isOpen={Boolean(deleteTarget)}
        title={t("researchExperiment.deleteConfirmTitle")}
        description={t("researchExperiment.deleteConfirmDesc", {
          title: deleteTarget?.title ?? "",
        })}
        isPending={deleteMutation.isPending}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={() => {
          if (deleteTarget) {
            deleteMutation.mutate(deleteTarget.id);
          }
        }}
      />
    </div>
  );
}
