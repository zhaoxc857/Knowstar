import { StudyLabel } from "@/components/StudyLabel";
import { useRef, useState, type ReactNode } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Activity,
  CheckCircle2,
  Coffee,
  Cpu,
  Flame,
  FolderSync,
  Layers,
  ListChecks,
  PictureInPicture2,
  Scissors,
  Timer,
  Workflow,
  X,
} from "lucide-react";
import { useNavigate } from "react-router";
import { useTranslation } from "react-i18next";
import {
  dismissPendingFocusCompletion,
  selectPomodoroPhase,
  selectPomodoroPreset,
  SHORT_BREAK_MINUTES,
  useFocusTelemetry,
  usePomodoroCountdown,
  useUiStyleStore,
  type BentoWidgetId,
  type PomodoroPresetMinutes,
} from "@/stores/uiStyleStore";
import { useErrorText } from "@/lib/errors";
import { api, type PlanDailyTaskView } from "@/lib/ipc";
import { HomeWidgetDesktop } from "./HomeWidgetDesktop";
import { invalidateAfterPlanMutation } from "@/lib/learningCacheSync";
import { cn } from "@/lib/utils";
import { PomodoroControls } from "@/features/pomodoro/PomodoroMini";
import { showPomodoroWindow } from "@/features/pomodoro/pomodoroWindow";

export interface HomeBentoWidgetsProps {
  simple?: boolean;
  onToggleSimple?: () => void;
  hero?: ReactNode;
  resume?: ReactNode;
  idle?: Partial<Record<BentoWidgetId, boolean>>;
  todayTasks?: ReactNode;
  studyPlans?: ReactNode;
  completedTodayCount: number;
  totalTodayCount: number;
  dueReviewCardsCount?: number;
  resolveDueReview?: () => Promise<string | null>;
  primaryArtifactsHref?: string;
  coursesCount: number;
  materialsCount: number;
  plansCount: number;
  artifactsCount: number;
  dailyCost: string | null;
  providerSummaryLabel: string;
  activeTaskCount: number;
  onOpenQuickClip: () => void;
  onOpenObsidianSync: () => void;
  onOpenTaskDrawer: () => void;
}

const POMODORO_PRESETS: readonly PomodoroPresetMinutes[] = [15, 25, 45] as const;
const widgetTitle = "flex min-w-0 items-center gap-2 text-sm font-semibold text-foreground [&_svg]:text-primary-text";
const metricStyle = "text-[22px] leading-7 font-semibold tracking-tight text-foreground tabular-nums";
const shortcutStyle = "inline-flex items-center gap-1.5 py-1 text-xs text-muted-foreground transition-colors hover:text-primary-text hover:underline";
const presetStyle = "inline-flex h-6 flex-1 items-center justify-center rounded-full text-muted-foreground transition-colors enabled:hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring disabled:cursor-default";

export function HomeBentoWidgets({
  simple,
  onToggleSimple,
  hero,
  resume,
  idle,
  todayTasks,
  studyPlans,
  completedTodayCount,
  totalTodayCount,
  dueReviewCardsCount = 0,
  resolveDueReview = async () => "/review-studio",
  primaryArtifactsHref = "/review-studio",
  coursesCount,
  materialsCount,
  plansCount,
  artifactsCount,
  dailyCost,
  providerSummaryLabel,
  activeTaskCount,
  onOpenQuickClip,
  onOpenObsidianSync,
  onOpenTaskDrawer,
}: HomeBentoWidgetsProps) {
  const { t, i18n } = useTranslation();
  const zh = i18n.language.startsWith("zh");
  const navigate = useNavigate();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const { enabledWidgets } = useUiStyleStore();
  const timer = usePomodoroCountdown();
  const { pomodoro, todayCompletedSessions, todayYmd } = timer;
  const timerLocked = timer.isRunning || pomodoro.status === "paused";
  const [miniUnavailable, setMiniUnavailable] = useState(false);
  function openFloatingTimer() {
    setMiniUnavailable(false);
    void showPomodoroWindow().catch(() => setMiniUnavailable(true));
  }
  const {
    todayFocusMinutes,
    focusStreakDays,
    pendingCompletionMinutes,
  } = useFocusTelemetry(todayYmd);

  const [checkoffFeedback, setCheckoffFeedback] = useState<string | null>(null);
  const [checkoffError, setCheckoffError] = useState<string | null>(null);
  const pomodoroRef = useRef<HTMLDivElement>(null);

  // Passively observe HomePage's todayTasks cache without issuing duplicate IPC fetches.
  const observedTodayTasksQuery = useQuery<PlanDailyTaskView[]>({
    queryKey: ["todayTasks", todayYmd],
    queryFn: async () => (await api.homeTodayTasks(todayYmd)) ?? [],
    enabled: false,
  });

  const dueReview = useMutation({ mutationFn: resolveDueReview });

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
      await invalidateAfterPlanMutation(qc);
    },
    onError: (err) => {
      setCheckoffError(errorText(err));
    },
  });

  // Overdue tasks are included in today's response by the server. Other dates can be stale.
  const nextIncompleteTask =
    pendingCompletionMinutes !== null && observedTodayTasksQuery.isSuccess &&
    !observedTodayTasksQuery.isFetching
      ? observedTodayTasksQuery.data.find((task) => !task.completed)
      : null;

  const handleLogAndCheckOffTodayTask = () => {
    setCheckoffError(null);
    if (nextIncompleteTask) {
      checkOffTaskMutation.mutate(nextIncompleteTask);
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

  const progressPct =
    totalTodayCount > 0
      ? Math.min(100, Math.round((completedTodayCount / totalTodayCount) * 100))
      : 0;
  const ringRadius = 19;
  const ringCircumference = 2 * Math.PI * ringRadius;
  const ringDashoffset = ringCircumference * (1 - progressPct / 100);

  const totalAssets = coursesCount + materialsCount + plansCount + artifactsCount;
  const libraryItems = [
    { id: "courses", count: coursesCount, to: "/courses", color: "bg-primary/85", label: t("home.bento.librarySegCourses") },
    { id: "materials", count: materialsCount, to: "/files", color: "bg-sky-700/55 dark:bg-sky-300/60", label: t("home.bento.librarySegMaterials") },
    { id: "plans", count: plansCount, to: "/plans", color: "bg-teal-700/60 dark:bg-teal-300/60", label: t("home.bento.librarySegPlans") },
    { id: "artifacts", count: artifactsCount, to: primaryArtifactsHref, color: "bg-violet-600/50 dark:bg-violet-300/65", label: t("home.bento.librarySegArtifacts") },
  ];

  const getWidgetLabel = (id: BentoWidgetId): string => {
    switch (id) {
      case "todayTasks":
        return t("home.todayTasks.title");
      case "studyPlans":
        return t("plans.title");
      case "todayPulse":
        return t("home.bento.todayPulseTitle");
      case "pomodoro":
        return t("home.bento.pomodoroTitle");
      case "libraryTelemetry":
        return t("home.bento.libraryTitle");
      case "modelQuota":
        return t("home.bento.quotaTitle");
      case "activePipeline":
        return t("home.bento.pipelineTitle");
    }
  };

  return (
    <HomeWidgetDesktop
      simple={simple}
      onToggleSimple={onToggleSimple}
      hasTasks={totalTodayCount > 0}
      resume={resume}
      idle={idle}
      label={getWidgetLabel}
      showCompletion={pendingCompletionMinutes !== null || Boolean(checkoffFeedback)}
      dueReviews={dueReviewCardsCount > 0 && (
        <div className="pt-0.5">
          <button
            type="button"
            data-testid="bento-due-reviews-btn"
            disabled={dueReview.isPending}
            onClick={() => dueReview.mutate(undefined, {
              onSuccess: (href) => { if (href) navigate(href); },
            })}
            className="inline-flex max-w-full items-center gap-1.5 text-[13px] font-medium text-primary-text underline-offset-4 hover:underline"
          >
            <span className="size-1.5 shrink-0 rounded-full bg-primary" />
            <span className="text-balance tabular-nums">
              {t("home.bento.dueReviewsAction", {
                count: dueReviewCardsCount,
                defaultValue: "{{count}} 张到期闪卡 · 去复习",
              })}
            </span>
          </button>
          {dueReview.error && (
            <p role="alert" className="text-xs text-destructive [overflow-wrap:anywhere]">{errorText(dueReview.error)}</p>
          )}
        </div>
      )}
      shortcuts={(expand) => (
        <>
          {enabledWidgets.pomodoro && (
            <button
              type="button"
              data-testid="home-pomodoro-shortcut"
              onClick={() => {
                expand();
                requestAnimationFrame(() => pomodoroRef.current?.focus());
              }}
              className="inline-flex min-h-9 items-center gap-1.5 rounded-lg px-1 text-[13px] text-muted-foreground tabular-nums hover:text-primary-text"
            >
              {pomodoro.phase === "break" ? <Coffee className="size-4" /> : <Timer className="size-4" />}
              {timerLocked ? timer.formattedClock : getWidgetLabel("pomodoro")}
            </button>
          )}
          {enabledWidgets.activePipeline && activeTaskCount > 0 && (
            <button type="button" className={shortcutStyle} onClick={onOpenTaskDrawer}>
              <Workflow className="size-4" />
              {t("home.bento.pipelineActive", { count: activeTaskCount })}
            </button>
          )}
        </>
      )}
      content={{
        hero, todayTasks, studyPlans,
        todayPulse: (
          <div
            data-testid="bento-widget-todayPulse"
            className="flex min-w-0 flex-col gap-2"
          >
            <div className={widgetTitle}>
              <Activity className="size-4 shrink-0 text-muted-foreground" />
              {getWidgetLabel("todayPulse")}
            </div>
            {totalTodayCount > 0 ? (
              <div className="flex items-center justify-between gap-3">
                <div className="min-w-0 space-y-1">
                  <div className={metricStyle}>{progressPct}%</div>
                  <div className="text-[13px] leading-5 text-muted-foreground tabular-nums">
                    {t("home.bento.todayPulseSub", { done: completedTodayCount, total: totalTodayCount })}
                  </div>
                </div>
                <svg
                  viewBox="0 0 48 48"
                  data-testid="bento-today-pulse-ring"
                  aria-hidden="true"
                  className="size-12 shrink-0 -rotate-90"
                >
                  <circle cx="24" cy="24" r={ringRadius} fill="none" stroke="currentColor" strokeWidth="4" className="text-foreground/8" />
                  <circle
                    cx="24"
                    cy="24"
                    r={ringRadius}
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="4"
                    strokeLinecap="round"
                    strokeDasharray={ringCircumference.toFixed(2)}
                    strokeDashoffset={ringDashoffset.toFixed(2)}
                    className="text-primary/80 motion-safe:transition-[stroke-dashoffset] motion-safe:duration-300"
                  />
                </svg>
              </div>
            ) : (
              <p className="text-[13px] leading-5 text-muted-foreground">{t("home.bento.todayPulseIdle")}</p>
            )}
          </div>
        ),
        pomodoro: (
          <div
            ref={pomodoroRef}
            tabIndex={-1}
            data-testid="bento-widget-pomodoro"
            className="ks-home-timer @container/timer flex min-w-0 flex-col gap-5 py-1"
          >
            <div className="flex h-5 items-center justify-between gap-2">
              <div className={widgetTitle}>
                <div className="shrink-0 text-muted-foreground">
                  {pomodoro.phase === "break" ? <Coffee className="size-4" /> : <Timer className="size-4" />}
                </div>
                <span className="truncate">
                  {t("home.bento.pomodoroTitle")}
                </span>
              </div>
              <button
                type="button"
                data-testid="pomodoro-show-mini"
                title={t("home.bento.pomodoroShowMini")}
                aria-label={t("home.bento.pomodoroShowMini")}
                onClick={openFloatingTimer}
                className="inline-flex size-8 shrink-0 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
              >
                <PictureInPicture2 className="size-4" />
              </button>
            </div>
            <div
              role="group"
              aria-label={t("home.bento.pomodoroMode")}
              className="flex min-w-0 items-center gap-0.5 rounded-full bg-foreground/5 p-1 text-xs font-medium tabular-nums"
            >
              {POMODORO_PRESETS.map((mins) => {
                const selected = pomodoro.phase === "focus" && pomodoro.presetMinutes === mins;
                return (
                  <button
                    key={mins}
                    type="button"
                    data-testid={`pomodoro-preset-${mins}`}
                    aria-label={t("home.bento.pomodoroPreset", { minutes: mins })}
                    aria-pressed={selected}
                    disabled={timerLocked}
                    onClick={() => selectPomodoroPreset(mins)}
                    className={cn(presetStyle, selected && "bg-background font-medium text-primary-text dark:bg-primary/18")}
                  >
                    {mins}m
                  </button>
                );
              })}
              <button
                type="button"
                data-testid="pomodoro-preset-break"
                aria-label={t("home.bento.pomodoroBreakPreset", { minutes: SHORT_BREAK_MINUTES })}
                aria-pressed={pomodoro.phase === "break"}
                disabled={timerLocked}
                onClick={() => selectPomodoroPhase("break")}
                className={cn(
                  presetStyle,
                  "gap-1",
                  pomodoro.phase === "break" && "bg-background font-medium text-primary-text dark:bg-primary/18",
                )}
              >
                <Coffee className="size-3.5" />
                {SHORT_BREAK_MINUTES}m
              </button>
            </div>
            <PomodoroControls timer={timer} onStartFocus={openFloatingTimer} />
            {miniUnavailable && (
              <p role="status" className="text-xs text-muted-foreground">
                {t("home.bento.pomodoroWindowError")}
              </p>
            )}
            <div className={cn(pomodoro.status !== "completed" && !todayCompletedSessions && !todayFocusMinutes && !focusStreakDays && "hidden")}>
              <div
                data-testid="pomodoro-sessions-today"
                className="flex flex-wrap gap-x-2 text-xs leading-5 text-muted-foreground tabular-nums"
                aria-live="polite"
              >
                {pomodoro.status === "completed" && (
                  <span>{pomodoro.phase === "focus" ? t("home.bento.pomodoroDone") : t("home.bento.pomodoroBreakDone")}</span>
                )}
                {todayCompletedSessions > 0 && (
                  <span>{t("home.bento.pomodoroSessions", { count: todayCompletedSessions })}</span>
                )}
              </div>
              {(todayFocusMinutes > 0 || focusStreakDays > 0) && (
                <div
                  data-testid="pomodoro-focus-telemetry"
                  className="flex items-center gap-1 text-xs leading-5 text-muted-foreground tabular-nums"
                >
                  {focusStreakDays > 0 && <Flame className="size-3 shrink-0" />}
                  <span>
                    {t("home.bento.focusStreakSummary", {
                      minutes: todayFocusMinutes,
                      days: focusStreakDays,
                      defaultValue: "今日专注 {{minutes}} 分钟 · 连续 {{days}} 天",
                    })}
                  </span>
                </div>
              )}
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
                    className="inline-flex max-w-full items-center gap-1 rounded-full border border-emerald-500/40 bg-emerald-500/15 px-2.5 py-1 text-[11px] font-semibold text-emerald-900 transition-colors hover:bg-emerald-500/25 disabled:opacity-50 dark:text-emerald-100"
                  >
                    <CheckCircle2 className="size-3 shrink-0" />
                    <span className="truncate">
                      <StudyLabel text={nextIncompleteTask
                        ? t("home.bento.focusStreakCheckOffSpecific", {
                            title: [
                              nextIncompleteTask.title,
                              nextIncompleteTask.minutes != null &&
                                `${nextIncompleteTask.minutes} ${zh ? "分钟" : "min"}`,
                              nextIncompleteTask.locked && (zh ? "已锁定" : "Locked"),
                              nextIncompleteTask.sourcePlanIds && nextIncompleteTask.sourcePlanIds.length > 1 &&
                                `${nextIncompleteTask.sourcePlanIds.length} ${zh ? "份计划" : "plans"}`,
                            ].filter(Boolean).join(" · "),
                            defaultValue: "记录并勾选「{{title}}」",
                          })
                        : t("home.bento.focusStreakCheckOffBtn", {
                            defaultValue: "记录并勾选今日任务",
                          })} />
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
        ),
        libraryTelemetry: (
          <div data-testid="bento-widget-libraryTelemetry" className="flex min-w-0 flex-col gap-2">
            <div className={widgetTitle}>
              <Layers className="size-4 shrink-0 text-muted-foreground" />
              {getWidgetLabel("libraryTelemetry")}
              {totalAssets > 0 && (
                <span className="ml-auto text-xs font-normal text-muted-foreground tabular-nums">
                  {totalAssets} {t("home.bento.libraryTotalUnit")}
                </span>
              )}
            </div>
            {totalAssets > 0 && (
              <div
                data-testid="bento-library-bar"
                aria-hidden="true"
                className="mt-1 flex h-1 w-full overflow-hidden rounded-full"
              >
                {libraryItems.map(({ id, count, color }) => (
                  <div key={id} className={color} style={{ width: `${(count / totalAssets) * 100}%` }} />
                ))}
              </div>
            )}
            <div className="flex flex-wrap items-center gap-x-3.5 gap-y-1 tabular-nums">
              {libraryItems.map(({ id, to, label, color, count }) => (
                <button
                  key={id}
                  type="button"
                  data-testid={`bento-library-seg-${id}`}
                  onClick={() => navigate(to)}
                  className={shortcutStyle}
                >
                  {count > 0 && <span className={cn("size-1.5 rounded-full", color)} />}
                  {label}{count > 0 && ` ${count}`}
                </button>
              ))}
            </div>
          </div>
        ),
        modelQuota: (
          <div data-testid="bento-widget-modelQuota" className="flex min-w-0 flex-col gap-3 py-0.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className={widgetTitle}>
                <Cpu className="size-4 shrink-0 text-muted-foreground" />
                {getWidgetLabel("modelQuota")}
              </div>
              <button
                type="button"
                data-testid="bento-quota-settings-btn"
                title={providerSummaryLabel}
                onClick={() => navigate("/settings?tab=models")}
                className="max-w-[140px] truncate text-xs text-muted-foreground hover:text-foreground hover:underline"
              >
                {providerSummaryLabel}
              </button>
            </div>
            <p className="text-[13px] leading-5 tabular-nums text-muted-foreground">
              {dailyCost ? `${t("quota.todayCost")} ${dailyCost}` : t("home.bento.quotaIdle")}
            </p>
          </div>
        ),
        activePipeline: (
          <div data-testid="bento-widget-activePipeline" className="flex min-h-[68px] min-w-0 flex-col justify-between gap-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className={widgetTitle}>
                <Workflow className="size-4 shrink-0 text-muted-foreground" />
                {getWidgetLabel("activePipeline")}
              </div>
              <span className={cn("text-xs tabular-nums", activeTaskCount > 0 ? "text-primary-text" : "text-muted-foreground")}>
                {activeTaskCount > 0
                  ? t("home.bento.pipelineActive", { count: activeTaskCount })
                  : t("home.bento.pipelineIdle")}
              </span>
            </div>
            <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
              <button type="button" data-testid="bento-pipeline-clip-btn" onClick={onOpenQuickClip} className={shortcutStyle}>
                <Scissors className="size-3.5" />
                {t("home.bento.pipelineClipBtn")}
              </button>
              <button type="button" data-testid="bento-pipeline-obsidian-btn" onClick={onOpenObsidianSync} className={shortcutStyle}>
                <FolderSync className="size-3.5" />
                {t("home.bento.pipelineObsidianBtn")}
              </button>
              <button type="button" data-testid="bento-pipeline-tasks-btn" onClick={onOpenTaskDrawer} className={shortcutStyle}>
                <ListChecks className="size-3.5" />
                {t("home.bento.pipelineTasksBtn")}
              </button>
            </div>
          </div>
        ),
      }}
    />
  );
}
