import { useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CalendarCheck, CalendarClock, ExternalLink, ListTodo, Plus } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { useErrorText } from "@/lib/errors";
import { api, type LearningStage } from "@/lib/ipc";
import { cn } from "@/lib/utils";

function stageToTab(stage: LearningStage): string {
  return stage === "learn" ? "generate" : stage;
}

export function formatLocalDateYmd(d = new Date()): string {
  const year = d.getFullYear();
  const month = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

export function HomePage() {
  const { t, i18n } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const [taskError, setTaskError] = useState<string | null>(null);

  const plansQuery = useQuery({
    queryKey: ["plans"],
    queryFn: async () => (await api.planList()) ?? [],
  });

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: async () => (await api.courseList(false)) ?? [],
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

  const plans = plansQuery.data ?? [];
  const courses = useMemo(() => coursesQuery.data ?? [], [coursesQuery.data]);
  const courseMap = useMemo(() => new Map(courses.map((c) => [c.id, c])), [courses]);
  const todayTasks = todayTasksQuery.data ?? [];
  const completedCount = todayTasks.filter((item) => item.completed).length;
  const progressPct =
    todayTasks.length > 0 ? Math.round((completedCount / todayTasks.length) * 100) : 0;
  const dateFmt = useMemo(
    () => new Intl.DateTimeFormat(i18n.language, { dateStyle: "medium", timeZone: "UTC" }),
    [i18n.language],
  );

  return (
    <div className="flex flex-col gap-5">
      {/* Today's Study Plan Schedule Checklist */}
      <Card data-testid="home-today-tasks-card">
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
                    to={`/plans/${task.planId}?tab=${stageToTab(task.stage)}`}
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
      <Card data-testid="home-study-plans-card">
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
                    className="ks-glass-surface flex flex-col justify-between gap-3 rounded-xl border p-4 transition-colors hover:border-primary/40"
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
    </div>
  );
}
