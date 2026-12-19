import { useState } from "react";
import {
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Compass,
  Database,
  FlaskConical,
  Loader2,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Textarea } from "@/components/ui/form";
import type { EpistemicMode, EpistemicValidationReport } from "@/lib/researchWorkbenchIpc";
import { cn } from "@/lib/utils";
import {
  ALL_PROJECT_TABS,
  STAGE_TABS,
  type ProjectTab,
  type ResearchStageId,
  type ResearchStageMeta,
} from "./types";

export interface ResearchStepperLiveCounts {
  synthesisDocsCount?: number;
  reviewDocsCount?: number;
  awaitingTriageCount?: number;
  evidenceRowsCount?: number;
  frozenDatasetsCount?: number;
  manuscriptSectionsCount?: number;
}

interface ResearchStageStepperProps {
  stages: readonly ResearchStageMeta[];
  activeStage: ResearchStageId;
  activeTab: ProjectTab;
  epistemicMode: EpistemicMode;
  epistemicInspectorOpen: boolean;
  epistemicQuickText: string;
  lastEpistemicReport: EpistemicValidationReport | null;
  isValidatingEpistemic: boolean;
  liveCounts?: ResearchStepperLiveCounts;
  stageSecondaryMeta?: Partial<Record<ResearchStageId, string>>;
  onSelectStage: (stage: ResearchStageId) => void;
  onSelectTab: (tab: ProjectTab) => void;
  onSwitchEpistemicMode: (mode: EpistemicMode) => void;
  onToggleEpistemicInspector: () => void;
  onCloseEpistemicInspector: () => void;
  onEpistemicQuickTextChange: (text: string) => void;
  onValidateEpistemic: (text: string) => void;
  onLaunchStageAgent: (stage: ResearchStageId) => void;
}

function getTabLabelKey(tabKey: ProjectTab): string {
  const isWorkbenchTab =
    tabKey === "scout" ||
    tabKey === "datasets" ||
    tabKey === "results" ||
    tabKey === "experiments" ||
    tabKey === "manuscript";
  return isWorkbenchTab ? `researchWorkbench.tabs.${tabKey}` : `research.workspace.tabs.${tabKey}`;
}

export function ResearchStageStepper({
  stages,
  activeStage,
  activeTab,
  epistemicMode,
  epistemicInspectorOpen,
  epistemicQuickText,
  lastEpistemicReport,
  isValidatingEpistemic,
  liveCounts,
  stageSecondaryMeta,
  onSelectStage,
  onSelectTab,
  onSwitchEpistemicMode,
  onToggleEpistemicInspector,
  onCloseEpistemicInspector,
  onEpistemicQuickTextChange,
  onValidateEpistemic,
  onLaunchStageAgent,
}: ResearchStageStepperProps) {
  const { t } = useTranslation();
  const [secondaryTabsOpen, setSecondaryTabsOpen] = useState(false);

  const currentStageMeta = stages.find((s) => s.id === activeStage) ?? stages[0];
  const completedCount = stages.filter((s) => s.status === "completed").length;
  const progressPct = Math.round((completedCount / stages.length) * 100);

  const activeStageTabs = STAGE_TABS[activeStage];
  const secondaryTabs = ALL_PROJECT_TABS.filter((tabKey) => !activeStageTabs.includes(tabKey));

  const getTabSubBadge = (tabKey: ProjectTab): string | null => {
    if (!liveCounts) return null;
    switch (tabKey) {
      case "reading":
        return (liveCounts.evidenceRowsCount ?? 0) > 0
          ? t("researchFlow.stepper.evidenceRowsBadge", { count: liveCounts.evidenceRowsCount })
          : null;
      case "synthesis":
        return (liveCounts.synthesisDocsCount ?? 0) > 0
          ? t("researchFlow.stepper.synthesisDocsBadge", { count: liveCounts.synthesisDocsCount })
          : null;
      case "scout":
        return (liveCounts.awaitingTriageCount ?? 0) > 0
          ? t("researchFlow.stepper.awaitingTriageBadge", { count: liveCounts.awaitingTriageCount })
          : null;
      case "review":
        return (liveCounts.reviewDocsCount ?? 0) > 0
          ? t("researchFlow.stepper.reviewDocsBadge", { count: liveCounts.reviewDocsCount })
          : null;
      case "datasets":
        return (liveCounts.frozenDatasetsCount ?? 0) > 0
          ? t("researchFlow.stepper.frozenDatasetsBadge", { count: liveCounts.frozenDatasetsCount })
          : null;
      case "manuscript":
        return (liveCounts.manuscriptSectionsCount ?? 0) > 0
          ? t("researchFlow.stepper.manuscriptSectionsBadge", {
              count: liveCounts.manuscriptSectionsCount,
            })
          : null;
      default:
        return null;
    }
  };

  const renderTabButton = (tabKey: ProjectTab, isPrimary: boolean) => {
    const isSelected = activeTab === tabKey;
    const subBadge = getTabSubBadge(tabKey);
    return (
      <button
        key={tabKey}
        type="button"
        role="tab"
        aria-selected={isSelected}
        data-testid={`project-tab-${tabKey}`}
        onClick={() => onSelectTab(tabKey)}
        className={cn(
          "inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 font-medium transition-colors",
          isSelected
            ? "ks-glass-pill bg-primary/15 text-primary shadow-xs"
            : isPrimary
              ? "text-foreground/90 hover:bg-accent/50 hover:text-foreground"
              : "text-muted-foreground/80 hover:bg-accent/40 hover:text-foreground",
        )}
      >
        <span>{t(getTabLabelKey(tabKey))}</span>
        {subBadge && (
          <span
            data-testid={`project-tab-badge-${tabKey}`}
            className={cn(
              "rounded-full px-1.5 py-0.5 text-[10px] font-medium leading-none",
              tabKey === "scout"
                ? "bg-amber-500/15 text-amber-800 dark:text-amber-300"
                : isSelected
                  ? "bg-primary/20 text-primary"
                  : "bg-muted text-muted-foreground",
            )}
          >
            {subBadge}
          </span>
        )}
      </button>
    );
  };

  return (
    <div className="ks-glass-chrome space-y-3 rounded-2xl border border-[var(--ks-glass-border)] p-3.5">
      {/* Linear Progress Header */}
      <div
        data-testid="research-stepper-progress"
        className="flex flex-wrap items-center justify-between gap-2 text-[11px]"
      >
        <span className="font-medium text-muted-foreground">
          {t("research.stepper.progressLabel", {
            completed: completedCount,
            total: stages.length,
          })}
        </span>
        <div className="flex items-center gap-2">
          <div className="h-1.5 w-32 overflow-hidden rounded-full bg-muted/60">
            <div
              className="h-full rounded-full bg-emerald-500 transition-all duration-300"
              style={{ width: `${progressPct}%` }}
            />
          </div>
          <span className="font-mono text-[10px] text-muted-foreground">{progressPct}%</span>
        </div>
      </div>

      {/* 5-Stage Linear Stepper */}
      <nav
        aria-label={t("researchStages.navAriaLabel")}
        data-testid="research-stage-nav"
        className="grid gap-2 sm:grid-cols-2 lg:grid-cols-5"
      >
        {stages.map((meta) => {
          const isActiveStage = activeStage === meta.id;
          const isCompleted = meta.status === "completed";
          const isInProgress = meta.status === "in_progress";
          return (
            <button
              key={meta.id}
              type="button"
              data-testid={`research-stage-${meta.id}`}
              data-active={isActiveStage ? "true" : "false"}
              data-completed={isCompleted ? "true" : "false"}
              data-status={meta.status}
              aria-current={isActiveStage ? "step" : undefined}
              onClick={() => onSelectStage(meta.id)}
              className={cn(
                "flex flex-col items-start gap-1.5 rounded-xl border px-3 py-2.5 text-left transition-all",
                isActiveStage
                  ? "ks-glass-pill border-primary/45 bg-primary/12 text-foreground shadow-xs"
                  : isCompleted
                    ? "ks-glass-surface border-emerald-500/35 text-foreground/90 hover:border-emerald-500/55"
                    : "ks-glass-surface border-[var(--ks-glass-border)] text-muted-foreground hover:border-primary/30 hover:text-foreground",
              )}
            >
              <div className="flex w-full items-center justify-between gap-1.5">
                <span className="inline-flex min-w-0 items-center gap-1.5">
                  <span
                    className={cn(
                      "inline-flex size-5 shrink-0 items-center justify-center rounded-full text-[10px] font-semibold",
                      isCompleted
                        ? "bg-emerald-500/20 text-emerald-700 dark:text-emerald-300"
                        : isActiveStage
                          ? "bg-primary/20 text-primary"
                          : isInProgress
                            ? "bg-amber-500/15 text-amber-700 dark:text-amber-300"
                            : "bg-muted text-muted-foreground",
                    )}
                  >
                    {isCompleted ? <Check className="size-3" /> : meta.id}
                  </span>
                  <span className="truncate text-xs font-semibold text-foreground">
                    {meta.short}
                  </span>
                </span>
                <span
                  className={cn(
                    "shrink-0 rounded-full px-1.5 py-0.5 text-[9px] font-medium",
                    isCompleted
                      ? "bg-emerald-500/15 text-emerald-700 dark:text-emerald-300"
                      : isInProgress
                        ? "bg-amber-500/15 text-amber-700 dark:text-amber-300"
                        : "bg-muted/70 text-muted-foreground",
                  )}
                >
                  {isCompleted
                    ? t("research.stepper.completed")
                    : isInProgress
                      ? t("research.stepper.inProgress")
                      : t("research.stepper.notStarted")}
                </span>
              </div>
              <span className="text-[11px] opacity-85">{meta.kpi}</span>
              {stageSecondaryMeta?.[meta.id] && (
                <span
                  data-testid={`research-stage-secondary-${meta.id}`}
                  className="text-[10px] font-medium text-primary/90"
                >
                  {stageSecondaryMeta[meta.id]}
                </span>
              )}
            </button>
          );
        })}
      </nav>

      {/* Active Stage Action Bar + Dual-Track EpistemicMode Switcher & Inspector */}
      <div className="ks-glass-surface flex flex-wrap items-center justify-between gap-3 rounded-xl border border-[var(--ks-glass-border)] px-3.5 py-2.5 text-xs">
        <div className="min-w-0 space-y-0.5">
          <div className="flex flex-wrap items-center gap-2">
            <span className="font-semibold text-foreground">{currentStageMeta.short}</span>
            <Badge className="border-primary/30 bg-primary/10 text-[10px] text-primary">
              {currentStageMeta.kpi}
            </Badge>
          </div>
          <p className="text-[11px] text-muted-foreground">{currentStageMeta.desc}</p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {/* Dual-Track EpistemicMode Pill Switcher */}
          <div
            data-testid="epistemic-mode-switcher"
            data-mode={epistemicMode}
            title={
              epistemicMode === "exploration"
                ? t("epistemic.explorationDesc")
                : t("epistemic.groundedDesc")
            }
            className="ks-glass-surface inline-flex items-center rounded-xl border border-[var(--ks-glass-border)] p-0.5"
          >
            <button
              type="button"
              data-testid="epistemic-mode-exploration"
              aria-pressed={epistemicMode === "exploration"}
              onClick={() => onSwitchEpistemicMode("exploration")}
              className={cn(
                "inline-flex items-center gap-1 rounded-lg px-2.5 py-1 text-[11px] font-medium transition-colors",
                epistemicMode === "exploration"
                  ? "ks-glass-pill bg-amber-500/15 text-amber-800 dark:text-amber-300"
                  : "text-muted-foreground hover:text-foreground",
              )}
            >
              <Compass className="size-3" />
              <span>{t("epistemic.explorationShort")}</span>
            </button>
            <button
              type="button"
              data-testid="epistemic-mode-grounded"
              aria-pressed={epistemicMode === "grounded"}
              onClick={() => onSwitchEpistemicMode("grounded")}
              className={cn(
                "inline-flex items-center gap-1 rounded-lg px-2.5 py-1 text-[11px] font-medium transition-colors",
                epistemicMode === "grounded"
                  ? "ks-glass-pill bg-emerald-500/15 text-emerald-800 dark:text-emerald-300"
                  : "text-muted-foreground hover:text-foreground",
              )}
            >
              <ShieldCheck className="size-3" />
              <span>{t("epistemic.groundedShort")}</span>
            </button>
          </div>

          {/* Epistemic Guard Inspector Trigger + Popover */}
          <div className="relative">
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="epistemic-inspector-trigger"
              onClick={onToggleEpistemicInspector}
            >
              {lastEpistemicReport ? (
                lastEpistemicReport.passed ? (
                  <CheckCircle2 className="size-3.5 text-emerald-600 dark:text-emerald-400" />
                ) : (
                  <ShieldAlert className="size-3.5 text-rose-600 dark:text-rose-400" />
                )
              ) : (
                <ShieldCheck className="size-3.5 text-primary" />
              )}
              <span>
                {lastEpistemicReport
                  ? lastEpistemicReport.passed
                    ? t("epistemic.passedBadge")
                    : t("epistemic.blockedBadge", { errors: lastEpistemicReport.errorCount })
                  : t("epistemic.inspectorBtn")}
              </span>
            </Button>

            {epistemicInspectorOpen && (
              <div
                role="dialog"
                aria-label={t("epistemic.inspectorTitle")}
                data-testid="epistemic-inspector-popover"
                className="ks-glass-dense absolute right-0 top-full z-40 mt-2 w-96 max-w-[90vw] space-y-3 rounded-2xl border border-[var(--ks-glass-border)] p-4 text-xs shadow-xl"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="font-semibold text-foreground">
                    {t("epistemic.inspectorTitle")}
                  </span>
                  <button
                    type="button"
                    aria-label={t("common.close")}
                    onClick={onCloseEpistemicInspector}
                    className="rounded p-0.5 text-muted-foreground hover:bg-accent/60"
                  >
                    <X className="size-3.5" />
                  </button>
                </div>

                <p className="text-[11px] leading-relaxed text-muted-foreground">
                  {epistemicMode === "exploration"
                    ? t("epistemic.explorationDesc")
                    : t("epistemic.groundedDesc")}
                </p>

                <div className="space-y-2">
                  <Textarea
                    rows={3}
                    data-testid="epistemic-validate-input"
                    value={epistemicQuickText}
                    onChange={(e) => onEpistemicQuickTextChange(e.target.value)}
                    placeholder={t("epistemic.quickCheckPlaceholder")}
                    className="text-xs"
                  />
                  <div className="flex justify-end">
                    <Button
                      type="button"
                      size="sm"
                      data-testid="epistemic-validate-btn"
                      disabled={!epistemicQuickText.trim() || isValidatingEpistemic}
                      onClick={() => onValidateEpistemic(epistemicQuickText)}
                    >
                      {isValidatingEpistemic && <Loader2 className="size-3.5 animate-spin" />}
                      {isValidatingEpistemic
                        ? t("epistemic.validating")
                        : t("epistemic.validateBtn")}
                    </Button>
                  </div>
                </div>

                {lastEpistemicReport && (
                  <div
                    data-testid="epistemic-validation-report"
                    className="ks-glass-surface space-y-2 rounded-xl border border-[var(--ks-glass-border)] p-3"
                  >
                    <div className="flex flex-wrap items-center gap-1.5">
                      <Badge
                        className={
                          lastEpistemicReport.passed
                            ? "border-emerald-500/40 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300"
                            : "border-rose-500/40 bg-rose-500/12 text-rose-700 dark:text-rose-300"
                        }
                      >
                        {lastEpistemicReport.passed
                          ? t("epistemic.passedBadge")
                          : t("epistemic.blockedBadge", {
                              errors: lastEpistemicReport.errorCount,
                            })}
                      </Badge>
                      {lastEpistemicReport.warningCount > 0 && (
                        <Badge className="border-amber-500/40 bg-amber-500/12 text-amber-800 dark:text-amber-300">
                          {t("epistemic.warningsBadge", {
                            warnings: lastEpistemicReport.warningCount,
                          })}
                        </Badge>
                      )}
                    </div>

                    {lastEpistemicReport.violations.length === 0 ? (
                      <p className="text-[11px] text-emerald-700 dark:text-emerald-300">
                        {t("epistemic.noViolations")}
                      </p>
                    ) : (
                      <ul className="max-h-32 list-disc space-y-1 overflow-y-auto pl-4 text-[11px]">
                        {lastEpistemicReport.violations.map((v, idx) => (
                          <li key={`${v.code}-${idx}`} data-testid={`epistemic-violation-${v.code}`}>
                            <span className="mr-1 font-mono font-semibold">[{v.code}]</span>
                            <span>{v.message}</span>
                          </li>
                        ))}
                      </ul>
                    )}

                    {lastEpistemicReport.sanitizedText && (
                      <div className="space-y-1">
                        <div className="text-[10px] font-semibold uppercase tracking-wide text-muted-foreground">
                          {t("epistemic.sanitizedPreviewLabel")}
                        </div>
                        <pre className="ks-glass-field max-h-28 overflow-auto whitespace-pre-wrap rounded-lg p-2 font-mono text-[11px]">
                          {lastEpistemicReport.sanitizedText}
                        </pre>
                      </div>
                    )}
                  </div>
                )}
              </div>
            )}
          </div>

          {/* 1-Click Specialized Agent CTA */}
          <Button
            type="button"
            size="sm"
            data-testid="stage-launch-agent-btn"
            onClick={() => onLaunchStageAgent(activeStage)}
          >
            {activeStage === 3 ? (
              <Database className="size-3.5" />
            ) : activeStage === 4 ? (
              <FlaskConical className="size-3.5" />
            ) : (
              <Sparkles className="size-3.5" />
            )}
            {currentStageMeta.ctaLabel}
          </Button>
        </div>
      </div>

      {/* Focused Stage Sub-Views + Collapsible Secondary Tabs (All project-tab-* stay mounted in DOM!) */}
      <div
        role="tablist"
        aria-label={t("researchStages.subViewsLabel")}
        className="ks-glass-surface rounded-xl border border-[var(--ks-glass-border)] p-1.5 text-xs"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-1">
            <span className="px-1.5 text-[11px] font-medium text-muted-foreground">
              {t("research.stepper.activeStageTabs", { stage: activeStage })}:
            </span>
            {activeStageTabs.map((tabKey) => renderTabButton(tabKey, true))}
          </div>

          <button
            type="button"
            data-testid="research-stepper-toggle-secondary-tabs"
            aria-expanded={secondaryTabsOpen}
            onClick={() => setSecondaryTabsOpen((open) => !open)}
            className="inline-flex items-center gap-1 rounded-lg px-2 py-1 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent/40 hover:text-foreground"
          >
            <span>
              {secondaryTabsOpen
                ? t("research.stepper.allViewsHide")
                : t("research.stepper.allViewsShow", { count: secondaryTabs.length })}
            </span>
            {secondaryTabsOpen ? (
              <ChevronUp className="size-3.5" />
            ) : (
              <ChevronDown className="size-3.5" />
            )}
          </button>
        </div>

        <div
          data-testid="research-stepper-secondary-tabs"
          data-expanded={secondaryTabsOpen ? "true" : "false"}
          className={cn(
            "flex flex-wrap items-center gap-1 overflow-hidden transition-all duration-200",
            secondaryTabsOpen
              ? "mt-1.5 max-h-40 border-t border-[var(--ks-glass-border)] pt-1.5 opacity-100"
              : "pointer-events-none max-h-0 opacity-0",
          )}
        >
          <span className="px-1.5 text-[11px] font-medium text-muted-foreground">
            {t("research.stepper.otherStageViews")}:
          </span>
          {secondaryTabs.map((tabKey) => renderTabButton(tabKey, false))}
        </div>
      </div>
    </div>
  );
}
