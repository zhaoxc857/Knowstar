import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BookOpenCheck,
  Brain,
  CalendarCheck,
  CheckCircle2,
  ClipboardList,
  ExternalLink,
  FileUp,
  GraduationCap,
  Repeat,
  Sparkles,
  XCircle,
} from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { useSettings } from "@/app/useSettings";
import { MaterialImportPanel } from "@/components/MaterialImportPanel";
import { buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { useErrorText } from "@/lib/errors";
import { api, type LearningStage } from "@/lib/ipc";
import { cn } from "@/lib/utils";

const STAGES = [
  { key: "preview", icon: BookOpenCheck, color: "text-sky-500" },
  { key: "learn", icon: GraduationCap, color: "text-indigo-500" },
  { key: "practice", icon: ClipboardList, color: "text-emerald-500" },
  { key: "mistakes", icon: XCircle, color: "text-rose-500" },
  { key: "review", icon: Repeat, color: "text-amber-500" },
] as const;

function stageToTab(stage: LearningStage): string {
  return stage === "learn" ? "generate" : stage;
}

export function HomePage() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const { settings } = useSettings();
  const main = settings?.roles.main;
  const [taskError, setTaskError] = useState<string | null>(null);

  const standaloneQuery = useQuery({
    queryKey: ["materials", { onlyImplicit: true }],
    queryFn: () => api.materialList({ onlyImplicit: true }),
  });

  const todayTasksQuery = useQuery({
    queryKey: ["todayTasks"],
    queryFn: async () => (await api.homeTodayTasks()) ?? [],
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

  const recentFiles = (standaloneQuery.data ?? []).slice(0, 4);
  const todayTasks = todayTasksQuery.data ?? [];
  const completedCount = todayTasks.filter((item) => item.completed).length;

  return (
    <div className="flex flex-col gap-8">
      <section className="rounded-2xl bg-gradient-to-br from-indigo-500 to-violet-500 p-6 text-white sm:p-8">
        <div className="flex items-center gap-2 text-sm opacity-90">
          <Sparkles className="size-4" /> KnowStar
        </div>
        <h1 className="mt-2 text-2xl font-semibold sm:text-3xl">{t("home.welcome")}</h1>
        <p className="mt-2 max-w-2xl opacity-90">{t("home.subtitle")}</p>
      </section>

      <div className="grid gap-4 md:grid-cols-2">
        <Card>
          <CardHeader>
            <CardTitle className="flex items-center gap-2">
              <Brain className="size-5 text-primary" /> {t("home.setupTitle")}
            </CardTitle>
            <CardDescription>{t("home.setupDesc")}</CardDescription>
          </CardHeader>
          <CardContent className="flex flex-wrap items-center justify-between gap-3">
            {main ? (
              <>
                <span className="flex min-w-0 items-center gap-2 text-sm text-emerald-600 dark:text-emerald-400">
                  <CheckCircle2 className="size-4 shrink-0" />
                  <span className="truncate">{t("home.setupDone", { model: main.model })}</span>
                </span>
                <Link to="/playground" className={buttonVariants({ variant: "outline", size: "sm" })}>
                  {t("home.tryPlayground")}
                </Link>
              </>
            ) : (
              <Link to="/settings?tab=models" className={buttonVariants({ size: "sm" })}>
                {t("home.setupAction")}
              </Link>
            )}
          </CardContent>
        </Card>

        <Card data-testid="home-quick-import-card">
          <CardHeader>
            <div className="flex items-center justify-between gap-2">
              <CardTitle className="flex items-center gap-2">
                <FileUp className="size-5 text-primary" /> {t("home.importTitle")}
              </CardTitle>
              <Link to="/files" className={buttonVariants({ variant: "ghost", size: "sm" })}>
                {t("home.viewAllFiles")}
              </Link>
            </div>
            <CardDescription>{t("home.importDesc")}</CardDescription>
          </CardHeader>
          <CardContent className="space-y-3">
            <MaterialImportPanel courseId={null} compact />

            <div className="space-y-1.5">
              <div className="text-xs font-medium text-muted-foreground">{t("home.recentFiles")}</div>
              {standaloneQuery.error ? (
                <div
                  role="alert"
                  className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive"
                >
                  {errorText(standaloneQuery.error)}
                </div>
              ) : recentFiles.length === 0 ? (
                <p className="text-xs text-muted-foreground">{t("home.noRecentFiles")}</p>
              ) : (
                <div className="space-y-1">
                  {recentFiles.map((file) => (
                    <Link
                      key={file.id}
                      to={`/reader/${file.id}`}
                      className="flex items-center justify-between gap-2 rounded-md border border-border px-2.5 py-1.5 text-xs transition-colors hover:bg-accent/50"
                    >
                      <span className="truncate font-medium">{file.title}</span>
                      <span className="flex shrink-0 items-center gap-1.5">
                        <Badge className="uppercase text-[10px]">{file.kind}</Badge>
                        <ExternalLink className="size-3 text-muted-foreground" />
                      </span>
                    </Link>
                  ))}
                </div>
              )}
            </div>
          </CardContent>
        </Card>
      </div>

      {/* Research Hub Quick Entry */}
      <Card data-testid="home-research-hub-card">
        <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-3 py-4">
          <div className="min-w-0 space-y-1">
            <CardTitle className="flex items-center gap-2 text-base">
              <GraduationCap className="size-5 text-primary" />
              {t("home.research.title")}
            </CardTitle>
            <CardDescription>{t("home.research.desc")}</CardDescription>
          </div>
          <Link
            to="/research"
            data-testid="home-research-hub-link"
            className={buttonVariants({ variant: "outline", size: "sm" })}
          >
            <ExternalLink className="size-3.5" />
            {t("home.research.action")}
          </Link>
        </CardHeader>
      </Card>

      {/* Today's Tasks Checklist Widget */}
      <Card data-testid="home-today-tasks-card">
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <CalendarCheck className="size-5 text-primary" />
              <CardTitle>{t("home.todayTasks.title")}</CardTitle>
              {todayTasks.length > 0 && (
                <Badge className="bg-primary/10 text-primary">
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
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-dashed border-border p-4 text-xs text-muted-foreground">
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
                  className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border px-3 py-2 text-xs"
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

      <section>
        <h2 className="mb-3 text-lg font-semibold">{t("home.flowTitle")}</h2>
        <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-5">
          {STAGES.map(({ key, icon: Icon, color }, i) => (
            <Card key={key} className="p-4">
              <div className="flex items-center justify-between">
                <Icon className={`size-5 ${color}`} />
                <span className="text-xs text-muted-foreground">0{i + 1}</span>
              </div>
              <div className="mt-3 font-medium">{t(`home.stages.${key}.title`)}</div>
              <p className="mt-1 text-xs leading-5 text-muted-foreground">{t(`home.stages.${key}.desc`)}</p>
            </Card>
          ))}
        </div>
      </section>
    </div>
  );
}
