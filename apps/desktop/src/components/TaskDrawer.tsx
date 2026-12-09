import { useEffect, useState } from "react";
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  CheckCircle2,
  Clock,
  ExternalLink,
  ListChecks,
  Loader2,
  Play,
  RotateCcw,
  Square,
  X,
  XCircle,
} from "lucide-react";
import { useNavigate } from "react-router";
import { useTranslation } from "react-i18next";
import { Badge } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type TaskDetailView,
  type TaskEvent,
  type TaskStatus,
  type TaskStepStatus,
  type TaskView,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

function upsertTaskInList(list: TaskView[] | undefined, next: TaskView): TaskView[] {
  const prev = list ?? [];
  const idx = prev.findIndex((t) => t.id === next.id);
  if (idx === -1) return [next, ...prev];
  const copy = [...prev];
  copy[idx] = next;
  return copy;
}

function invalidateOutputsForTask(qc: QueryClient) {
  void qc.invalidateQueries({ queryKey: ["knowledgePoints"] });
  void qc.invalidateQueries({ queryKey: ["artifacts"] });
  void qc.invalidateQueries({ queryKey: ["researchArtifacts"] });
  void qc.invalidateQueries({ queryKey: ["researchPapers"] });
  void qc.invalidateQueries({ queryKey: ["researchPaper"] });
  void qc.invalidateQueries({ queryKey: ["researchPaperByMaterial"] });
  void qc.invalidateQueries({ queryKey: ["questions"] });
  void qc.invalidateQueries({ queryKey: ["prereqCheck"] });
  void qc.invalidateQueries({ queryKey: ["attempts"] });
  void qc.invalidateQueries({ queryKey: ["mistakes"] });
  void qc.invalidateQueries({ queryKey: ["reviewDueCards"] });
  void qc.invalidateQueries({ queryKey: ["flashcards"] });
  void qc.invalidateQueries({ queryKey: ["knowledgeGraph"] });
  void qc.invalidateQueries({ queryKey: ["planSchedule"] });
  void qc.invalidateQueries({ queryKey: ["todayTasks"] });
  void qc.invalidateQueries({ queryKey: ["usageSummary"] });
  void qc.invalidateQueries({ queryKey: ["providerBalance"] });
}

/**
 * Streams a `Channel<TaskEvent>` event into React Query caches (`["tasks"]`, `["task", id]`).
 */
export function applyTaskEventToCache(qc: QueryClient, ev: TaskEvent): void {
  if (ev.type === "started") {
    qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, ev.task));
    qc.setQueryData<TaskDetailView>(["task", ev.task.id], (old) =>
      old ? { ...old, task: ev.task } : old,
    );
    return;
  }

  if (ev.type === "completed" || ev.type === "failed" || ev.type === "cancelled") {
    qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, ev.task));
    qc.setQueryData<TaskDetailView>(["task", ev.task.id], (old) =>
      old ? { ...old, task: ev.task } : old,
    );
    void qc.invalidateQueries({ queryKey: ["task", ev.task.id] });
    if (ev.type === "completed") {
      invalidateOutputsForTask(qc);
    }
    return;
  }

  if (ev.type === "step_started" || ev.type === "step_completed") {
    const pct =
      ev.totalSteps > 0 ? Math.round((ev.completedSteps / ev.totalSteps) * 100) : 0;

    qc.setQueryData<TaskView[]>(["tasks"], (old) => {
      if (!old) return old;
      return old.map((t) =>
        t.id === ev.taskId
          ? {
              ...t,
              status: "running",
              completedSteps: ev.completedSteps,
              totalSteps: ev.totalSteps,
              progressPct: pct,
            }
          : t,
      );
    });

    qc.setQueryData<TaskDetailView>(["task", ev.taskId], (old) => {
      if (!old) return old;
      const stepStatus: TaskStepStatus =
        ev.type === "step_started" ? "running" : "completed";
      const nowMs = Date.now();
      return {
        task: {
          ...old.task,
          status: "running",
          completedSteps: ev.completedSteps,
          totalSteps: ev.totalSteps,
          progressPct: pct,
          updatedAt: nowMs,
        },
        steps: old.steps.map((s) =>
          s.id === ev.stepId ? { ...s, status: stepStatus, updatedAt: nowMs } : s,
        ),
      };
    });
    void qc.invalidateQueries({ queryKey: ["task", ev.taskId] });
    if (ev.type === "step_completed") {
      void qc.invalidateQueries({ queryKey: ["tasks"] });
      void qc.invalidateQueries({ queryKey: ["usageSummary"] });
    }
    return;
  }

  if (ev.type === "step_failed") {
    qc.setQueryData<TaskDetailView>(["task", ev.taskId], (old) => {
      if (!old) return old;
      return {
        ...old,
        steps: old.steps.map((s) =>
          s.id === ev.stepId
            ? {
                ...s,
                status: "failed",
                errorCode: ev.code,
                errorMessage: ev.message,
              }
            : s,
        ),
      };
    });
  }
}

export function useTaskEventsListener(): void {
  const qc = useQueryClient();

  useEffect(() => {
    if (
      typeof window === "undefined" ||
      !("__TAURI_INTERNALS__" in window) ||
      !("__TAURI_EVENT_PLUGIN_INTERNALS__" in window)
    ) {
      return;
    }

    let unlisten: (() => void) | null = null;
    let disposed = false;

    listen<TaskView>("task://updated", (event) => {
      const task = event.payload;
      if (!task) return;
      qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, task));
      qc.setQueryData<TaskDetailView>(["task", task.id], (old) =>
        old ? { ...old, task } : old,
      );
      void qc.invalidateQueries({ queryKey: ["task", task.id] });
      if (task.status === "completed") {
        invalidateOutputsForTask(qc);
      }
    })
      .then((fn) => {
        if (disposed) {
          void Promise.resolve(fn()).catch(() => {});
        } else {
          unlisten = fn;
        }
      })
      .catch(() => {
        // Ignore if event listener unavailable in test environment
      });

    return () => {
      disposed = true;
      if (unlisten) {
        try {
          void Promise.resolve(unlisten()).catch(() => {});
        } catch {
          // Ignore unregister errors in mocked Tauri environments
        }
      }
    };
  }, [qc]);
}

function statusBadgeClass(status: TaskStatus | TaskStepStatus): string {
  switch (status) {
    case "running":
      return "border-blue-500/40 bg-blue-500/10 text-blue-700 dark:text-blue-300";
    case "paused":
    case "awaiting_approval":
      return "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300";
    case "completed":
      return "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300";
    case "failed":
      return "border-destructive/40 bg-destructive/10 text-destructive";
    case "cancelled":
    case "skipped":
      return "bg-muted text-muted-foreground";
    default:
      return "bg-muted text-foreground";
  }
}

function StatusIcon({ status }: { status: TaskStatus | TaskStepStatus }) {
  if (status === "running") return <Loader2 className="size-3.5 animate-spin text-blue-500" />;
  if (status === "completed") return <CheckCircle2 className="size-3.5 text-emerald-500" />;
  if (status === "failed") return <XCircle className="size-3.5 text-destructive" />;
  if (status === "paused" || status === "awaiting_approval") {
    return <AlertTriangle className="size-3.5 text-amber-500" />;
  }
  return <Clock className="size-3.5 text-muted-foreground" />;
}

export function TaskDrawer() {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const navigate = useNavigate();
  const qc = useQueryClient();

  const { isOpen, selectedTaskId, closeDrawer, selectTask } = useTaskDrawerStore();
  const [actionError, setActionError] = useState<string | null>(null);
  const [busyTaskId, setBusyTaskId] = useState<string | null>(null);
  const [nowTick, setNowTick] = useState<number>(() => Date.now());

  useTaskEventsListener();

  const tasksQuery = useQuery({
    queryKey: ["tasks"],
    queryFn: async () => (await api.taskList()) ?? [],
  });

  const tasks = tasksQuery.data ?? [];
  const activeTaskId =
    selectedTaskId && tasks.some((item) => item.id === selectedTaskId)
      ? selectedTaskId
      : tasks[0]?.id ?? null;

  const detailQuery = useQuery({
    queryKey: ["task", activeTaskId],
    queryFn: () => api.taskGet(activeTaskId!),
    enabled: Boolean(isOpen && activeTaskId),
  });

  useEffect(() => {
    if (!isOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeDrawer();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [closeDrawer, isOpen]);

  const selectedDetail = detailQuery.data ?? null;
  const selectedTask =
    selectedDetail?.task ?? tasks.find((item) => item.id === activeTaskId) ?? null;

  const hasRunningStep = Boolean(
    isOpen &&
      selectedTask?.status === "running" &&
      selectedDetail?.steps.some((s) => s.status === "running"),
  );

  useEffect(() => {
    if (!hasRunningStep) return;
    setNowTick(Date.now());
    const id = window.setInterval(() => setNowTick(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [hasRunningStep]);

  if (!isOpen) return null;

  const handleResume = async (taskId: string) => {
    setBusyTaskId(taskId);
    setActionError(null);
    try {
      const updated = await api.taskResume(taskId, (ev) => applyTaskEventToCache(qc, ev));
      if (updated) {
        qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, updated));
      }
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["tasks"] }),
        qc.invalidateQueries({ queryKey: ["task", taskId] }),
      ]);
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setBusyTaskId(null);
    }
  };

  const handleRetryFailed = async (taskId: string) => {
    setBusyTaskId(taskId);
    setActionError(null);
    try {
      const updated = await api.taskRetryFailed(taskId, (ev) =>
        applyTaskEventToCache(qc, ev),
      );
      if (updated) {
        qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, updated));
      }
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["tasks"] }),
        qc.invalidateQueries({ queryKey: ["task", taskId] }),
      ]);
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setBusyTaskId(null);
    }
  };

  const handleCancel = async (taskId: string) => {
    setBusyTaskId(taskId);
    setActionError(null);
    try {
      const updated = await api.taskCancel(taskId);
      if (updated) {
        qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, updated));
      }
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["tasks"] }),
        qc.invalidateQueries({ queryKey: ["task", taskId] }),
      ]);
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setBusyTaskId(null);
    }
  };

  const handleOpenArtifact = (artifactId: string) => {
    closeDrawer();
    navigate(`/artifacts/${artifactId}`);
  };

  return (
    <div
      className="fixed inset-0 z-50 flex justify-end bg-black/40"
      data-testid="task-drawer-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget) closeDrawer();
      }}
    >
      <aside
        role="dialog"
        aria-label={t("tasks.drawerTitle")}
        data-testid="task-drawer"
        className="flex h-full w-full max-w-2xl flex-col border-l border-border bg-background shadow-2xl"
      >
        <header className="flex items-center justify-between border-b border-border bg-card px-5 py-3.5">
          <div className="flex items-center gap-2">
            <ListChecks className="size-5 text-primary" />
            <h2 className="text-base font-semibold">{t("tasks.drawerTitle")}</h2>
            <Badge className="bg-muted">{tasks.length}</Badge>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("common.close")}
            onClick={closeDrawer}
          >
            <X className="size-4" />
          </Button>
        </header>

        {actionError && (
          <div
            role="alert"
            className="mx-5 mt-3 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
          >
            {actionError}
          </div>
        )}

        <div className="flex min-h-0 flex-1 flex-col md:flex-row">
          <div className="max-h-64 overflow-y-auto border-b border-border p-3 md:max-h-none md:w-64 md:shrink-0 md:border-r md:border-b-0">
            {tasksQuery.isLoading ? (
              <div className="py-8 text-center text-xs text-muted-foreground">
                {t("common.loading")}
              </div>
            ) : tasks.length === 0 ? (
              <div
                data-testid="tasks-empty"
                className="py-8 text-center text-xs text-muted-foreground"
              >
                {t("tasks.empty")}
              </div>
            ) : (
              <div className="space-y-2">
                {tasks.map((task) => {
                  const isSelected = task.id === activeTaskId;
                  return (
                    <button
                      key={task.id}
                      type="button"
                      data-testid={`task-item-${task.id}`}
                      onClick={() => selectTask(task.id)}
                      className={cn(
                        "w-full rounded-lg border p-2.5 text-left transition-colors",
                        isSelected
                          ? "border-primary bg-primary/10"
                          : "border-border bg-card hover:bg-accent/50",
                      )}
                    >
                      <div className="flex items-start justify-between gap-1.5">
                        <span className="line-clamp-2 text-xs font-medium text-foreground">
                          {task.title}
                        </span>
                        <StatusIcon status={task.status} />
                      </div>
                      <div className="mt-1.5 flex items-center justify-between text-[11px] text-muted-foreground">
                        <Badge className={cn("text-[10px]", statusBadgeClass(task.status))}>
                          {t(`tasks.status.${task.status}`)}
                        </Badge>
                        <span>
                          {task.completedSteps}/{task.totalSteps} ({Math.round(task.progressPct)}%)
                        </span>
                      </div>
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          <div className="min-h-0 flex-1 overflow-y-auto p-5">
            {!selectedTask ? (
              <div className="py-12 text-center text-xs text-muted-foreground">
                {t("tasks.selectPrompt")}
              </div>
            ) : (
              <div className="space-y-4">
                <div className="space-y-2">
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div>
                      <h3 className="text-base font-semibold">{selectedTask.title}</h3>
                      {selectedTask.skillId && (
                        <div className="text-xs text-muted-foreground">
                          {selectedTask.skillId}
                        </div>
                      )}
                    </div>
                    <Badge className={statusBadgeClass(selectedTask.status)}>
                      {t(`tasks.status.${selectedTask.status}`)}
                    </Badge>
                  </div>

                  <div className="space-y-1">
                    <div className="flex justify-between text-xs text-muted-foreground">
                      <span>
                        {t("tasks.stepProgress", {
                          done: selectedTask.completedSteps,
                          total: selectedTask.totalSteps,
                        })}
                      </span>
                      <span>{Math.round(selectedTask.progressPct)}%</span>
                    </div>
                    <div className="h-2 w-full overflow-hidden rounded-full bg-muted">
                      <div
                        className="h-full bg-primary transition-all"
                        style={{
                          width: `${Math.min(100, Math.max(0, selectedTask.progressPct))}%`,
                        }}
                      />
                    </div>
                  </div>

                  <div className="flex flex-wrap gap-3 text-xs text-muted-foreground">
                    <span>
                      {t("tasks.tokensUsage", {
                        prompt: selectedTask.actualPromptTokens,
                        completion: selectedTask.actualCompletionTokens,
                      })}
                    </span>
                    {selectedTask.actualCostCny > 0 && (
                      <span>
                        {t("tasks.costCny", {
                          cost: selectedTask.actualCostCny.toFixed(4),
                        })}
                      </span>
                    )}
                  </div>
                </div>

                {(selectedTask.status === "paused" ||
                  selectedTask.errorCode === "task_interrupted") && (
                  <div
                    data-testid="task-interrupted-notice"
                    className="flex items-start gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-xs text-amber-900 dark:text-amber-200"
                  >
                    <AlertTriangle className="mt-0.5 size-4 shrink-0" />
                    <span>{t("errors.task_interrupted")}</span>
                  </div>
                )}

                {selectedTask.errorMessage && selectedTask.errorCode !== "task_interrupted" && (
                  <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">
                    {selectedTask.errorMessage}
                  </div>
                )}

                <div className="flex flex-wrap gap-2">
                  {(selectedTask.status === "running" ||
                    selectedTask.status === "queued" ||
                    selectedTask.status === "paused" ||
                    selectedTask.status === "awaiting_approval" ||
                    selectedTask.status === "failed") && (
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      disabled={busyTaskId === selectedTask.id}
                      onClick={() => void handleCancel(selectedTask.id)}
                    >
                      <Square className="size-3.5" />
                      {t("tasks.actions.cancel")}
                    </Button>
                  )}

                  {(selectedTask.status === "paused" ||
                    selectedTask.status === "queued") && (
                    <Button
                      type="button"
                      size="sm"
                      disabled={busyTaskId === selectedTask.id}
                      onClick={() => void handleResume(selectedTask.id)}
                    >
                      <Play className="size-3.5" />
                      {t("tasks.actions.resume")}
                    </Button>
                  )}

                  {selectedTask.status === "failed" && (
                    <Button
                      type="button"
                      size="sm"
                      disabled={busyTaskId === selectedTask.id}
                      onClick={() => void handleRetryFailed(selectedTask.id)}
                    >
                      <RotateCcw className="size-3.5" />
                      {t("tasks.actions.retryFailed")}
                    </Button>
                  )}

                  {selectedTask.status === "completed" && selectedTask.artifactId && (
                    <Button
                      type="button"
                      size="sm"
                      onClick={() => handleOpenArtifact(selectedTask.artifactId!)}
                    >
                      <ExternalLink className="size-3.5" />
                      {t("tasks.actions.openArtifact")}
                    </Button>
                  )}
                </div>

                <div className="space-y-2 border-t border-border pt-4">
                  <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                    {t("tasks.stepsTitle")}
                  </h4>
                  {detailQuery.isLoading ? (
                    <div className="text-xs text-muted-foreground">{t("common.loading")}</div>
                  ) : !selectedDetail || selectedDetail.steps.length === 0 ? (
                    <div className="text-xs text-muted-foreground">{t("tasks.noSteps")}</div>
                  ) : (
                    <div className="space-y-2">
                      {selectedDetail.steps.map((step) => {
                        const elapsedSec =
                          step.status === "running" && step.updatedAt > 0
                            ? Math.max(0, Math.floor((nowTick - step.updatedAt) / 1000))
                            : null;
                        const hasStepTokens = step.promptTokens > 0 || step.completionTokens > 0;
                        return (
                          <div
                            key={step.id}
                            data-testid={`task-step-${step.id}`}
                            className="rounded-lg border border-border bg-card p-2.5 text-xs"
                          >
                            <div className="flex items-start justify-between gap-2">
                              <div className="flex min-w-0 items-start gap-2">
                                <span className="mt-0.5 shrink-0">
                                  <StatusIcon status={step.status} />
                                </span>
                                <span className="break-words font-medium leading-snug">
                                  {step.ord + 1}. {step.title}
                                </span>
                              </div>
                              <div className="flex shrink-0 items-center gap-1.5">
                                <Badge className="bg-muted text-[10px]">{step.stepKind}</Badge>
                                <Badge className={cn("text-[10px]", statusBadgeClass(step.status))}>
                                  {t(`tasks.stepStatus.${step.status}`)}
                                </Badge>
                              </div>
                            </div>
                            {(elapsedSec !== null || hasStepTokens) && (
                              <div className="mt-1.5 flex flex-wrap items-center gap-3 pl-5 text-[11px] text-muted-foreground">
                                {elapsedSec !== null && (
                                  <span>{t("tasks.stepElapsed", { seconds: elapsedSec })}</span>
                                )}
                                {hasStepTokens && (
                                  <span>
                                    {t("tasks.stepTokens", {
                                      prompt: step.promptTokens,
                                      completion: step.completionTokens,
                                    })}
                                  </span>
                                )}
                              </div>
                            )}
                            {step.errorMessage && (
                              <div className="mt-1.5 text-[11px] text-destructive">
                                {step.errorMessage}
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              </div>
            )}
          </div>
        </div>
      </aside>
    </div>
  );
}
