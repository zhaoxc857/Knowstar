import { useCallback, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CalendarCheck, CalendarClock, ExternalLink, ListTodo, Plus } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { SETTINGS_KEY } from "@/app/useSettings";
import { ObsidianVaultSyncModal } from "@/components/ObsidianVaultSyncModal";
import { QuickClipModal, type ClipMode } from "@/components/QuickClipModal";
import { buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { HomeBentoWidgets } from "@/features/home/HomeBentoWidgets";
import {
  HomeCommandHero,
  type OpenQuickClipOptions,
} from "@/features/home/HomeCommandHero";
import { useErrorText } from "@/lib/errors";
import { api, type DeepSeekBalanceInfo } from "@/lib/ipc";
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
        return (await api.homeDashboardSummary()) ?? null;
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
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["todayTasks"] }),
        qc.invalidateQueries({ queryKey: ["planSchedule"] }),
      ]);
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

  const primaryReviewHref = useMemo(() => {
    if (courses.length > 0) {
      return `/courses/${encodeURIComponent(courses[0].id)}?tab=review`;
    }
    if (plans.length > 0) {
      return `/plans/${encodeURIComponent(plans[0].id)}?tab=review`;
    }
    return "/review-studio";
  }, [courses, plans]);

  const primaryArtifactsHref = useMemo(() => {
    if (courses.length > 0) {
      return `/courses/${encodeURIComponent(courses[0].id)}?tab=artifacts`;
    }
    return "/review-studio";
  }, [courses]);

  const usage = usageQuery.data;
  const todayTokens = usage
    ? (usage.todayPromptTokens ?? 0) + (usage.todayCompletionTokens ?? 0)
    : 0;
  const totalRequests = usage?.totalRequests ?? 0;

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

  return (
    <div className="flex min-w-0 flex-col gap-5">
      {/* R3: p4 Centered Atmospheric Command-Stage Hero */}
      <HomeCommandHero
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

      {/* R4: p5 Optional Bento Small-Widget System */}
      <HomeBentoWidgets
        completedTodayCount={completedCount}
        totalTodayCount={todayTasks.length}
        dueReviewCardsCount={dueReviewCardsCount}
        primaryReviewHref={primaryReviewHref}
        primaryArtifactsHref={primaryArtifactsHref}
        coursesCount={coursesCount}
        materialsCount={materialsCount}
        plansCount={plansCount}
        artifactsCount={artifactsCount}
        todayTokens={todayTokens}
        totalRequests={totalRequests}
        providerSummaryLabel={providerSummaryLabel}
        activeTaskCount={activeTaskCount}
        onOpenQuickClip={() => handleOpenQuickClip({ mode: "markdown" })}
        onOpenObsidianSync={() => setObsidianSyncOpen(true)}
        onOpenTaskDrawer={() => openTaskDrawer()}
      />

      {/* Today's Study Plan Schedule Checklist */}
      <Card data-testid="home-today-tasks-card" className="min-w-0">
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <CalendarCheck className="size-5 text-primary" />
              <CardTitle>{t("home.todayTasks.title")}</CardTitle>
              {todayTasks.length > 0 && (
                <Badge className="bg-primary/15 text-primary">
                  {t("home.todayTasks.progress", {
                    done: completedCount,
                    total: todayTasks.length,
                  })}
                </Badge>
              )}
            </div>
            <Link to="/plans" className={buttonVariants({ variant: "ghost", size: "sm" })}>
              {t("home.todayTasks.managePlans")}
            </Link>
          </div>
          <CardDescription>{t("home.todayTasks.desc")}</CardDescription>
          {todayTasks.length > 0 && (
            <div className="pt-1">
              <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted/60">
                <div
                  className="h-full rounded-full bg-primary transition-all duration-300"
                  style={{ width: `${progressPct}%` }}
                />
              </div>
            </div>
          )}
        </CardHeader>
        <CardContent className="space-y-3">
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
            <div className="ks-glass-surface flex flex-wrap items-center justify-between gap-2 rounded-xl border border-dashed border-border p-4 text-xs text-muted-foreground">
              <span>{t("home.todayTasks.empty")}</span>
              <Link to="/plans" className={buttonVariants({ variant: "outline", size: "sm" })}>
                {t("home.todayTasks.emptyAction")}
              </Link>
            </div>
          ) : (
            <div className="space-y-2">
              {todayTasks.map((task) => (
                <div
                  key={task.id}
                  data-testid={`today-task-${task.id}`}
                  className="ks-glass-surface flex flex-wrap items-center justify-between gap-2 rounded-xl border px-3 py-2 text-xs"
                >
                  <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2.5">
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
                    <Badge className="bg-muted">{t(`home.stages.${task.stage}.title`)}</Badge>
                    <div className="min-w-0 flex-1">
                      <div
                        className={cn(
                          "truncate font-medium",
                          task.completed && "line-through text-muted-foreground",
                        )}
                      >
                        {task.title}
                      </div>
                      {(task.planTitle || task.kpTitle) && (
                        <div className="truncate text-[11px] text-muted-foreground">
                          {[task.planTitle, task.kpTitle].filter(Boolean).join(" · ")}
                        </div>
                      )}
                    </div>
                  </label>

                  <Link
                    to={buildPlanTaskDeepLink(task.planId, task.stage, task.kpId)}
                    className={buttonVariants({ variant: "ghost", size: "sm" })}
                  >
                    <ExternalLink className="size-3.5" />
                    {t("home.todayTasks.openStage")}
                  </Link>
                </div>
              ))}
            </div>
          )}
        </CardContent>
      </Card>

      {/* Study Plans List */}
      <Card data-testid="home-study-plans-card" className="min-w-0">
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <ListTodo className="size-5 text-primary" />
              <CardTitle>{t("plans.title")}</CardTitle>
              {plans.length > 0 && (
                <Badge className="bg-muted">{plans.length}</Badge>
              )}
            </div>
            <Link to="/plans" className={buttonVariants({ size: "sm" })}>
              <Plus className="size-4" />
              {t("plans.createTitle")}
            </Link>
          </div>
          <CardDescription>{t("plans.emptyDesc")}</CardDescription>
        </CardHeader>
        <CardContent>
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
            <div className="ks-glass-surface flex flex-wrap items-center justify-between gap-2 rounded-xl border border-dashed border-border p-4 text-xs text-muted-foreground">
              <span>{t("plans.empty")}</span>
              <Link to="/plans" className={buttonVariants({ variant: "outline", size: "sm" })}>
                {t("plans.createTitle")}
              </Link>
            </div>
          ) : (
            <div className="grid gap-3 md:grid-cols-2">
              {plans.map((plan) => {
                const linkedCourse = plan.courseId ? courseMap.get(plan.courseId) : undefined;
                return (
                  <div
                    key={plan.id}
                    data-testid={`home-plan-card-${plan.id}`}
                    className="ks-glass-surface flex min-w-0 flex-col justify-between gap-3 rounded-xl border p-4 transition-colors hover:border-primary/40"
                  >
                    <div className="space-y-1.5">
                      <div className="flex items-start justify-between gap-2">
                        <Link
                          to={`/plans/${plan.id}`}
                          className="min-w-0 flex-1 truncate text-sm font-semibold text-foreground hover:text-primary"
                        >
                          {plan.title}
                        </Link>
                        <Badge className="shrink-0 bg-muted text-[11px]">
                          {t("plans.materialCount", { count: plan.materialIds.length })}
                        </Badge>
                      </div>
                      {plan.goal && (
                        <p className="line-clamp-2 text-xs text-muted-foreground">{plan.goal}</p>
                      )}
                      <div className="flex flex-wrap items-center gap-1.5 pt-0.5 text-xs text-muted-foreground">
                        {plan.deadline ? (
                          <Badge className="gap-1">
                            <CalendarClock className="size-3" />
                            {t("plans.deadlineLabel", {
                              date: dateFmt.format(new Date(plan.deadline)),
                            })}
                          </Badge>
                        ) : (
                          <Badge className="bg-muted/70 text-muted-foreground">
                            {t("plans.noDeadline")}
                          </Badge>
                        )}
                        {linkedCourse && (
                          <Badge>{t("plans.courseLabel", { title: linkedCourse.title })}</Badge>
                        )}
                      </div>
                    </div>

                    <div className="flex items-center justify-between gap-2 pt-1">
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
        </CardContent>
      </Card>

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
