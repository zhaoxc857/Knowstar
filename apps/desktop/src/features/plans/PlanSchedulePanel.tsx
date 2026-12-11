import { useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CalendarDays, ExternalLink, Sparkles } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState } from "@/components/common";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { useErrorText } from "@/lib/errors";
import { api, type LearningStage, type PlanDailyTaskView, type StudyPlan } from "@/lib/ipc";
import { cn } from "@/lib/utils";

export interface PlanSchedulePanelProps {
  plan: StudyPlan;
}

function stageToTab(stage: LearningStage): string {
  return stage === "learn" ? "generate" : stage;
}

export function formatLocalDateYmd(d = new Date()): string {
  const year = d.getFullYear();
  const month = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

function stageBadgeClass(stage: LearningStage): string {
  switch (stage) {
    case "preview":
      return "border-sky-500/40 bg-sky-500/10 text-sky-700 dark:text-sky-300";
    case "learn":
      return "border-indigo-500/40 bg-indigo-500/10 text-indigo-700 dark:text-indigo-300";
    case "practice":
      return "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300";
    case "mistakes":
      return "border-rose-500/40 bg-rose-500/10 text-rose-700 dark:text-rose-300";
    case "review":
      return "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300";
  }
}

export function PlanSchedulePanel({ plan }: PlanSchedulePanelProps) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const [actionError, setActionError] = useState<string | null>(null);

  const scheduleQuery = useQuery({
    queryKey: ["planSchedule", { planId: plan.id }],
    queryFn: async () => (await api.planDailyTasksList(plan.id)) ?? [],
  });

  const generateMutation = useMutation({
    mutationFn: () => api.planGenerateSchedule(plan.id),
    onMutate: () => setActionError(null),
    onSuccess: async (tasks) => {
      qc.setQueryData(["planSchedule", { planId: plan.id }], tasks);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["planSchedule", { planId: plan.id }] }),
        qc.invalidateQueries({ queryKey: ["todayTasks"] }),
      ]);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const toggleMutation = useMutation({
    mutationFn: ({ taskId, completed }: { taskId: string; completed: boolean }) =>
      api.planDailyTaskUpdateStatus(taskId, completed),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["planSchedule", { planId: plan.id }] }),
        qc.invalidateQueries({ queryKey: ["todayTasks"] }),
      ]);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const tasks = useMemo(() => scheduleQuery.data ?? [], [scheduleQuery.data]);
  const todayStr = formatLocalDateYmd();

  const groupedByDate = useMemo(() => {
    const map = new Map<string, PlanDailyTaskView[]>();
    for (const item of tasks) {
      const list = map.get(item.scheduledDate) ?? [];
      list.push(item);
      map.set(item.scheduledDate, list);
    }
    return Array.from(map.entries()).sort(([a], [b]) => a.localeCompare(b));
  }, [tasks]);

  return (
    <div className="space-y-4" data-testid="plan-schedule-panel">
      <div className="ks-glass-chrome flex flex-wrap items-center justify-between gap-3 rounded-2xl border p-4">
        <div className="space-y-1">
          <h2 className="text-base font-semibold">{t("plans.schedule.title")}</h2>
          <p className="text-xs text-muted-foreground">{t("plans.schedule.desc")}</p>
          {!plan.deadline && (
            <p className="text-xs text-amber-700 dark:text-amber-300">
              {t("plans.schedule.noDeadlineHint")}
            </p>
          )}
        </div>

        <Button
          type="button"
          size="sm"
          data-testid="plan-generate-schedule-btn"
          disabled={generateMutation.isPending}
          onClick={() => generateMutation.mutate()}
        >
          <Sparkles className="size-4" />
          {generateMutation.isPending
            ? t("plans.schedule.regenerating")
            : t("plans.schedule.generate")}
        </Button>
      </div>

      {actionError && (
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive"
        >
          {actionError}
        </div>
      )}

      {scheduleQuery.isLoading ? (
        <div className="py-10 text-center text-sm text-muted-foreground">{t("common.loading")}</div>
      ) : scheduleQuery.error ? (
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive"
        >
          {errorText(scheduleQuery.error)}
        </div>
      ) : groupedByDate.length === 0 ? (
        <EmptyState
          icon={CalendarDays}
          title={t("plans.schedule.empty")}
          description={t("plans.schedule.emptyDesc")}
        />
      ) : (
        <div className="space-y-3">
          {groupedByDate.map(([dateStr, items]) => (
            <Card key={dateStr}>
              <CardHeader className="pb-2">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <CardTitle className="text-sm">{dateStr}</CardTitle>
                    {dateStr === todayStr && (
                      <Badge className="bg-primary/10 text-primary">
                        {t("plans.schedule.todayBadge")}
                      </Badge>
                    )}
                  </div>
                  <Badge className="bg-muted">
                    {t("plans.schedule.taskCount", { count: items.length })}
                  </Badge>
                </div>
              </CardHeader>
              <CardContent className="space-y-2">
                {items.map((task) => (
                  <div
                    key={task.id}
                    data-testid={`schedule-task-${task.id}`}
                    className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border px-3 py-2 text-xs"
                  >
                    <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2.5">
                      <input
                        type="checkbox"
                        checked={task.completed}
                        disabled={toggleMutation.isPending}
                        onChange={(e) =>
                          toggleMutation.mutate({
                            taskId: task.id,
                            completed: e.target.checked,
                          })
                        }
                        className="size-4 accent-primary"
                      />
                      <Badge className={stageBadgeClass(task.stage)}>
                        {t(`home.stages.${task.stage}.title`)}
                      </Badge>
                      <span
                        className={cn(
                          "truncate font-medium",
                          task.completed && "line-through text-muted-foreground",
                        )}
                      >
                        {task.title}
                      </span>
                    </label>

                    <Link
                      to={`/plans/${plan.id}?tab=${stageToTab(task.stage)}`}
                      className={buttonVariants({ variant: "ghost", size: "sm" })}
                    >
                      <ExternalLink className="size-3.5" />
                      {t("home.todayTasks.openStage")}
                    </Link>
                  </div>
                ))}
              </CardContent>
            </Card>
          ))}
        </div>
      )}
    </div>
  );
}
