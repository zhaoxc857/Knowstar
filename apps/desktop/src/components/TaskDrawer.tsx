import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  Brain,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Clock,
  ExternalLink,
  ListChecks,
  Loader2,
  Play,
  RotateCcw,
  Square,
  Wrench,
  X,
  XCircle,
} from "lucide-react";
import { useNavigate } from "react-router";
import { useTranslation } from "react-i18next";
import { Badge } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import {
  reduceAgentStreamState,
  subscribeAgentStream,
  type AgentStreamPayload,
  type LiveAgentStreamState,
} from "@/lib/agentIpc";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type TaskDetailView,
  type TaskEvent,
  type TaskStatus,
  type TaskStepStatus,
  type TaskView,
} from "@/lib/ipc";
import {
  invalidateHomeDashboard,
  invalidateLearningSkillTaskOutputs,
} from "@/lib/learningCacheSync";
import {
  buildResearchProjectUrl,
  invalidateResearchTaskOutput,
  isResearchAgentId,
  isResearchSkillId,
  isResearchTaskActionableStatus,
} from "@/lib/researchCacheSync";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { useStore } from "zustand";
import { importFileName, materialImportQueue } from "@/lib/materialImportQueue";

const MAX_TRACKED_TASK_STREAMS = 32;
const taskAgentStreams = new Map<string, LiveAgentStreamState>();
const taskAgentStreamListeners = new Set<() => void>();

function notifyTaskAgentStreamListeners() {
  for (const listener of taskAgentStreamListeners) {
    listener();
  }
}

function applyAgentStreamPayloadToTaskStore(payload: AgentStreamPayload): void {
  const taskId = payload.taskId?.trim();
  if (!taskId) return;
  const prev = taskAgentStreams.get(taskId) ?? null;
  const next = reduceAgentStreamState(prev, payload);
  taskAgentStreams.delete(taskId);
  taskAgentStreams.set(taskId, next);
  while (taskAgentStreams.size > MAX_TRACKED_TASK_STREAMS) {
    const oldest = taskAgentStreams.keys().next().value;
    if (!oldest) break;
    taskAgentStreams.delete(oldest);
  }
  notifyTaskAgentStreamListeners();
}

function clearTaskAgentStream(taskId: string): void {
  if (taskAgentStreams.delete(taskId)) {
    notifyTaskAgentStreamListeners();
  }
}

export function resetTaskAgentStreams(): void {
  if (taskAgentStreams.size > 0) {
    taskAgentStreams.clear();
    notifyTaskAgentStreamListeners();
  }
}

function useTaskAgentStream(taskId: string | null): LiveAgentStreamState | null {
  return useSyncExternalStore(
    (onStoreChange) => {
      taskAgentStreamListeners.add(onStoreChange);
      return () => {
        taskAgentStreamListeners.delete(onStoreChange);
      };
    },
    () => (taskId ? taskAgentStreams.get(taskId) ?? null : null),
    () => null,
  );
}

function upsertTaskInList(list: TaskView[] | undefined, next: TaskView): TaskView[] {
  const prev = list ?? [];
  const idx = prev.findIndex((t) => t.id === next.id);
  if (idx === -1) return [next, ...prev];
  const copy = [...prev];
  copy[idx] = next;
  return copy;
}

const notifiedResearchTaskStatusByClient = new WeakMap<QueryClient, Map<string, string>>();

function getNotifiedResearchTaskMap(qc: QueryClient): Map<string, string> {
  let map = notifiedResearchTaskStatusByClient.get(qc);
  if (!map) {
    map = new Map<string, string>();
    notifiedResearchTaskStatusByClient.set(qc, map);
  }
  return map;
}

function clearNotifiedResearchTaskStatus(qc: QueryClient, taskId: string): void {
  notifiedResearchTaskStatusByClient.get(qc)?.delete(taskId);
}

function normalizeResearchSkillOrAgentId(skillId: string | null | undefined): string | null {
  const trimmed = skillId?.trim() ?? "";
  if (!trimmed) return null;
  if (isResearchAgentId(trimmed)) return trimmed;
  const stripped = trimmed.replace(/^ks\.research\./, "");
  if (isResearchAgentId(stripped)) return stripped;
  if (isResearchSkillId(trimmed)) return trimmed;
  return null;
}

function maybeInvalidateResearchTaskOnce(
  qc: QueryClient,
  task: Pick<TaskView, "id" | "skillId" | "scopeKind" | "scopeId" | "status" | "artifactId">,
  effectiveStatus?: TaskStatus | string,
  artifactIdOverride?: string | null,
): boolean {
  const normalizedId = normalizeResearchSkillOrAgentId(task.skillId);
  const status = effectiveStatus ?? task.status;
  if (!normalizedId || !isResearchTaskActionableStatus(normalizedId, status)) {
    return false;
  }
  const notifiedMap = getNotifiedResearchTaskMap(qc);
  if (notifiedMap.get(task.id) === status) {
    return true;
  }
  notifiedMap.set(task.id, status);
  void invalidateResearchTaskOutput(qc, {
    skillId: normalizedId,
    status,
    scopeKind: task.scopeKind,
    scopeId: task.scopeId,
    artifactId: artifactIdOverride ?? task.artifactId,
  });
  return true;
}

function invalidateOutputsForTask(qc: QueryClient, task: TaskView) {
  if (maybeInvalidateResearchTaskOnce(qc, task, "completed")) {
    return;
  }

  const invalidate = (key: string) => {
    void qc.invalidateQueries({ queryKey: [key] });
  };

  // Always refresh usage and balance meters on any completed task
  invalidate("usageSummary");
  invalidate("providerBalance");

  const skillId = task.skillId?.trim() ?? "";
  const scopeKind = task.scopeKind.trim();

  if (task.kind === "agent") {
    invalidate("agentMemories");
  }

  if (task.kind === "agent" && scopeKind === "research_project") {
    invalidate("researchArtifacts");
    invalidate("researchCharter");
    invalidate("researchProjects");
    void invalidateHomeDashboard(qc);
    return;
  }

  if (invalidateLearningSkillTaskOutputs(qc, skillId)) {
    return;
  }

  if (scopeKind === "paper" || scopeKind === "research_project") {
    invalidate("researchArtifacts");
    if (scopeKind === "paper") {
      invalidate("researchPapers");
      invalidate("researchPaper");
      invalidate("researchPaperByMaterial");
    }
    if (scopeKind === "research_project") {
      invalidate("researchCharter");
    }
    void invalidateHomeDashboard(qc);
    return;
  }

  // Fallback for unknown or custom learning skills
  invalidate("knowledgePoints");
  invalidate("artifacts");
  invalidate("questions");
  invalidate("prereqCheck");
  invalidate("attempts");
  invalidate("mistakes");
  invalidate("reviewDueCards");
  invalidate("flashcards");
  invalidate("knowledgeGraph");
  invalidate("planSchedule");
  invalidate("todayTasks");
  void invalidateHomeDashboard(qc);
}

/**
 * Streams a `Channel<TaskEvent>` event into React Query caches (`["tasks"]`, `["task", id]`).
 */
export function applyTaskEventToCache(qc: QueryClient, ev: TaskEvent): void {
  if (ev.type === "started") {
    if (ev.task.status === "running" || ev.task.status === "queued") {
      clearNotifiedResearchTaskStatus(qc, ev.task.id);
    }
    qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, ev.task));
    qc.setQueryData<TaskDetailView>(["task", ev.task.id], (old) =>
      old ? { ...old, task: ev.task } : old,
    );
    if (!maybeInvalidateResearchTaskOnce(qc, ev.task)) {
      void invalidateHomeDashboard(qc);
    }
    return;
  }

  if (ev.type === "completed" || ev.type === "failed" || ev.type === "cancelled") {
    clearTaskAgentStream(ev.task.id);
    qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, ev.task));
    qc.setQueryData<TaskDetailView>(["task", ev.task.id], (old) =>
      old ? { ...old, task: ev.task } : old,
    );
    void qc.invalidateQueries({ queryKey: ["task", ev.task.id] });
    if (ev.type === "completed") {
      const effectiveStatus =
        ev.task.status === "awaiting_approval" ? "awaiting_approval" : "completed";
      if (!maybeInvalidateResearchTaskOnce(qc, ev.task, effectiveStatus, ev.artifactId)) {
        invalidateOutputsForTask(qc, ev.task);
      }
    } else if (!maybeInvalidateResearchTaskOnce(qc, ev.task)) {
      void invalidateHomeDashboard(qc);
    }
    return;
  }

  if (ev.type === "step_started" || ev.type === "step_completed") {
    const pct =
      ev.totalSteps > 0 ? Math.round((ev.completedSteps / ev.totalSteps) * 100) : 0;
    const isHitlApprovalStep =
      ev.type === "step_started" && ev.stepKey === "hitl_screening_approval";
    const nextTaskStatus: TaskStatus = isHitlApprovalStep ? "awaiting_approval" : "running";
    if (isHitlApprovalStep) {
      clearTaskAgentStream(ev.taskId);
    }

    qc.setQueryData<TaskView[]>(["tasks"], (old) => {
      if (!old) return old;
      return old.map((t) =>
        t.id === ev.taskId
          ? {
              ...t,
              status: nextTaskStatus,
              completedSteps: ev.completedSteps,
              totalSteps: ev.totalSteps,
              progressPct: pct,
            }
          : t,
      );
    });

    qc.setQueryData<TaskDetailView>(["task", ev.taskId], (old) => {
      if (!old) return old;
      const stepStatus: TaskStepStatus = isHitlApprovalStep
        ? "paused"
        : ev.type === "step_started"
          ? "running"
          : "completed";
      const nowMs = Date.now();
      return {
        task: {
          ...old.task,
          status: nextTaskStatus,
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
    if (isHitlApprovalStep) {
      const cachedTask =
        qc.getQueryData<TaskDetailView>(["task", ev.taskId])?.task ??
        qc.getQueryData<TaskView[]>(["tasks"])?.find((t) => t.id === ev.taskId);
      maybeInvalidateResearchTaskOnce(
        qc,
        cachedTask ?? {
          id: ev.taskId,
          skillId: "literature-scout",
          scopeKind: "research_project",
          scopeId: "",
          status: "awaiting_approval",
          artifactId: null,
        },
        "awaiting_approval",
      );
    }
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

function useTaskEventsListener(): void {
  const qc = useQueryClient();

  useEffect(() => {
    const unsubscribeStream = subscribeAgentStream((payload) => {
      if (payload.taskId) {
        applyAgentStreamPayloadToTaskStore(payload);
      }
    });

    if (
      typeof window === "undefined" ||
      !("__TAURI_INTERNALS__" in window) ||
      !("__TAURI_EVENT_PLUGIN_INTERNALS__" in window)
    ) {
      return unsubscribeStream;
    }

    let unlisten: (() => void) | null = null;
    let disposed = false;

    listen<TaskView>("task://updated", (event) => {
      const task = event.payload;
      if (!task) return;
      if (task.status === "running" || task.status === "queued") {
        clearNotifiedResearchTaskStatus(qc, task.id);
      }
      if (task.status !== "running") {
        clearTaskAgentStream(task.id);
      }
      qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, task));
      qc.setQueryData<TaskDetailView>(["task", task.id], (old) =>
        old ? { ...old, task } : old,
      );
      void qc.invalidateQueries({ queryKey: ["task", task.id] });
      if (maybeInvalidateResearchTaskOnce(qc, task)) {
        return;
      }
      if (task.status === "completed") {
        invalidateOutputsForTask(qc, task);
      } else {
        void invalidateHomeDashboard(qc);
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
      unsubscribeStream();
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

function formatCheckpoint(raw: string) {
  try {
    return JSON.stringify(JSON.parse(raw), null, 2);
  } catch {
    return raw;
  }
}

function ImportTaskList({ standalone }: { standalone: boolean }) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const queue = materialImportQueue(useQueryClient());
  const restoring = useStore(queue.workspace, (state) => state.restoring);
  const batches = useStore(queue.batches);
  const courses = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: () => api.courseList(false),
    enabled: batches.some((batch) => batch.courseId !== null),
  });
  const ordered = [...batches].sort((a, b) => {
    if (a.state === "completed" && b.state === "completed") return b.id - a.id;
    if (a.state === "completed") return 1;
    if (b.state === "completed") return -1;
    return a.id - b.id;
  });
  return (
    <section
      data-testid="import-task-list"
      className={cn("ks-scroll-stable overflow-y-auto border-b px-5 py-3", !standalone && "max-h-[34vh]")}
    >
      <h3 className="text-sm font-semibold">{t("import.queueTitle")}</h3>
      <ul className="divide-y">
        {ordered.map((batch) => {
          const finished = batch.state === "completed";
          const failed = batch.failures.length;
          const stage = batch.progress;
          const course = courses.data?.find((item) => item.id === batch.courseId);
          const Icon = finished ? (failed ? AlertTriangle : CheckCircle2) : batch.state === "queued" ? Clock : Loader2;
          return (
            <li key={batch.id} className="space-y-2 py-2 text-xs">
              <div className="flex min-w-0 items-center gap-2">
                <Icon className={cn("size-4 shrink-0", batch.state === "running" && "animate-spin",
                  failed ? "text-destructive" : "text-primary")} />
                <span className="min-w-0 flex-1 truncate font-medium" title={batch.fileName}>
                  {course && <span className="text-muted-foreground">{course.title} · </span>}
                  {batch.fileName}
                </span>
                <span className="shrink-0 tabular-nums text-muted-foreground">
                  {finished ? t("import.queueResult", { success: batch.total - failed, failed }) :
                    t("tasks.status." + batch.state) + " " + batch.current + "/" + batch.total}
                </span>
                {finished && (
                  <Button type="button" size="icon" variant="ghost" className="size-6"
                    aria-label={t("import.dismiss")} title={t("import.dismiss")} onClick={() => queue.dismiss(batch.id)}>
                    <X />
                  </Button>
                )}
              </div>
              {!finished && (
                <div className="space-y-1 pl-6 text-muted-foreground">
                  {stage && <div>{t("import.progress", {
                    stage: t("import.stages." + stage.stage, { defaultValue: stage.stage }),
                    done: stage.done, total: stage.total,
                  })}</div>}
                  <progress className="block h-1.5 w-full accent-primary" aria-label={batch.fileName}
                    max={batch.total} value={Math.max(0, batch.current - 1) +
                      (stage && stage.total > 0 ? Math.min(1, stage.done / stage.total) : 0)} />
                </div>
              )}
              {failed > 0 && (
                <div className="space-y-1 pl-6">
                  {batch.failures.map(({ path, error }, index) => (
                    <div key={index} className="text-destructive [overflow-wrap:anywhere]">
                      {importFileName(path)} · {errorText(error)}
                    </div>
                  ))}
                  {finished && (
                    <Button type="button" size="sm" variant="outline" disabled={restoring} onClick={() => queue.retry(batch.id)}>
                      <RotateCcw />{t("import.retryFailed")}
                    </Button>
                  )}
                </div>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

export function TaskDrawer() {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const navigate = useNavigate();
  const qc = useQueryClient();

  const { isOpen, selectedTaskId, closeDrawer, selectTask } = useTaskDrawerStore();
  const imports = materialImportQueue(qc);
  const importCount = useStore(imports.batches, (items) => items.length);
  const [actionError, setActionError] = useState<string | null>(null);
  const [busyTaskId, setBusyTaskId] = useState<string | null>(null);
  const [nowTick, setNowTick] = useState<number>(() => Date.now());
  const [thinkingOpenByTask, setThinkingOpenByTask] = useState<Record<string, boolean>>({});

  useTaskEventsListener();

  const tasksQuery = useQuery({
    queryKey: ["tasks"],
    queryFn: async () => (await api.taskList()) ?? [],
  });

  const tasks = tasksQuery.data ?? [];
  const prevTaskStatusesRef = useRef<Map<string, TaskStatus>>(new Map());

  useEffect(() => {
    const prevMap = prevTaskStatusesRef.current;
    for (const task of tasksQuery.data ?? []) {
      const prevStatus = prevMap.get(task.id);
      prevMap.set(task.id, task.status);
      if (task.status === "running" || task.status === "queued") {
        clearNotifiedResearchTaskStatus(qc, task.id);
        continue;
      }
      if (
        task.status === "awaiting_approval" ||
        (prevStatus !== undefined && prevStatus !== task.status && task.status === "completed")
      ) {
        maybeInvalidateResearchTaskOnce(qc, task);
      }
    }
  }, [qc, tasksQuery.data]);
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
  const selectedLiveStream = useTaskAgentStream(selectedTask?.id ?? null);
  const isSelectedThinkingOpen = selectedTask ? Boolean(thinkingOpenByTask[selectedTask.id]) : false;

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

  const checkpoint = selectedTask?.status === "awaiting_approval" && selectedTask.kind === "skill"
    ? selectedDetail?.steps.find((step) =>
        step.stepKind === "checkpoint" && step.status === "paused" && step.checkpointPayloadJson)
    : null;
  const handleResume = async (taskId: string, stepId?: string) => {
    setBusyTaskId(taskId);
    setActionError(null);
    try {
      const onEvent = (ev: TaskEvent) => applyTaskEventToCache(qc, ev);
      const updated = stepId
        ? await api.taskApproveCheckpoint(taskId, stepId, onEvent)
        : await api.taskResume(taskId, onEvent);
      if (updated) {
        qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, updated));
      }
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["tasks"] }),
        qc.invalidateQueries({ queryKey: ["task", taskId] }),
        invalidateHomeDashboard(qc),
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
        invalidateHomeDashboard(qc),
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
        invalidateHomeDashboard(qc),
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

  const handleOpenApprovalProject = (task: TaskView) => {
    const targetPath =
      task.scopeKind === "research_project" && task.scopeId.trim()
        ? buildResearchProjectUrl(task.scopeId.trim(), { tab: "scout" })
        : "/research";
    closeDrawer();
    navigate(targetPath);
  };

  return (
    <div
      className="ks-glass-backdrop fixed inset-0 z-50 flex justify-end overflow-hidden"
      data-testid="task-drawer-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget) closeDrawer();
      }}
    >
      <aside
        role="dialog"
        aria-modal="true"
        aria-label={t("tasks.drawerTitle")}
        data-testid="task-drawer"
        className="ks-glass-dense flex h-full w-full max-w-2xl min-w-0 flex-col overflow-hidden border-l"
      >
        <header className="flex items-center justify-between border-b border-border/60 bg-transparent px-5 py-3.5">
          <div className="flex items-center gap-2">
            <ListChecks className="size-5 text-primary" />
            <h2 className="text-base font-semibold">{t("tasks.drawerTitle")}</h2>
            <Badge className="bg-muted">{tasks.length + importCount}</Badge>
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

        {importCount > 0 && <ImportTaskList standalone={tasks.length === 0} />}

        {actionError && (
          <div
            role="alert"
            className="mx-5 mt-3 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
          >
            {actionError}
          </div>
        )}

        <div className={cn("flex min-h-0 flex-1 flex-col md:flex-row", importCount > 0 && tasks.length === 0 && "hidden")}>
          <div className="ks-scroll-stable max-h-64 overflow-y-auto border-b border-border p-3 md:max-h-none md:w-64 md:shrink-0 md:border-r md:border-b-0">
            {tasksQuery.isLoading ? (
              <div className="py-8 text-center text-xs text-muted-foreground">
                {t("common.loading")}
              </div>
            ) : tasks.length === 0 && !importCount ? (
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
                          ? "ks-glass-pill border-primary bg-primary/10"
                          : "ks-glass-surface hover:bg-accent/50",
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

          <div className="ks-scroll-stable min-h-0 min-w-0 flex-1 overflow-y-auto p-5">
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

                {checkpoint && (
                  <section className="space-y-2 rounded-xl border bg-muted/40 p-3">
                    <h4 className="text-sm font-semibold">{checkpoint.title}</h4>
                    <p className="ks-hint">{t("tasks.checkpointHint")}</p>
                    <pre className="max-h-52 select-text overflow-auto whitespace-pre-wrap text-xs leading-relaxed [overflow-wrap:anywhere]">
                      {formatCheckpoint(checkpoint.checkpointPayloadJson!)}
                    </pre>
                  </section>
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

                  {checkpoint && (
                    <Button
                      type="button"
                      size="sm"
                      disabled={busyTaskId !== null}
                      onClick={() => void handleResume(selectedTask.id, checkpoint.id)}
                    >
                      <Play className="size-3.5" />
                      {t("tasks.actions.approve")}
                    </Button>
                  )}
                  {selectedTask.status === "awaiting_approval" && selectedTask.scopeKind === "research_project" &&
                    (selectedTask.skillId === "literature-scout" || selectedTask.skillId === "ks.research.literature-scout") && (
                    <Button
                      type="button"
                      size="sm"
                      data-testid="task-open-approval-btn"
                      onClick={() => handleOpenApprovalProject(selectedTask)}
                    >
                      <ExternalLink className="size-3.5" />
                      {t("tasks.actions.openApproval")}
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

                {selectedTask.status === "running" && selectedLiveStream && (
                  <div
                    data-testid="task-live-agent-stream"
                    className="ks-glass-surface space-y-2.5 rounded-xl border border-primary/30 p-3 text-xs"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-2 font-medium text-foreground">
                        <Loader2 className="size-3.5 animate-spin text-primary" />
                        <span>{t("agentStream.streamingLabel")}</span>
                        <Badge className="bg-muted text-[10px] text-muted-foreground">
                          {selectedLiveStream.agentId}
                        </Badge>
                      </div>
                      {selectedLiveStream.turn > 0 && (
                        <Badge className="bg-primary/10 text-[10px] text-primary">
                          {t("agentStream.turnBadge", { turn: selectedLiveStream.turn })}
                        </Badge>
                      )}
                    </div>

                    {selectedLiveStream.reasoning.trim().length > 0 && (
                      <div className="rounded-lg border border-border/60 bg-muted/40 px-2.5 py-1.5">
                        <button
                          type="button"
                          data-testid="task-live-thinking-toggle"
                          aria-expanded={isSelectedThinkingOpen}
                          onClick={() =>
                            setThinkingOpenByTask((prev) => ({
                              ...prev,
                              [selectedTask.id]: !prev[selectedTask.id],
                            }))
                          }
                          className="flex w-full items-center justify-between gap-2 text-left font-medium text-muted-foreground hover:text-foreground"
                        >
                          <span className="inline-flex items-center gap-1.5">
                            {isSelectedThinkingOpen ? (
                              <ChevronDown className="size-3.5 shrink-0" />
                            ) : (
                              <ChevronRight className="size-3.5 shrink-0" />
                            )}
                            <Brain className="size-3.5 shrink-0 text-primary" />
                            <span>{t("agentStream.thinkingTitle")}</span>
                          </span>
                          <span className="text-[11px] opacity-80">
                            {isSelectedThinkingOpen
                              ? t("agentStream.thinkingCollapse")
                              : t("agentStream.thinkingExpand")}
                          </span>
                        </button>
                        {isSelectedThinkingOpen && (
                          <div
                            data-testid="task-live-thinking-content"
                            className="mt-1.5 max-h-40 overflow-y-auto whitespace-pre-wrap break-words border-t border-border/50 pt-1.5 text-muted-foreground"
                          >
                            {selectedLiveStream.reasoning}
                          </div>
                        )}
                      </div>
                    )}

                    {selectedLiveStream.tools.length > 0 && (
                      <div data-testid="task-live-tools" className="space-y-1.5">
                        <div className="inline-flex items-center gap-1 font-medium text-muted-foreground">
                          <Wrench className="size-3" />
                          <span>{t("agentStream.liveToolsLabel")}</span>
                        </div>
                        <div className="flex flex-wrap gap-1.5">
                          {selectedLiveStream.tools.map((tool) => (
                            <Badge
                              key={tool.callId}
                              data-testid={`task-live-tool-${tool.callId}`}
                              data-status={tool.status}
                              title={tool.outputPreview || tool.argsPreview || tool.toolName}
                              className={cn(
                                "max-w-full truncate text-[11px]",
                                tool.status === "running"
                                  ? "border-blue-500/40 bg-blue-500/10 text-blue-700 dark:text-blue-300"
                                  : tool.status === "done"
                                    ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                                    : "border-destructive/40 bg-destructive/10 text-destructive",
                              )}
                            >
                              {tool.status === "running" ? (
                                <Loader2 className="mr-1 size-3 shrink-0 animate-spin" />
                              ) : tool.status === "done" ? (
                                <CheckCircle2 className="mr-1 size-3 shrink-0" />
                              ) : (
                                <XCircle className="mr-1 size-3 shrink-0" />
                              )}
                              <span className="truncate">
                                {tool.toolName}
                                {tool.status === "running"
                                  ? ` · ${t("agentStream.toolRunning")}`
                                  : tool.status === "denied"
                                    ? ` · ${t("agentStream.toolDenied")}`
                                    : tool.status === "error"
                                      ? ` · ${t("agentStream.toolError")}`
                                      : ` · ${t("agentStream.toolDone")}`}
                              </span>
                            </Badge>
                          ))}
                        </div>
                      </div>
                    )}

                    {selectedLiveStream.text.trim().length > 0 && (
                      <div className="space-y-1">
                        <div className="font-medium text-muted-foreground">
                          {t("agentStream.liveOutputLabel")}
                        </div>
                        <div
                          data-testid="task-live-text"
                          className="max-h-48 overflow-y-auto whitespace-pre-wrap break-words rounded-lg border border-border/60 bg-background/60 p-2.5 text-foreground"
                        >
                          {selectedLiveStream.text}
                        </div>
                      </div>
                    )}
                  </div>
                )}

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
                            className="ks-glass-surface rounded-xl border p-2.5 text-xs"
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
