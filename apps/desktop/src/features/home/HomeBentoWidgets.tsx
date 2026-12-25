import { useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Activity,
  CheckCircle2,
  Cpu,
  Flame,
  FolderSync,
  Layers,
  LayoutGrid,
  ListChecks,
  Pause,
  Play,
  RotateCcw,
  Rows3,
  Scissors,
  SlidersHorizontal,
  Timer,
  Workflow,
  X,
} from "lucide-react";
import { useNavigate } from "react-router";
import { useTranslation } from "react-i18next";
import {
  BENTO_WIDGET_IDS,
  dismissPendingFocusCompletion,
  resetBentoWidgets,
  resetPomodoro,
  selectPomodoroPreset,
  setWidgetStyle,
  startPausePomodoro,
  toggleBentoWidget,
  useFocusTelemetry,
  usePomodoroCountdown,
  useUiStyleStore,
  type BentoWidgetId,
  type PomodoroPresetMinutes,
} from "@/stores/uiStyleStore";
import { useErrorText } from "@/lib/errors";
import { api, type PlanDailyTaskView } from "@/lib/ipc";
import { cn } from "@/lib/utils";

export interface HomeBentoWidgetsProps {
  completedTodayCount: number;
  totalTodayCount: number;
  dueReviewCardsCount?: number;
  primaryReviewHref?: string;
  primaryArtifactsHref?: string;
  coursesCount: number;
  materialsCount: number;
  plansCount: number;
  artifactsCount: number;
  todayTokens: number;
  totalRequests: number;
  providerSummaryLabel: string;
  activeTaskCount: number;
  onOpenQuickClip: () => void;
  onOpenObsidianSync: () => void;
  onOpenTaskDrawer: () => void;
}

const POMODORO_PRESETS: readonly PomodoroPresetMinutes[] = [25, 45, 15] as const;

function formatCompactTokensLocal(tokens: number): string {
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(2)}M`;
  if (tokens >= 1_000) return `${(tokens / 1_000).toFixed(1)}K`;
  return String(tokens);
}

export function HomeBentoWidgets({
  completedTodayCount,
  totalTodayCount,
  dueReviewCardsCount = 0,
  primaryReviewHref = "/review-studio",
  primaryArtifactsHref = "/review-studio",
  coursesCount,
  materialsCount,
  plansCount,
  artifactsCount,
  todayTokens,
  totalRequests,
  providerSummaryLabel,
  activeTaskCount,
  onOpenQuickClip,
  onOpenObsidianSync,
  onOpenTaskDrawer,
}: HomeBentoWidgetsProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const { widgetStyle, enabledWidgets } = useUiStyleStore();
  const {
    pomodoro,
    formattedClock,
    todayCompletedSessions,
    todayYmd,
  } = usePomodoroCountdown();
  const {
    todayFocusMinutes,
    focusStreakDays,
    pendingCompletionMinutes,
  } = useFocusTelemetry(todayYmd);

  const [customizeOpen, setCustomizeOpen] = useState(false);
  const [checkoffFeedback, setCheckoffFeedback] = useState<string | null>(null);
  const [checkoffError, setCheckoffError] = useState<string | null>(null);
  const customizeContainerRef = useRef<HTMLDivElement | null>(null);

  // Passively observe HomePage's todayTasks cache without issuing duplicate IPC fetches.
  const observedTodayTasksQuery = useQuery<PlanDailyTaskView[]>({
    queryKey: ["todayTasks", todayYmd],
    queryFn: async () => (await api.homeTodayTasks(todayYmd)) ?? [],
    enabled: false,
  });

  const checkOffTaskMutation = useMutation({
    mutationFn: (task: PlanDailyTaskView) =>
      api.planDailyTaskUpdateStatus(task.id, true),
    onMutate: () => {
      setCheckoffError(null);
    },
    onSuccess: async (_updated, task) => {
      dismissPendingFocusCompletion();
      setCheckoffFeedback(
        t("home.bento.focusStreakCheckedOffToast", {
          title: task.title,
          defaultValue: "已记录专注并勾选「{{title}}」",
        }),
      );
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["todayTasks"] }),
        qc.invalidateQueries({ queryKey: ["planSchedule"] }),
      ]);
    },
    onError: (err) => {
      setCheckoffError(errorText(err));
    },
  });

  const findNextIncompleteTodayTask = (): PlanDailyTaskView | null => {
    const observedFound = observedTodayTasksQuery.data?.find((task) => !task.completed);
    if (observedFound) return observedFound;
    const queries = qc.getQueriesData<PlanDailyTaskView[]>({ queryKey: ["todayTasks"] });
    for (const [, list] of queries) {
      const candidate = list?.find((task) => !task.completed);
      if (candidate) return candidate;
    }
    return null;
  };

  const nextIncompleteTask =
    pendingCompletionMinutes !== null ? findNextIncompleteTodayTask() : null;

  const handleLogAndCheckOffTodayTask = () => {
    setCheckoffError(null);
    const pendingTask = findNextIncompleteTodayTask();
    if (pendingTask) {
      checkOffTaskMutation.mutate(pendingTask);
      return;
    }
    dismissPendingFocusCompletion();
    setCheckoffFeedback(
      t("home.bento.focusStreakLoggedOnly", {
        defaultValue: "本次专注已记录，继续保持！",
      }),
    );
    if (typeof document !== "undefined") {
      const card = document.querySelector('[data-testid="home-today-tasks-card"]');
      if (card && typeof card.scrollIntoView === "function") {
        card.scrollIntoView({ behavior: "smooth", block: "nearest" });
      }
    }
  };

  useEffect(() => {
    if (!customizeOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (
        customizeContainerRef.current &&
        e.target instanceof Node &&
        !customizeContainerRef.current.contains(e.target)
      ) {
        setCustomizeOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setCustomizeOpen(false);
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [customizeOpen]);

  const progressPct =
    totalTodayCount > 0
      ? Math.min(100, Math.round((completedTodayCount / totalTodayCount) * 100))
      : 0;
  const ringRadius = 19;
  const ringCircumference = 2 * Math.PI * ringRadius;
  const ringDashoffset = ringCircumference * (1 - progressPct / 100);

  const totalAssets = coursesCount + materialsCount + plansCount + artifactsCount;
  const pctFor = (n: number) => (totalAssets > 0 ? (n / totalAssets) * 100 : 0);

  const getWidgetLabel = (id: BentoWidgetId): string => {
    switch (id) {
      case "todayPulse":
        return t("home.bento.todayPulseTitle", { defaultValue: "今日学习脉搏" });
      case "pomodoro":
        return t("home.bento.pomodoroTitle", { defaultValue: "专注番茄钟" });
      case "libraryTelemetry":
        return t("home.bento.libraryTitle", { defaultValue: "知识资产构成" });
      case "modelQuota":
        return t("home.bento.quotaTitle", { defaultValue: "AI 网关与用量" });
      case "activePipeline":
        return t("home.bento.pipelineTitle", { defaultValue: "采集与任务流水线" });
    }
  };

  const anyWidgetEnabled = BENTO_WIDGET_IDS.some((id) => enabledWidgets[id]);

  return (
    <section className="@container/widgets min-w-0 space-y-3">
      {/* p5 Segmented Capsule Toolbar */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div
          role="group"
          className="ks-glass-chrome inline-flex items-center gap-1 rounded-full border p-1 text-xs"
        >
          <button
            type="button"
            data-testid="home-style-bento"
            aria-pressed={widgetStyle === "bento"}
            onClick={() => setWidgetStyle("bento")}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-full px-3 py-1 font-medium transition-colors",
              widgetStyle === "bento"
                ? "ks-glass-pill text-foreground shadow-xs"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            <LayoutGrid className="size-3.5 text-primary" />
            <span>
              {t("home.bento.toolbarModeBento", { defaultValue: "Bento 小组件" })}
            </span>
          </button>

          <button
            type="button"
            data-testid="home-style-classic"
            aria-pressed={widgetStyle === "classic"}
            onClick={() => setWidgetStyle("classic")}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-full px-3 py-1 font-medium transition-colors",
              widgetStyle === "classic"
                ? "ks-glass-pill text-foreground shadow-xs"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            <Rows3 className="size-3.5" />
            <span>
              {t("home.bento.toolbarModeClassic", { defaultValue: "经典看板" })}
            </span>
          </button>
        </div>

        <div ref={customizeContainerRef} className="relative ml-auto">
          <button
            type="button"
            data-testid="home-bento-customize-btn"
            aria-expanded={customizeOpen}
            onClick={() => setCustomizeOpen((prev) => !prev)}
            className="ks-glass-chrome inline-flex items-center gap-1.5 rounded-full border px-3 py-1.5 text-xs font-medium text-foreground/90 transition-colors hover:border-primary/40 hover:text-foreground"
          >
            <SlidersHorizontal className="size-3.5 text-muted-foreground" />
            <span>
              {t("home.bento.customizeBtn", { defaultValue: "组件管理" })}
            </span>
          </button>

          {customizeOpen && (
            <div
              data-testid="home-bento-customize-popover"
              className="ks-glass-dense absolute right-0 top-full z-30 mt-2 w-64 space-y-2.5 rounded-2xl border p-3.5 text-xs"
            >
              <div className="space-y-1.5">
                {BENTO_WIDGET_IDS.map((widgetId) => (
                  <label
                    key={widgetId}
                    className="flex cursor-pointer items-center justify-between gap-2 rounded-lg px-2 py-1.5 transition-colors hover:bg-accent/50"
                  >
                    <span className="truncate font-medium text-foreground">
                      {getWidgetLabel(widgetId)}
                    </span>
                    <input
                      type="checkbox"
                      data-testid={`home-widget-toggle-${widgetId}`}
                      checked={enabledWidgets[widgetId]}
                      onChange={() => toggleBentoWidget(widgetId)}
                      className="size-4 shrink-0 accent-primary"
                    />
                  </label>
                ))}
              </div>

              <div className="border-t border-border/60 pt-2">
                <button
                  type="button"
                  data-testid="home-bento-reset-btn"
                  onClick={() => resetBentoWidgets()}
                  className="ks-glass-pill flex w-full items-center justify-center gap-1.5 rounded-xl border px-2.5 py-1.5 font-medium text-foreground transition-colors hover:border-primary/40"
                >
                  <RotateCcw className="size-3.5" />
                  <span>
                    {t("home.bento.resetWidgets", { defaultValue: "恢复默认组件" })}
                  </span>
                </button>
              </div>
            </div>
          )}
        </div>
      </div>

      {/* The docked tutor and navigation both reduce the space available here. */}
      {widgetStyle === "bento" && anyWidgetEnabled && (
        <div
          data-testid="home-bento-grid"
          className="grid gap-3.5 @min-[480px]/widgets:grid-cols-2 @min-[864px]/widgets:grid-cols-3"
        >
          {/* 1. Today's Study Pulse (SVG Progress Ring) */}
          {enabledWidgets.todayPulse && (
            <div
              data-testid="bento-widget-todayPulse"
              className="ks-glass-surface flex min-w-0 flex-col justify-between gap-3 rounded-2xl border p-4"
            >
              <div className="flex items-center gap-2.5">
                <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-emerald-500/15 text-emerald-600 dark:text-emerald-400">
                  <Activity className="size-4" />
                </div>
                <span className="text-[13px] leading-5 font-medium text-foreground">
                  {t("home.bento.todayPulseTitle", {
                    defaultValue: "今日学习脉搏",
                  })}
                </span>
              </div>

              <div className="flex items-center justify-between gap-3">
                <div className="min-w-0 space-y-0.5">
                  <div className="text-2xl font-bold tracking-tight tabular-nums text-emerald-600 dark:text-emerald-400">
                    {progressPct}%
                  </div>
                  <div className="text-xs leading-5 text-muted-foreground tabular-nums">
                    {totalTodayCount > 0
                      ? t("home.bento.todayPulseSub", {
                          done: completedTodayCount,
                          total: totalTodayCount,
                          defaultValue: "已完成 {{done}} / {{total}} 项排程",
                        })
                      : t("home.bento.todayPulseIdle", {
                          defaultValue: "今日暂无排程任务",
                        })}
                  </div>
                </div>

                <svg
                  viewBox="0 0 48 48"
                  data-testid="bento-today-pulse-ring"
                  aria-hidden="true"
                  className="size-12 shrink-0 -rotate-90"
                >
                  <circle
                    cx="24"
                    cy="24"
                    r={ringRadius}
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="4.5"
                    className="text-muted/60"
                  />
                  <circle
                    cx="24"
                    cy="24"
                    r={ringRadius}
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="4.5"
                    strokeLinecap="round"
                    strokeDasharray={ringCircumference.toFixed(2)}
                    strokeDashoffset={ringDashoffset.toFixed(2)}
                    className="text-emerald-500 transition-all duration-300"
                  />
                </svg>
              </div>

              {dueReviewCardsCount > 0 && (
                <div className="pt-0.5">
                  <button
                    type="button"
                    data-testid="bento-due-reviews-btn"
                    onClick={() => navigate(primaryReviewHref)}
                    className="ks-glass-pill inline-flex max-w-full items-center gap-1.5 rounded-full border border-emerald-500/35 bg-emerald-500/10 px-2.5 py-1 text-[11px] font-medium text-emerald-700 transition-colors hover:border-emerald-500/55 hover:bg-emerald-500/18 dark:text-emerald-300"
                  >
                    <span className="size-1.5 shrink-0 rounded-full bg-emerald-500" />
                    <span className="text-balance tabular-nums">
                      {t("home.bento.dueReviewsAction", {
                        count: dueReviewCardsCount,
                        defaultValue: "{{count}} 张到期闪卡 · 去复习",
                      })}
                    </span>
                  </button>
                </div>
              )}
            </div>
          )}

          {/* 2. Focus Pomodoro Mini-Widget */}
          {enabledWidgets.pomodoro && (
            <div
              data-testid="bento-widget-pomodoro"
              className="ks-glass-surface flex min-w-0 flex-col justify-between gap-3 rounded-2xl border p-4"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2.5">
                  <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-amber-500/15 text-amber-600 dark:text-amber-400">
                    <Timer className="size-4" />
                  </div>
                  <span className="text-[13px] leading-5 font-medium text-foreground">
                    {t("home.bento.pomodoroTitle", { defaultValue: "专注番茄钟" })}
                  </span>
                </div>

                <div className="inline-flex items-center gap-0.5 rounded-full border border-border/70 bg-muted/40 p-0.5 text-[11px] tabular-nums">
                  {POMODORO_PRESETS.map((mins) => (
                    <button
                      key={mins}
                      type="button"
                      data-testid={`pomodoro-preset-${mins}`}
                      aria-pressed={pomodoro.presetMinutes === mins}
                      onClick={() => selectPomodoroPreset(mins)}
                      className={cn(
                        "rounded-full px-2 py-0.5 font-medium transition-colors",
                        pomodoro.presetMinutes === mins
                          ? "ks-glass-pill text-foreground shadow-xs"
                          : "text-muted-foreground hover:text-foreground",
                      )}
                    >
                      {mins}m
                    </button>
                  ))}
                </div>
              </div>

              <div className="space-y-1">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div
                    data-testid="pomodoro-countdown"
                    className="text-2xl font-bold tracking-tight tabular-nums text-amber-600 dark:text-amber-400"
                  >
                    {formattedClock}
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    <button
                      type="button"
                      data-testid="pomodoro-start-pause-btn"
                      onClick={() => startPausePomodoro()}
                      className="ks-glass-pill inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-xs font-medium text-foreground transition-colors hover:border-amber-500/45"
                    >
                      {pomodoro.status === "running" ? (
                        <>
                          <Pause className="size-3 text-amber-500" />
                          <span>
                            {t("home.bento.pomodoroPause", { defaultValue: "暂停" })}
                          </span>
                        </>
                      ) : pomodoro.status === "paused" ? (
                        <>
                          <Play className="size-3 text-amber-500" />
                          <span>
                            {t("home.bento.pomodoroResume", { defaultValue: "继续" })}
                          </span>
                        </>
                      ) : (
                        <>
                          <Play className="size-3 text-amber-500" />
                          <span>
                            {t("home.bento.pomodoroStart", {
                              defaultValue: "开始专注",
                            })}
                          </span>
                        </>
                      )}
                    </button>

                    <button
                      type="button"
                      data-testid="pomodoro-reset-btn"
                      aria-label={t("home.bento.pomodoroReset", {
                        defaultValue: "重置",
                      })}
                      onClick={resetPomodoro}
                      className="ks-glass-pill inline-flex size-7 items-center justify-center rounded-full border text-muted-foreground transition-colors hover:text-foreground"
                    >
                      <RotateCcw className="size-3.5" />
                    </button>
                  </div>
                </div>
                <div
                  data-testid="pomodoro-sessions-today"
                  className="text-xs leading-5 text-muted-foreground tabular-nums"
                >
                  {pomodoro.status === "completed" && (
                    <>{t("home.bento.pomodoroDone", { defaultValue: "专注完成！休息一下" })} · </>
                  )}
                  {t("home.bento.pomodoroSessions", {
                    count: todayCompletedSessions,
                    defaultValue: "今日已完成 {{count}} 轮",
                  })}
                </div>
                <div
                  data-testid="pomodoro-focus-telemetry"
                  className="flex items-center gap-1 text-xs leading-5 font-medium text-amber-700 tabular-nums dark:text-amber-300"
                >
                  <Flame className="size-3 shrink-0 text-amber-500" />
                  <span>
                    {t("home.bento.focusStreakSummary", {
                      minutes: todayFocusMinutes,
                      days: focusStreakDays,
                      defaultValue: "今日专注 {{minutes}} 分钟 · 连续 {{days}} 天",
                    })}
                  </span>
                </div>
              </div>

              {pendingCompletionMinutes !== null && (
                <div
                  data-testid="pomodoro-completion-banner"
                  className="flex flex-col gap-1.5 rounded-xl border border-emerald-500/35 bg-emerald-500/10 px-2.5 py-2 text-[11px] text-emerald-900 dark:text-emerald-200"
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="inline-flex min-w-0 items-center gap-1 font-medium">
                      <CheckCircle2 className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
                      <span className="text-balance">
                        {t("home.bento.focusStreakBannerTitle", {
                          minutes: pendingCompletionMinutes,
                          days: focusStreakDays,
                          defaultValue: "已记录 +{{minutes}} 分钟专注（连续 {{days}} 天）",
                        })}
                      </span>
                    </span>
                    <button
                      type="button"
                      data-testid="pomodoro-banner-dismiss-btn"
                      aria-label={t("home.bento.focusStreakDismiss", {
                        defaultValue: "知道了",
                      })}
                      onClick={() => {
                        setCheckoffError(null);
                        dismissPendingFocusCompletion();
                      }}
                      className="rounded p-0.5 text-emerald-700/75 hover:bg-emerald-500/20 hover:text-emerald-900 dark:text-emerald-300/75 dark:hover:text-emerald-100"
                    >
                      <X className="size-3" />
                    </button>
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5">
                    <button
                      type="button"
                      data-testid="pomodoro-checkoff-task-btn"
                      title={nextIncompleteTask?.title}
                      disabled={checkOffTaskMutation.isPending}
                      onClick={handleLogAndCheckOffTodayTask}
                      className="ks-glass-pill inline-flex max-w-full items-center gap-1 rounded-full border border-emerald-500/40 bg-emerald-500/15 px-2.5 py-1 text-[11px] font-semibold text-emerald-900 transition-colors hover:bg-emerald-500/25 disabled:opacity-50 dark:text-emerald-100"
                    >
                      <CheckCircle2 className="size-3 shrink-0" />
                      <span className="truncate">
                        {nextIncompleteTask
                          ? t("home.bento.focusStreakCheckOffSpecific", {
                              title: nextIncompleteTask.title,
                              defaultValue: "记录并勾选「{{title}}」",
                            })
                          : t("home.bento.focusStreakCheckOffBtn", {
                              defaultValue: "记录并勾选今日任务",
                            })}
                      </span>
                    </button>
                  </div>
                  {checkoffError && (
                    <div role="alert" className="text-[11px] text-destructive">
                      {checkoffError}
                    </div>
                  )}
                </div>
              )}

              {pendingCompletionMinutes === null && checkoffFeedback && (
                <div
                  data-testid="pomodoro-checkoff-feedback"
                  className="flex items-center justify-between gap-2 rounded-xl border border-emerald-500/25 bg-emerald-500/8 px-2.5 py-1.5 text-[11px] text-emerald-800 dark:text-emerald-200"
                >
                  <span className="min-w-0 [overflow-wrap:anywhere]">{checkoffFeedback}</span>
                  <button
                    type="button"
                    aria-label={t("home.bento.focusStreakDismiss", {
                      defaultValue: "知道了",
                    })}
                    onClick={() => setCheckoffFeedback(null)}
                    className="rounded p-0.5 hover:bg-emerald-500/20"
                  >
                    <X className="size-3" />
                  </button>
                </div>
              )}
            </div>
          )}

          {/* 3. Knowledge Library Telemetry & Stacked Composition Bar */}
          {enabledWidgets.libraryTelemetry && (
            <div
              data-testid="bento-widget-libraryTelemetry"
              className="ks-glass-surface flex min-w-0 flex-col justify-between gap-3 rounded-2xl border p-4"
            >
              <div className="flex items-center gap-2.5">
                <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-sky-500/15 text-sky-600 dark:text-sky-400">
                  <Layers className="size-4" />
                </div>
                <span className="text-[13px] leading-5 font-medium text-foreground">
                  {t("home.bento.libraryTitle", {
                    defaultValue: "知识资产构成",
                  })}
                </span>
              </div>

              <div className="space-y-2">
                <div className="flex items-baseline gap-1.5">
                  <span className="text-2xl font-bold tracking-tight tabular-nums text-sky-600 dark:text-sky-400">
                    {totalAssets}
                  </span>
                  <span className="text-xs text-muted-foreground">
                    {t("home.bento.libraryTotalUnit", { defaultValue: "项资产" })}
                  </span>
                </div>

                <div
                  data-testid="bento-library-bar"
                  className="flex h-2 w-full overflow-hidden rounded-full bg-muted/60"
                >
                  {coursesCount > 0 && (
                    <div
                      className="h-full bg-sky-500"
                      style={{ width: `${pctFor(coursesCount)}%` }}
                    />
                  )}
                  {materialsCount > 0 && (
                    <div
                      className="h-full bg-indigo-500"
                      style={{ width: `${pctFor(materialsCount)}%` }}
                    />
                  )}
                  {plansCount > 0 && (
                    <div
                      className="h-full bg-emerald-500"
                      style={{ width: `${pctFor(plansCount)}%` }}
                    />
                  )}
                  {artifactsCount > 0 && (
                    <div
                      className="h-full bg-purple-500"
                      style={{ width: `${pctFor(artifactsCount)}%` }}
                    />
                  )}
                </div>

                <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground tabular-nums">
                  <button
                    type="button"
                    data-testid="bento-library-seg-courses"
                    onClick={() => navigate("/courses")}
                    className="inline-flex items-center gap-1 transition-colors hover:text-foreground hover:underline"
                  >
                    <span className="size-1.5 rounded-full bg-sky-500" />
                    {t("home.bento.librarySegCourses", {
                      count: coursesCount,
                      defaultValue: "课程 {{count}}",
                    })}
                  </button>
                  <button
                    type="button"
                    data-testid="bento-library-seg-materials"
                    onClick={() => navigate("/files")}
                    className="inline-flex items-center gap-1 transition-colors hover:text-foreground hover:underline"
                  >
                    <span className="size-1.5 rounded-full bg-indigo-500" />
                    {t("home.bento.librarySegMaterials", {
                      count: materialsCount,
                      defaultValue: "资料 {{count}}",
                    })}
                  </button>
                  <button
                    type="button"
                    data-testid="bento-library-seg-plans"
                    onClick={() => navigate("/plans")}
                    className="inline-flex items-center gap-1 transition-colors hover:text-foreground hover:underline"
                  >
                    <span className="size-1.5 rounded-full bg-emerald-500" />
                    {t("home.bento.librarySegPlans", {
                      count: plansCount,
                      defaultValue: "计划 {{count}}",
                    })}
                  </button>
                  <button
                    type="button"
                    data-testid="bento-library-seg-artifacts"
                    onClick={() => navigate(primaryArtifactsHref)}
                    className="inline-flex items-center gap-1 transition-colors hover:text-foreground hover:underline"
                  >
                    <span className="size-1.5 rounded-full bg-purple-500" />
                    {t("home.bento.librarySegArtifacts", {
                      count: artifactsCount,
                      defaultValue: "文档 {{count}}",
                    })}
                  </button>
                </div>
              </div>
            </div>
          )}

          {/* 4. AI Gateway & Model Quota Tile */}
          {enabledWidgets.modelQuota && (
            <div
              data-testid="bento-widget-modelQuota"
              className="ks-glass-surface flex min-w-0 flex-col justify-between gap-3 rounded-2xl border p-4"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex min-w-0 items-center gap-2.5">
                  <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-purple-500/15 text-purple-600 dark:text-purple-400">
                    <Cpu className="size-4" />
                  </div>
                  <span className="text-[13px] leading-5 font-medium text-foreground">
                    {t("home.bento.quotaTitle", { defaultValue: "AI 网关与用量" })}
                  </span>
                </div>

                <button
                  type="button"
                  data-testid="bento-quota-settings-btn"
                  title={providerSummaryLabel}
                  onClick={() => navigate("/settings?tab=models")}
                  className="ks-glass-pill max-w-[140px] shrink-0 truncate rounded-full border px-2.5 py-0.5 text-[11px] font-medium text-foreground/85 transition-colors hover:border-purple-500/45 hover:text-foreground"
                >
                  {providerSummaryLabel}
                </button>
              </div>

              <div className="space-y-0.5">
                <div className="text-2xl font-bold tracking-tight tabular-nums text-purple-600 dark:text-purple-400">
                  {formatCompactTokensLocal(todayTokens)}
                </div>
                <div className="flex flex-wrap items-center justify-between gap-1 text-xs text-muted-foreground tabular-nums">
                  <span>
                    {t("home.bento.quotaTodayTokens", {
                      tokens: formatCompactTokensLocal(todayTokens),
                      defaultValue: "今日 {{tokens}} Tokens",
                    })}
                  </span>
                  <span>
                    {t("home.bento.quotaCalls", {
                      count: totalRequests,
                      defaultValue: "累计 {{count}} 次调用",
                    })}
                  </span>
                </div>
              </div>
            </div>
          )}

          {/* 5. Active Ingest & Background Task Pipeline */}
          {enabledWidgets.activePipeline && (
            <div
              data-testid="bento-widget-activePipeline"
              className="ks-glass-surface flex min-w-0 flex-col justify-between gap-3 rounded-2xl border p-4"
            >
              <div className="flex items-center gap-2.5">
                <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-cyan-500/15 text-cyan-600 dark:text-cyan-400">
                  <Workflow className="size-4" />
                </div>
                <span className="text-[13px] leading-5 font-medium text-foreground">
                  {t("home.bento.pipelineTitle", {
                    defaultValue: "采集与任务流水线",
                  })}
                </span>
              </div>

              <div className="space-y-2.5">
                <div className="flex items-baseline gap-2">
                  <span className="text-2xl font-bold tracking-tight tabular-nums text-cyan-600 dark:text-cyan-400">
                    {activeTaskCount}
                  </span>
                  <span className="text-xs leading-5 text-muted-foreground">
                    {activeTaskCount > 0
                      ? t("home.bento.pipelineActive", {
                          count: activeTaskCount,
                          defaultValue: "{{count}} 个任务运行中",
                        })
                      : t("home.bento.pipelineIdle", {
                          defaultValue: "流水线空闲就绪",
                        })}
                  </span>
                </div>

                <div className="flex flex-wrap items-center gap-1.5">
                  <button
                    type="button"
                    data-testid="bento-pipeline-clip-btn"
                    onClick={onOpenQuickClip}
                    className="ks-glass-pill inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-[11px] font-medium text-foreground/90 transition-colors hover:border-cyan-500/45"
                  >
                    <Scissors className="size-3 text-cyan-500" />
                    <span>
                      {t("home.bento.pipelineClipBtn", {
                        defaultValue: "网页剪藏",
                      })}
                    </span>
                  </button>

                  <button
                    type="button"
                    data-testid="bento-pipeline-obsidian-btn"
                    onClick={onOpenObsidianSync}
                    className="ks-glass-pill inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-[11px] font-medium text-foreground/90 transition-colors hover:border-cyan-500/45"
                  >
                    <FolderSync className="size-3 text-purple-500" />
                    <span>
                      {t("home.bento.pipelineObsidianBtn", {
                        defaultValue: "Obsidian 同步",
                      })}
                    </span>
                  </button>

                  <button
                    type="button"
                    data-testid="bento-pipeline-tasks-btn"
                    onClick={onOpenTaskDrawer}
                    className="ks-glass-pill inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-[11px] font-medium text-foreground/90 transition-colors hover:border-cyan-500/45"
                  >
                    <ListChecks className="size-3 text-emerald-500" />
                    <span>
                      {t("home.bento.pipelineTasksBtn", {
                        defaultValue: "任务队列",
                      })}
                    </span>
                  </button>
                </div>
              </div>
            </div>
          )}
        </div>
      )}
    </section>
  );
}
