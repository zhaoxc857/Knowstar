import { StudyLabel } from "@/components/StudyLabel";
import { useCallback, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CalendarCheck, CalendarClock, ExternalLink, ListTodo, Plus } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { SETTINGS_KEY } from "@/app/useSettings";
import { ObsidianVaultSyncModal } from "@/components/ObsidianVaultSyncModal";
import { QuickClipModal, type ClipMode } from "@/components/QuickClipModal";
import { buttonVariants } from "@/components/ui/button";
import { HomeBentoWidgets } from "@/features/home/HomeBentoWidgets";
import { HomeResume } from "./HomeResume";
import { usePanelOpen } from "@/lib/usePanelOpen";
import {
  HomeCommandHero,
  type OpenQuickClipOptions,
} from "@/features/home/HomeCommandHero";
import { todayPrice } from "@/lib/cost";
import { useErrorText } from "@/lib/errors";
import { api, type DeepSeekBalanceInfo } from "@/lib/ipc";
import { invalidateAfterPlanMutation, invalidateHomeDashboard } from "@/lib/learningCacheSync";
import { buildPlanTaskDeepLink, formatLocalDateYmd } from "@/lib/learningNavigation";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

export { formatLocalDateYmd };

function startOfTodayLocalMs(): number {
  const now = new Date();
  return new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
}

function pickPrimaryDeepSeekBalance(
  infos: DeepSeekBalanceInfo[] | undefined,
): DeepSeekBalanceInfo | null {
  if (!infos || infos.length === 0) return null;
  return infos.find((b) => b.currency === "CNY") ?? infos[0];
}

interface QuickClipDialogState {
  open: boolean;
  mode: ClipMode;
  url: string;
  courseId: string | null;
}

export function HomePage() {
  const { t, i18n } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const openTaskDrawer = useTaskDrawerStore((s) => s.openDrawer);
  const [simple, setSimple] = usePanelOpen("home.simple");

  const [taskError, setTaskError] = useState<string | null>(null);
  const [obsidianSyncOpen, setObsidianSyncOpen] = useState(false);
  const [quickClipState, setQuickClipState] = useState<QuickClipDialogState>({
    open: false,
    mode: "markdown",
    url: "",
    courseId: null,
  });

  const handleOpenQuickClip = useCallback((options?: OpenQuickClipOptions) => {
    const nextUrl = options?.url?.trim() ?? "";
    const nextMode: ClipMode = options?.mode ?? (nextUrl ? "url" : "markdown");
    setQuickClipState({
      open: true,
      mode: nextMode,
      url: nextUrl,
      courseId: options?.courseId ?? null,
    });
  }, []);

  const handleCloseQuickClip = useCallback(() => {
    setQuickClipState((prev) => ({ ...prev, open: false }));
  }, []);

  const summaryQuery = useQuery({
    queryKey: ["homeDashboardSummary"],
    queryFn: async () => {
      try {
        const snapshot = await api.homeDashboardSummary();
        return snapshot && Array.isArray(snapshot.recentMaterials) && Array.isArray(snapshot.recentArtifacts)
          ? snapshot : null;
      } catch {
        return null;
      }
    },
    retry: false,
  });

  // Safe graceful fallback when legacy test mocks only stub individual list commands.
  const needsLegacyFallback = summaryQuery.isFetched && summaryQuery.data === null;

  const plansQuery = useQuery({
    queryKey: ["plans"],
    queryFn: async () => (await api.planList()) ?? [],
  });

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: async () => (await api.courseList(false)) ?? [],
  });

  const materialsQuery = useQuery({
    queryKey: ["materials", "all"],
    queryFn: async () => (await api.materialList()) ?? [],
    enabled: needsLegacyFallback,
  });

  const artifactsQuery = useQuery({
    queryKey: ["artifacts", "all"],
    queryFn: async () => (await api.artifactsList()) ?? [],
    enabled: needsLegacyFallback,
  });

  const tasksQuery = useQuery({
    queryKey: ["tasks"],
    queryFn: async () => (await api.taskList()) ?? [],
    enabled: needsLegacyFallback,
  });

  const settingsQuery = useQuery({
    queryKey: SETTINGS_KEY,
    queryFn: async () => (await api.settingsGet()) ?? null,
  });

  const providersQuery = useQuery({
    queryKey: ["providers"],
    queryFn: async () => (await api.providersList()) ?? [],
    staleTime: 30_000,
    retry: false,
  });

  const deepseekProvider = useMemo(
    () =>
      (providersQuery.data ?? []).find(
        (p) => p.kind === "deepseek" && p.hasKey,
      ),
    [providersQuery.data],
  );

  const balanceQuery = useQuery({
    queryKey: ["providerBalance", deepseekProvider?.id],
    queryFn: async () => (await api.providerBalance(deepseekProvider!.id)) ?? null,
    enabled: Boolean(deepseekProvider?.id),
    staleTime: 60_000,
    retry: false,
  });

  const usageQuery = useQuery({
    queryKey: ["usageSummary"],
    queryFn: async () => (await api.usageSummary(startOfTodayLocalMs())) ?? null,
    staleTime: 15_000,
    retry: false,
  });

  const zh = i18n.language.startsWith("zh");
  const todayStr = formatLocalDateYmd();
  const todayTasksQuery = useQuery({
    queryKey: ["todayTasks", todayStr],
    queryFn: async () => (await api.homeTodayTasks(todayStr)) ?? [],
  });

  const toggleTaskMutation = useMutation({
    mutationFn: ({ taskId, completed }: { taskId: string; completed: boolean }) =>
      api.planDailyTaskUpdateStatus(taskId, completed),
    onMutate: () => setTaskError(null),
    onSuccess: async () => {
      setTaskError(null);
      await invalidateAfterPlanMutation(qc);
    },
    onError: (err) => setTaskError(errorText(err)),
  });

  const summary = summaryQuery.data ?? null;
  const plans = useMemo(() => plansQuery.data ?? [], [plansQuery.data]);
  const courses = useMemo(() => coursesQuery.data ?? [], [coursesQuery.data]);
  const materials = useMemo(
    () => (summary ? summary.recentMaterials : (materialsQuery.data ?? [])),
    [materialsQuery.data, summary],
  );
  const artifacts = useMemo(
    () => (summary ? summary.recentArtifacts : (artifactsQuery.data ?? [])),
    [artifactsQuery.data, summary],
  );
  const courseMap = useMemo(() => new Map(courses.map((c) => [c.id, c])), [courses]);
  const todayTasks = todayTasksQuery.data ?? [];
  const [showTasks, setShowTasks] = useState(false);
  const [showPlans, setShowPlans] = useState(false);
  const completedCount = todayTasks.filter((item) => item.completed).length;
  const progressPct =
    todayTasks.length > 0 ? Math.round((completedCount / todayTasks.length) * 100) : 0;

  const main = settingsQuery.data?.roles?.main;
  const plan = providersQuery.data?.find((p) => p.kind === "chatgpt" && p.id === main?.providerId);
  const activeMainModel = plan?.models.find((m) => m.id === main?.model)?.displayName || main?.model?.trim() || null;

  const activeTaskCount = useMemo(() => {
    if (summary) {
      return summary.activeTasksCount;
    }
    return (tasksQuery.data ?? []).filter(
      (task) =>
        task.status === "running" ||
        task.status === "paused" ||
        task.status === "queued" ||
        task.status === "awaiting_approval",
    ).length;
  }, [summary, tasksQuery.data]);

  const coursesCount = summary ? summary.coursesCount : courses.length;
  const materialsCount = summary ? summary.materialsCount : materials.length;
  const plansCount = summary ? summary.plansCount : plans.length;
  const artifactsCount = summary ? summary.artifactsCount : artifacts.length;
  const dueReviewCardsCount = summary?.dueReviewCardsCount ?? 0;

  // A global count can include another course or an imported standalone file.
  // Only fetch the first due card on demand, keeping the initial dashboard cheap.
  async function resolveDueReview() {
    if (summary?.firstDueMaterialId) {
      return `/files?tab=review&materialId=${encodeURIComponent(summary.firstDueMaterialId)}`;
    }
    if (summary?.firstDueCourseId) {
      const courseId = encodeURIComponent(summary.firstDueCourseId);
      return summary.firstDueStandalone === true
        ? `/files?tab=review&courseId=${courseId}`
        : `/courses/${courseId}?tab=review`;
    }
    if (summary?.firstDueStandalone === true) return "/review-studio";
    const due = await api.reviewDueCards({ limit: 1 });
    if (!due) {
      if (courses.length) return `/courses/${encodeURIComponent(courses[0].id)}?tab=review`;
      if (plans.length) return buildPlanTaskDeepLink(plans[0].id, "review");
      return "/review-studio";
    }
    const card = due[0];
    if (!card) {
      await invalidateHomeDashboard(qc);
      return null;
    }
    const courseHref = `/courses/${encodeURIComponent(card.courseId)}?tab=review`;
    if (courseMap.has(card.courseId)) return courseHref;

    const files = await api.materialList({ courseId: card.courseId, onlyImplicit: true });
    if (!files.length) return courseHref;
    // A legacy card may have no reliable source. Confirm it in the scoped queue.
    if (files.length === 1) {
      const materialId = files[0].id;
      const scoped = await api.reviewDueCards({ materialId, limit: 1 });
      if (scoped[0]?.id === card.id) return `/files?materialId=${encodeURIComponent(materialId)}&tab=review`;
    }
    return "/files";
  }

  const primaryArtifactsHref = useMemo(() => {
    if (courses.length > 0) {
      return `/courses/${encodeURIComponent(courses[0].id)}?tab=artifacts`;
    }
    return "/review-studio";
  }, [courses]);

  const usage = usageQuery.data;
  const dailyCost = usage?.todayRequests === 0 && usage.todayCostCny === 0 ? null : todayPrice(usage);

  const providerSummaryLabel = useMemo(() => {
    const primaryBal = pickPrimaryDeepSeekBalance(balanceQuery.data?.balanceInfos);
    if (deepseekProvider && primaryBal) {
      const sym =
        primaryBal.currency === "CNY"
          ? "¥"
          : primaryBal.currency === "USD"
            ? "$"
            : `${primaryBal.currency} `;
      return `${deepseekProvider.name} · ${sym}${primaryBal.totalBalance}`;
    }
    if (activeMainModel) {
      return activeMainModel;
    }
    const readyProvider = (providersQuery.data ?? []).find(
      (p) => p.hasKey || p.kind === "local",
    );
    if (readyProvider) {
      return readyProvider.name;
    }
    return t("common.none");
  }, [activeMainModel, balanceQuery.data?.balanceInfos, deepseekProvider, providersQuery.data, t]);

  const dateFmt = useMemo(
    () => new Intl.DateTimeFormat(i18n.language, { dateStyle: "medium", timeZone: "UTC" }),
    [i18n.language],
  );

  const hero = (
    <HomeCommandHero
      simple={simple}
      courses={courses}
      materials={materials}
      plans={plans}
      artifacts={artifacts}
      completedTodayCount={completedCount}
      totalTodayCount={todayTasks.length}
      activeMainModel={activeMainModel}
      plan={plan}
      onOpenQuickClip={handleOpenQuickClip}
    />
  );

  const todayTasksCard = (
    <section data-testid="home-today-tasks-card" className="min-w-0 space-y-2">
      <header className="space-y-1">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <CalendarCheck className="size-[18px] text-muted-foreground" />
            <h2 className="font-semibold">{t("home.todayTasks.title")}</h2>
            {todayTasks.length > 0 && (
              <span className="text-xs text-muted-foreground tabular-nums">
                {t("home.todayTasks.progress", {
                  done: completedCount,
                  total: todayTasks.length,
                })}
              </span>
            )}
          </div>
          <Link to="/plans" className={buttonVariants({ variant: "ghost", size: "sm" })}>
            {t("home.todayTasks.managePlans")}
          </Link>
        </div>
        {todayTasks.length > 0 && (
          <div className="pt-1">
            <div className="h-1 w-full overflow-hidden rounded-full bg-foreground/6">
              <div
                className="h-full rounded-full bg-primary/55 motion-safe:transition-[width] motion-safe:duration-300"
                style={{ width: `${progressPct}%` }}
              />
            </div>
          </div>
        )}
      </header>
      <div className="space-y-3">
        {taskError && (
          <div
            role="alert"
            data-testid="home-today-tasks-error"
            className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
          >
            {taskError}
          </div>
        )}
        {todayTasksQuery.isLoading ? (
          <div className="py-4 text-xs text-muted-foreground">{t("common.loading")}</div>
        ) : todayTasksQuery.error ? (
          <div
            role="alert"
            className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
          >
            {errorText(todayTasksQuery.error)}
          </div>
        ) : todayTasks.length === 0 ? (
          <p className="ks-hint">{t("home.todayTasks.empty")}</p>
        ) : (
          <div className="space-y-1">
            {(showTasks ? todayTasks : todayTasks.slice(0, 4)).map((task) => (
              <div
                key={task.id}
                data-testid={`today-task-${task.id}`}
                className="flex flex-wrap items-center justify-between gap-2 rounded-xl px-2 py-2 text-sm transition-colors hover:bg-card/60 focus-within:bg-card/60"
              >
                <label className="flex min-w-0 grow basis-52 cursor-pointer items-center gap-2.5">
                  <input
                    type="checkbox"
                    checked={task.completed}
                    disabled={toggleTaskMutation.isPending}
                    onChange={(e) =>
                      toggleTaskMutation.mutate({
                        taskId: task.id,
                        completed: e.target.checked,
                      })
                    }
                    className="size-4 accent-primary"
                  />
                  <span className="rounded-md bg-primary/6 px-2 py-1 text-xs text-primary-text">
                    {t(`home.stages.${task.stage}.title`)}
                  </span>
                  <div className="min-w-0 flex-1">
                    <div
                      className={cn(
                        "truncate font-medium",
                        task.completed && "line-through text-muted-foreground",
                      )}
                    >
                      <StudyLabel text={task.title} />
                    </div>
                    <div className="text-xs text-muted-foreground empty:hidden">
                      {[
                        task.minutes != null && `${task.minutes} ${zh ? "分钟" : "min"}`,
                        task.locked && (zh ? "已锁定" : "Locked"),
                        task.sourcePlanIds && task.sourcePlanIds.length > 1 &&
                          `${task.sourcePlanIds.length} ${zh ? "份计划" : "plans"}`,
                        !task.completed && task.scheduledDate < todayStr && (zh ? "逾期" : "Overdue"),
                      ].filter(Boolean).join(" · ")}
                    </div>
                    {(task.planTitle || task.kpTitle) && (
                      <div className="truncate text-xs text-muted-foreground">
                        <StudyLabel text={[task.planTitle, task.kpTitle].filter(Boolean).join(" · ")} />
                      </div>
                    )}
                  </div>
                </label>

                <Link
                  to={buildPlanTaskDeepLink(task.planId, task.stage, task.kpId)}
                  className={cn(buttonVariants({ variant: "ghost", size: "sm" }), "ml-auto")}
                >
                  <ExternalLink className="size-3.5" />
                  {t("home.todayTasks.openStage")}
                </Link>
              </div>
            ))}
          </div>
        )}
      </div>
      {todayTasks.length > 4 && (
        <button
          type="button"
          aria-expanded={showTasks}
          onClick={() => setShowTasks(!showTasks)}
          className="min-h-8 rounded-lg px-2 text-sm font-medium text-primary-text hover:bg-primary/5"
        >
          {showTasks ? t("layout.showLess") : t("layout.showAll", { count: todayTasks.length })}
        </button>
      )}
    </section>
  );

  const studyPlansCard = (
    <section data-testid="home-study-plans-card" className="@container/plans min-w-0 space-y-2">
      <header className="space-y-1">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <ListTodo className="size-[18px] text-muted-foreground" />
            <h2 className="font-semibold">{t("plans.title")}</h2>
            {plans.length > 0 && (
              <span className="text-xs text-muted-foreground tabular-nums">{plans.length}</span>
            )}
          </div>
          <Link to="/plans" className={buttonVariants({ variant: "ghost", size: "sm" })}>
            <Plus className="size-4" />
            {t("plans.createTitle")}
          </Link>
        </div>
      </header>
      <div>
        {plansQuery.isLoading ? (
          <div className="py-4 text-xs text-muted-foreground">{t("common.loading")}</div>
        ) : plansQuery.error ? (
          <div
            role="alert"
            className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
          >
            {errorText(plansQuery.error)}
          </div>
        ) : plans.length === 0 ? (
          <p className="ks-hint">{t("plans.emptyDesc")}</p>
        ) : (
          <div className="grid gap-2">
            {(showPlans ? plans : plans.slice(0, 2)).map((plan) => {
              const linkedCourse = plan.courseId ? courseMap.get(plan.courseId) : undefined;
              return (
                <div
                  key={plan.id}
                  data-testid={`home-plan-card-${plan.id}`}
                  className="flex min-w-0 flex-col justify-between gap-1.5 rounded-xl border border-foreground/8 bg-card/45 px-3 py-2.5 transition-colors hover:border-primary/20 hover:bg-card/75"
                >
                  <div className="space-y-1.5">
                    <div className="flex items-start justify-between gap-2">
                      <Link
                        to={`/plans/${plan.id}`}
                        className="min-w-0 flex-1 truncate text-sm font-semibold text-foreground hover:text-primary-text"
                      >
                        <StudyLabel text={plan.title} />
                      </Link>
                      <span className="shrink-0 text-xs text-muted-foreground">
                        {t("plans.materialCount", { count: plan.materialIds.length })}
                      </span>
                    </div>
                    {plan.goal && (
                      <p title={plan.goal} className="truncate text-xs text-muted-foreground"><StudyLabel text={plan.goal} /></p>
                    )}
                    <div className="flex flex-wrap items-center gap-x-4 gap-y-1 pt-0.5 text-xs break-words text-muted-foreground">
                      {plan.deadline ? (
                        <span className="inline-flex items-center gap-1">
                          <CalendarClock className="size-3" />
                          {t("plans.deadlineLabel", {
                            date: dateFmt.format(new Date(plan.deadline)),
                          })}
                        </span>
                      ) : (
                        <span>
                          {t("plans.noDeadline")}
                        </span>
                      )}
                      {linkedCourse && (
                        <span title={linkedCourse.title} className="truncate"><StudyLabel text={t("plans.courseLabel", { title: linkedCourse.title })} /></span>
                      )}
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <Link
                      to={`/plans/${plan.id}`}
                      className={buttonVariants({ variant: "outline", size: "sm" })}
                    >
                      {t("common.open")}
                    </Link>
                    <Link
                      to={`/plans/${plan.id}?tab=schedule`}
                      className={buttonVariants({ variant: "ghost", size: "sm" })}
                    >
                      <CalendarClock className="size-3.5" />
                      {t("plans.schedule.title")}
                    </Link>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>
      {plans.length > 2 && (
        <button
          type="button"
          aria-expanded={showPlans}
          onClick={() => setShowPlans(!showPlans)}
          className="min-h-8 rounded-lg px-2 text-sm font-medium text-primary-text hover:bg-primary/5"
        >
          {showPlans ? t("layout.showLess") : t("layout.showAll", { count: plans.length })}
        </button>
      )}
    </section>
  );

  return (
    <div className="min-w-0">
      <HomeBentoWidgets
        simple={simple}
        onToggleSimple={() => setSimple(!simple)}
        hero={hero}
        resume={<HomeResume courses={courses} materials={materials} plans={plans} tasks={todayTasks} studyFocus={summary?.studyFocus}
          loaded={!!summary || (needsLegacyFallback && materialsQuery.isFetched)} />}
        idle={{
          todayPulse: todayTasks.length === 0 && !dueReviewCardsCount,
          studyPlans: plans.length === 0 && !plansQuery.isError,
          modelQuota: !usageQuery.isError && (!usage || (usage.todayRequests === 0 && usage.todayCostCny === 0)),
          libraryTelemetry: coursesCount + materialsCount + plansCount + artifactsCount === 0,
        }}
        todayTasks={todayTasksCard}
        studyPlans={studyPlansCard}
        completedTodayCount={completedCount}
        totalTodayCount={todayTasks.length}
        dueReviewCardsCount={dueReviewCardsCount}
        resolveDueReview={resolveDueReview}
        primaryArtifactsHref={primaryArtifactsHref}
        coursesCount={coursesCount}
        materialsCount={materialsCount}
        plansCount={plansCount}
        artifactsCount={artifactsCount}
        dailyCost={dailyCost}
        providerSummaryLabel={providerSummaryLabel}
        activeTaskCount={activeTaskCount}
        onOpenQuickClip={() => handleOpenQuickClip({ mode: "markdown" })}
        onOpenObsidianSync={() => setObsidianSyncOpen(true)}
        onOpenTaskDrawer={() => openTaskDrawer()}
      />

      {/* Modals for Web Quick Clip & Obsidian Vault Sync */}
      <QuickClipModal
        isOpen={quickClipState.open}
        onClose={handleCloseQuickClip}
        courseId={quickClipState.courseId}
        initialMode={quickClipState.mode}
        initialUrl={quickClipState.url}
      />

      <ObsidianVaultSyncModal
        isOpen={obsidianSyncOpen}
        onClose={() => setObsidianSyncOpen(false)}
      />
    </div>
  );
}
