import { useEffect, useRef, useState, type ReactNode } from "react";
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  CheckCircle2,
  Circle,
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
import { useSkillNames } from "@/features/skills/useSkillCatalog";
import { useTranslation } from "react-i18next";
import { Badge } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { formatCny } from "@/lib/cost";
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
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { useUiStyleStore } from "@/stores/uiStyleStore";
import { useStore } from "zustand";
import { importFileName, materialImportQueue } from "@/lib/materialImportQueue";
import { GuideUnits } from "@/features/artifacts/GuideUnits";
import { useGuideCopy } from "@/features/artifacts/guideCopy";
import { workspaceAgent, type AgentAction } from "@/lib/workspaceAgentIpc";
import { AgentUsage } from "@/features/workspaceAgent/AgentUsage";

function upsertTaskInList(list: TaskView[] | undefined, next: TaskView): TaskView[] {
  const prev = list ?? [];
  const idx = prev.findIndex((t) => t.id === next.id);
  if (idx === -1) return [next, ...prev];
  const copy = [...prev];
  copy[idx] = next;
  return copy;
}

function invalidateOutputsForTask(qc: QueryClient, task: TaskView) {
  const invalidate = (key: string) => {
    void qc.invalidateQueries({ queryKey: [key] });
  };

  // Always refresh usage and balance meters on any completed task
  invalidate("usageSummary");
  invalidate("providerBalance");

  if (task.kind === "review_v1") {
    for (const key of [
      "artifacts", "artifact", "tasks", "homeDashboardSummary",
      "questions", "knowledgePoints", "knowledgeGraph", "reviewGuideState", "reviewRetest",
    ]) invalidate(key);
    return;
  }

  const skillId = task.skillId?.trim() ?? "";

  if (invalidateLearningSkillTaskOutputs(qc, skillId)) {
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

// Polling can populate ["tasks"] before the first completion event. Track
// notifications separately, with bounded storage scoped to this workspace.
const reviewNotifications = new WeakMap<QueryClient, {
  generation: number;
  seen: Map<string, string>;
}>();

// Channel and global notifications can arrive in either order. Merge a
// snapshot once and never let late progress reopen a completed review.
export function applyTaskUpdateToCache(qc: QueryClient, task: TaskView): void {
  if (task.kind === "workspace_agent") {
    const old = qc.getQueryData<TaskView[]>(["tasks"])?.find(t => t.id === task.id);
    if (materialImportQueue(qc).workspace.getState().restoring || (old && old.updatedAt >= task.updatedAt)) return;
    void qc.invalidateQueries({ queryKey: ["workspaceAgentRun", task.id] });
    void qc.invalidateQueries({ queryKey: ["workspaceAgentRuns"] });
  }
  const review = task.kind === "review_v1";
  if (review || task.skillId === "ks.review.study-guide") {
    void qc.invalidateQueries({queryKey:["workspaceAgentGuides"]});
  }
  if (review) {
    const old = qc.getQueryData<TaskView[]>(["tasks"])?.find((t) => t.id === task.id);
    if (old && (old.updatedAt > task.updatedAt ||
        (old.status === "completed" && task.status !== "completed"))) return;
    const { generation, restoring } = materialImportQueue(qc).workspace.getState();
    if (restoring) return;
    let history = reviewNotifications.get(qc);
    if (history?.generation !== generation) {
      history = { generation, seen: new Map() };
      reviewNotifications.set(qc, history);
    }
    const { seen } = history;
    const signature = JSON.stringify([task.status, task.updatedAt, task.completedSteps, task.artifactId, task.errorCode]);
    if (seen.get(task.id) === signature) return;
    seen.set(task.id, signature);
    if (seen.size > 128) seen.delete(seen.keys().next().value!);
  }
  qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, task));
  qc.setQueryData<TaskDetailView>(["task", task.id], (old) => old ? { ...old, task } : old);
  void qc.invalidateQueries({ queryKey: ["task", task.id] });
  if (task.status === "completed" || (review && task.artifactId)) {
    invalidateOutputsForTask(qc, task);
  } else {
    void invalidateHomeDashboard(qc);
  }
}

/** Streams a Channel<TaskEvent> into the task list and detail caches. */
export function applyTaskEventToCache(qc: QueryClient, ev: TaskEvent): void {
  if ("task" in ev) {
    applyTaskUpdateToCache(qc, ev.task);
    return;
  }
  const task = qc.getQueryData<TaskView[]>(["tasks"])?.find((t) => t.id === ev.taskId);
  if (task?.kind === "review_v1" &&
      (task.status !== "running" || ("completedSteps" in ev && ev.completedSteps < task.completedSteps))) return;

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
      const stepStatus: TaskStepStatus = ev.type === "step_started" ? "running" : "completed";
      const nowMs = Date.now();
      return {
        ...old,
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

export function bindWorkspace(qc: QueryClient) {
  const workspace = materialImportQueue(qc).workspace;
  const generation = workspace.getState().generation;
  return () => {
    const current = workspace.getState();
    return !current.restoring && current.generation === generation;
  };
}

export async function cancelTaskAndRefresh(qc: QueryClient, taskId: string): Promise<void> {
  const current = bindWorkspace(qc);
  if (!current()) return;
  const updated = await api.taskCancel(taskId);
  if (!current()) return;
  if (updated?.kind === "review_v1") {
    applyTaskUpdateToCache(qc, updated);
  } else if (updated) {
    qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, updated));
  }
  await Promise.all([
    qc.invalidateQueries({ queryKey: ["tasks"] }),
    qc.invalidateQueries({ queryKey: ["task", taskId] }),
    invalidateHomeDashboard(qc),
  ]);
}

function useTaskEventsListener(): void {
  const qc = useQueryClient();
  const workspace = useStore(materialImportQueue(qc).workspace);

  useEffect(() => {
    if (
      typeof window === "undefined" ||
      !("__TAURI_INTERNALS__" in window) ||
      !("__TAURI_EVENT_PLUGIN_INTERNALS__" in window)
    ) {
      return;
    }

    if (workspace.restoring) return;
    const current = bindWorkspace(qc);
    let unlisten: (() => void) | null = null;
    let disposed = false;

    listen<TaskView>("task://updated", (event) => {
      if (event.payload && !disposed && current()) applyTaskUpdateToCache(qc, event.payload);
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
  }, [qc, workspace]);
}

function statusColor(status: TaskStatus | TaskStepStatus): string {
  switch (status) {
    case "running":
      return "text-primary";
    case "paused":
    case "awaiting_approval":
      return "text-amber-800 dark:text-amber-300";
    case "completed":
      return "text-emerald-700 dark:text-emerald-400";
    case "failed":
      return "text-destructive";
    default:
      return "text-muted-foreground";
  }
}

function StatusIcon({ status }: { status: TaskStatus | TaskStepStatus }) {
  const Icon = {
    running: Loader2, completed: CheckCircle2, failed: XCircle, queued: Clock,
    paused: AlertTriangle, awaiting_approval: AlertTriangle, pending: Circle,
    skipped: Circle, cancelled: XCircle,
  }[status];
  return <Icon aria-hidden className={cn("size-4 shrink-0", statusColor(status),
    status === "running" && "motion-safe:animate-spin")} />;
}

const progressClass = "block h-1.5 w-full overflow-hidden rounded-full bg-muted accent-primary " +
  "[&::-webkit-progress-bar]:bg-muted [&::-webkit-progress-value]:rounded-full [&::-webkit-progress-value]:bg-primary";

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
      className={cn("ks-scroll-stable min-h-0 overflow-y-auto overscroll-contain py-4 pl-5 pr-3 sm:pl-6 sm:pr-4",
        !standalone && "max-h-[30vh] shrink-0 border-t border-border bg-muted/35")}
    >
      <h3 className="text-sm font-semibold">{t("import.queueTitle")}</h3>
      <ul className="mt-3 divide-y divide-border">
        {ordered.map((batch) => {
          const finished = batch.state === "completed";
          const failed = batch.failures.length;
          const stage = batch.progress;
          const stageLabel = stage && t("import.stages." + stage.stage, { defaultValue: stage.stage });
          const measured = stage && stage.total > 0 ? stage : null;
          const course = courses.data?.find((item) => item.id === batch.courseId);
          return (
            <li key={batch.id} className="space-y-2 py-3 text-xs first:pt-0 last:pb-0">
              <div className="flex min-w-0 items-start gap-2.5">
                <span className="mt-0.5">
                  <StatusIcon status={finished && failed ? "failed" : batch.state} />
                </span>
                <div className="min-w-0 flex-1 space-y-1">
                  <p className="truncate text-sm font-medium" title={batch.fileName}>{batch.fileName}</p>
                  <div className="flex flex-wrap items-baseline gap-x-2 gap-y-1 tabular-nums text-muted-foreground">
                    {course && <span className="truncate" title={course.title}>{course.title}</span>}
                    <span>{finished ? t("import.queueResult", { success: batch.total - failed, failed }) :
                      t("tasks.status." + batch.state) + " " + batch.current + "/" + batch.total}</span>
                  </div>
                </div>
                {finished && (
                  <Button type="button" size="icon" variant="ghost" className="-mr-1 size-8 shrink-0 text-muted-foreground"
                    aria-label={t("import.dismiss")} title={t("import.dismiss")} onClick={() => queue.dismiss(batch.id)}>
                    <X />
                  </Button>
                )}
              </div>
              {!finished && (
                <div className="space-y-1 pl-6 text-muted-foreground">
                  {stage && <div>{measured ? t("import.progress", {
                    stage: stageLabel, done: measured.done, total: measured.total,
                  }) : stageLabel}</div>}
                  <progress className={progressClass} aria-label={batch.fileName}
                    max={measured?.total} value={measured?.done} />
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

function TaskSteps({ compact, children }: { compact: boolean; children: ReactNode }) {
  const { t } = useTranslation();
  const wrapper = "space-y-4 border-t border-border pt-5";
  const heading = "text-sm font-semibold";
  if (compact) {
    return (
      <details className={wrapper}>
        <summary className={cn(heading, "cursor-pointer")}>{t("tasks.stepsTitle")}</summary>
        {children}
      </details>
    );
  }
  return (
    <div className={wrapper}>
      <h4 className={heading}>{t("tasks.stepsTitle")}</h4>
      {children}
    </div>
  );
}

function TaskList({ tasks, activeId, onSelect }: {
  tasks: TaskView[];
  activeId: string | null;
  onSelect: (id: string) => void;
}) {
  const { t } = useTranslation();
  const active = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    active.current?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [activeId]);
  return (
    <div className="ks-scroll-stable max-h-[24vh] shrink-0 space-y-1 overflow-y-auto overscroll-contain border-b border-border bg-muted/35 p-2 md:max-h-none md:w-56 md:border-r md:border-b-0">
      {tasks.map((task) => {
        const selected = task.id === activeId;
        return (
          <button
            key={task.id}
            ref={selected ? active : null}
            type="button"
            title={task.title}
            aria-current={selected ? "true" : undefined}
            data-testid={`task-item-${task.id}`}
            onClick={() => onSelect(task.id)}
            className={cn(
              "block w-full rounded-xl px-3 py-2.5 text-left transition-colors focus-visible:ring-2 focus-visible:ring-ring",
              selected ? "bg-primary/10" : "hover:bg-foreground/5",
            )}
          >
            <span className="line-clamp-2 text-sm font-medium [overflow-wrap:anywhere]">{task.title}</span>
            <span className="mt-1.5 flex flex-wrap items-center justify-between gap-x-2 gap-y-1 text-xs text-muted-foreground">
              <span className={cn("flex items-center gap-1.5", statusColor(task.status))}>
                <StatusIcon status={task.status} />
                {t(`tasks.status.${task.status}`)}
              </span>
              <span className="tabular-nums">
                {task.completedSteps}/{task.totalSteps} ({Math.round(task.progressPct)}%)
              </span>
            </span>
          </button>
        );
      })}
    </div>
  );
}

function TaskProgress({ task, skillName, children }: { task: TaskView; skillName?: string; children?: ReactNode }) {
  const { t } = useTranslation();
  const pct = Math.min(100, Math.max(0, Math.round(task.progressPct)));
  return (
    <div className="space-y-3">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1.5">
            <h3 className="line-clamp-3 text-lg font-semibold leading-7" title={task.title}>{task.title}</h3>
            <Badge className={cn("gap-1.5 border-none bg-muted py-1 px-2.5", statusColor(task.status),
              task.status === "running" && "bg-primary/8")}>
              <span aria-hidden className="size-1.5 rounded-full bg-current" />
              {t(`tasks.status.${task.status}`)}
            </Badge>
          </div>
          {skillName && !task.title.includes(skillName.trim()) && (
            <p className="mt-1 text-xs text-muted-foreground" title={task.skillId ?? undefined}>{skillName}</p>
          )}
        </div>
        <span className="shrink-0 text-xl font-semibold leading-7 tabular-nums whitespace-nowrap">{pct}%</span>
      </div>
      <progress className={progressClass} aria-label={task.title} max={100} value={pct}>
        {task.completedSteps}/{task.totalSteps} ({pct}%)
      </progress>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-sm tabular-nums text-muted-foreground">
          {t("tasks.stepProgress", { done: task.completedSteps, total: task.totalSteps })}
        </span>
        {children}
      </div>
    </div>
  );
}

function TaskUsage({ task }: { task: TaskView }) {
  const { t, i18n } = useTranslation();
  if (task.kind !== "review_v1") {
    return task.actualCostCny > 0 ? (
      <p className="text-xs tabular-nums text-muted-foreground">
        {t("tasks.costCny", { cost: formatCny(task.actualCostCny) })}
      </p>
    ) : null;
  }
  const unreported = task.actualPromptTokens === 0 && task.actualCompletionTokens === 0;
  return (
    <div className="space-y-1 rounded-xl bg-muted/60 px-4 py-3 text-xs leading-relaxed tabular-nums text-muted-foreground">
      <div className="flex flex-wrap gap-x-3 font-medium text-foreground">
        <span>
          {unreported ? t("tasks.reviewUnknown") : t("tasks.reviewTokens", {
            prompt: task.actualPromptTokens.toLocaleString(i18n.language),
            completion: task.actualCompletionTokens.toLocaleString(i18n.language),
          })}
        </span>
        {task.actualCostCny > 0 && (
          <span>{t("tasks.reviewCost", { cost: "¥" + task.actualCostCny.toFixed(4) })}</span>
        )}
      </div>
      <p>{t("tasks.reviewUsageNote")}</p>
    </div>
  );
}

function ConfirmReviewRetry({ title, disabled, onConfirm }: {
  title: string;
  disabled: boolean;
  onConfirm: () => void;
}) {
  const { t } = useTranslation();
  const [checking, setChecking] = useState(false);
  if (!checking) return (
    <Button type="button" size="sm" variant="outline" disabled={disabled} onClick={() => setChecking(true)}>
      {t("tasks.actions.checkRetry")}
    </Button>
  );
  return (
    <section className="w-full space-y-2 rounded-lg border border-border p-3 text-sm" aria-live="polite">
      <p>{t("tasks.actions.reviewRetryWarning", { title })}</p>
      <div className="flex flex-wrap gap-2">
        <Button type="button" size="sm" variant="outline" onClick={() => setChecking(false)}>
          {t("tasks.actions.deferRetry")}
        </Button>
        <Button type="button" size="sm" disabled={disabled} onClick={() => {
          setChecking(false);
          onConfirm();
        }}>
          {t("tasks.actions.confirmRetry")}
        </Button>
      </div>
    </section>
  );
}

export function TaskDrawer() {
  const { t } = useTranslation();
  const floating = useUiStyleStore().chromeLayout === "floating";
  const drawer = useRef<HTMLElement>(null);
  const guideCopy = useGuideCopy();
  const errorText = useErrorText();
  const navigate = useNavigate();
  const qc = useQueryClient();

  const { isOpen, selectedTaskId, closeDrawer, selectTask } = useTaskDrawerStore();
  const imports = materialImportQueue(qc);
  const workspace = useStore(imports.workspace);
  const importCount = useStore(imports.batches, (items) => items.length);
  const [actionError, setActionError] = useState<string | null>(null);
  const [busyTaskId, setBusyTaskId] = useState<string | null>(null);
  const [nowTick, setNowTick] = useState<number>(() => Date.now());

  useTaskEventsListener();

  const tasksQuery = useQuery({
    queryKey: ["tasks"],
    queryFn: async () => (await api.taskList()) ?? [],
    refetchInterval: (q) => isOpen && q.state.data?.some(
      (t) => t.kind === "review_v1" && t.status === "running",
    ) ? 5000 : false,
  });

  const [filter, setFilter] = useState("all");
  const allTasks = tasksQuery.data ?? [];
  const tasks = allTasks.filter(task => {
    if (filter === "active") return ["queued", "running", "paused"].includes(task.status);
    if (filter === "history") return ["completed", "cancelled"].includes(task.status);
    return filter === "all" || filter === task.status;
  });
  const activeTask = tasks.find((item) => item.id === selectedTaskId) ?? tasks[0];
  const activeTaskId = activeTask?.id ?? null;

  const detailQuery = useQuery({
    queryKey: ["task", activeTaskId],
    queryFn: () => api.taskGet(activeTaskId!),
    enabled: Boolean(isOpen && activeTaskId),
    refetchInterval: (q) => {
      const task = q.state.data?.task;
      return isOpen && task?.kind === "review_v1" && task.status === "running" ? 5000 : false;
    },
  });

  useEffect(() => {
    if (!isOpen) return;
    const trigger = document.activeElement;
    const panel = drawer.current;
    panel?.focus();
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeDrawer();
      if (e.key !== "Tab" || !panel) return;
      const controls = Array.from(panel.querySelectorAll<HTMLElement>(
        "button:enabled, a[href], summary, [tabindex='0']",
      )).filter((control) => control.getClientRects().length);
      const first = controls[0];
      const last = controls.at(-1);
      if (!panel.contains(document.activeElement) || document.activeElement === panel ||
          document.activeElement === (e.shiftKey ? first : last)) {
        e.preventDefault();
        (e.shiftKey ? last : first)?.focus();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      if (trigger instanceof HTMLElement) trigger.focus({ preventScroll: true });
    };
  }, [closeDrawer, isOpen]);

  const selectedDetail = detailQuery.data ?? null;
  // A detail request can return an older snapshot after a live progress event.
  const detailTask = selectedDetail?.task;
  const hasNewerProgress = activeTask?.status === "running" && detailTask?.status === "running" &&
    activeTask.updatedAt >= detailTask.updatedAt && activeTask.progressPct > detailTask.progressPct;
  const selectedTask = hasNewerProgress ? activeTask : detailTask ?? activeTask;
  const isAgent = selectedTask?.kind === "workspace_agent";
  const agentQuery = useQuery({
    queryKey: ["workspaceAgentRun", activeTaskId],
    queryFn: () => workspaceAgent.get(activeTaskId!),
    enabled: Boolean(isOpen && isAgent && activeTaskId),
  });
  const agent = isAgent && agentQuery.data?.taskId === selectedTask?.id ? agentQuery.data : undefined;
  const [confirmAgent, setConfirmAgent] = useState<string | null>(null);
  const skillNames = useSkillNames(isOpen && !!selectedTask?.skillId);
  const isGuide = selectedTask?.kind === "skill" && selectedTask.skillId === "ks.review.study-guide";
  const isChapterTask = isGuide || (selectedTask?.kind === "skill" && selectedTask.skillId === "ks.review.cram-sheet");
  const chapterConsent = isChapterTask ? { confirmChapter: true as const } : undefined;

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
  const hasTaskList = tasks.length > 1;
  const total = tasks.length + (filter === "all" ? importCount : 0);
  const needsConfirmation = selectedTask?.kind === "review_v1" &&
    ["review_quote_stale", "review_source_stale"].includes(selectedTask.errorCode ?? "");
  const canContinueCancelled = selectedTask?.kind === "review_v1" &&
    selectedTask.status === "cancelled" && selectedTask.errorCode === "cancelled" &&
    selectedDetail?.steps.every((step) => ["completed", "paused", "pending"].includes(step.status));
  const interrupted = selectedTask?.kind === "review_v1" &&
    selectedTask.errorCode === "review_quote_stale" &&
    ["paused", "failed", "cancelled"].includes(selectedTask.status)
    ? selectedDetail?.steps.filter((step) =>
        step.errorCode === "review_usage_uncertain" && step.attempts > 0 &&
        (step.status === "paused" || step.status === "failed") &&
        ["analysis", "overview", "compose"].includes(step.stepKind))
    : undefined;
  const retryStep = interrupted?.length === 1 ? interrupted[0] : null;
  const handleResume = async (taskId: string, stepId?: string) => {
    const current = bindWorkspace(qc);
    if (!current()) return;
    setBusyTaskId(taskId);
    setActionError(null);
    try {
      const onEvent = (ev: TaskEvent) => { if (current()) applyTaskEventToCache(qc, ev); };
      const updated = stepId
        ? await api.taskApproveCheckpoint(taskId, stepId, onEvent, chapterConsent)
        : await api.taskResume(taskId, onEvent, chapterConsent);
      if (!current()) return;
      if (updated?.kind === "review_v1") {
        applyTaskUpdateToCache(qc, updated);
      } else if (updated) {
        qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, updated));
      }
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["tasks"] }),
        qc.invalidateQueries({ queryKey: ["task", taskId] }),
        invalidateHomeDashboard(qc),
      ]);
    } catch (err) {
      if (current()) setActionError(errorText(err));
    } finally {
      setBusyTaskId(null);
    }
  };

  const handleRetryFailed = async (taskId: string, step?: { id: string; attempts: number }) => {
    if (step && imports.workspace.getState().generation !== workspace.generation) return;
    const current = bindWorkspace(qc);
    if (!current()) return;
    setBusyTaskId(taskId);
    setActionError(null);
    try {
      const updated = await api.taskRetryFailed(taskId, (ev) => {
        if (current()) applyTaskEventToCache(qc, ev);
      }, step ? { reviewStepId: step.id, reviewAttempts: step.attempts } : chapterConsent);
      if (!current()) return;
      if (updated?.kind === "review_v1") {
        applyTaskUpdateToCache(qc, updated);
      } else if (updated) {
        qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskInList(old, updated));
      }
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["tasks"] }),
        qc.invalidateQueries({ queryKey: ["task", taskId] }),
        invalidateHomeDashboard(qc),
      ]);
    } catch (err) {
      if (current()) {
        setActionError(errorText(err));
        if (step) void qc.invalidateQueries({ queryKey: ["task", taskId] });
      }
    } finally {
      setBusyTaskId(null);
    }
  };

  const handleCancel = async (taskId: string) => {
    const current = bindWorkspace(qc);
    if (!current()) return;
    setBusyTaskId(taskId);
    setActionError(null);
    try {
      await cancelTaskAndRefresh(qc, taskId);
    } catch (err) {
      if (current()) setActionError(errorText(err));
    } finally {
      setBusyTaskId(null);
    }
  };

  const handleOpenArtifact = (artifactId: string) => {
    closeDrawer();
    navigate(`/artifacts/${artifactId}`);
  };

  async function manageAgent(taskId: string, action: AgentAction["action"]) {
    const current = bindWorkspace(qc);
    if (!current() || busyTaskId) return;
    setBusyTaskId(taskId);
    setActionError(null);
    try {
      const run = await workspaceAgent.action({taskId, action});
      if (!current()) return;
      qc.setQueryData(["workspaceAgentRun", taskId], run);
      await Promise.all([["tasks"], ["task",taskId], ["workspaceAgentRuns"]].map(queryKey => qc.invalidateQueries({queryKey})));
    } catch (e) {
      if (current()) setActionError(errorText(e));
    } finally {
      setBusyTaskId(null);
    }
  }

  const cancelButton = selectedTask && !["completed", "cancelled"].includes(selectedTask.status) && (
    <Button
      type="button"
      size="sm"
      variant="outline"
      disabled={busyTaskId === selectedTask.id}
      onClick={() => void (isAgent ? manageAgent(selectedTask.id, "cancel") : handleCancel(selectedTask.id))}
    >
      <Square />
      {t("tasks.actions.cancel")}
    </Button>
  );

  return (
    <div
      className={cn(
        "fixed inset-0 z-50 flex justify-end overflow-hidden bg-slate-950/20 dark:bg-black/45",
        floating && "sm:p-2.5",
      )}
      data-testid="task-drawer-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget) closeDrawer();
      }}
    >
      <aside
        ref={drawer}
        role="dialog"
        tabIndex={-1}
        aria-modal="true"
        aria-label={t("tasks.drawerTitle")}
        data-testid="task-drawer"
        className={cn(
          "flex h-full w-full min-w-0 flex-col overflow-hidden border-l border-border bg-background shadow-(--ks-glass-dense-shadow) outline-none",
          hasTaskList ? "max-w-[46rem]" : "max-w-[33rem]",
          floating && "sm:h-auto sm:max-h-full sm:self-start sm:rounded-2xl sm:border",
        )}
      >
        <header className="flex shrink-0 items-center gap-2.5 border-b border-border py-3 pl-5 pr-3 sm:pl-6 sm:pr-4">
          <ListChecks aria-hidden className="size-5 text-primary" />
          <h2 className="text-base font-semibold">{t("tasks.drawerTitle")}</h2>
          {total > 0 && (
            <span className="text-xs tabular-nums text-muted-foreground">{t("tasks.total", { count: total })}</span>
          )}
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="ml-auto text-muted-foreground"
            aria-label={t("common.close")}
            onClick={closeDrawer}
          >
            <X />
          </Button>
        </header>

        {(allTasks.some(task => task.kind === "workspace_agent") || filter !== "all") && (
          <div className="flex shrink-0 flex-wrap gap-1 border-b border-border px-4 py-2">
            {["all", "active", "awaiting_approval", "history", "failed"].map(key => (
              <Button key={key} type="button" size="sm" variant={key === filter ? "secondary" : "ghost"}
                aria-pressed={key === filter} onClick={() => setFilter(key)}>
                {t(`workspaceControl.${key}`)}
              </Button>
            ))}
          </div>
        )}

        {actionError && (
          <div
            role="alert"
            className="mx-5 mt-3 max-h-[20vh] overflow-auto rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive [overflow-wrap:anywhere]"
          >
            {actionError}
          </div>
        )}

        {!total && (
          <div className="flex min-h-[min(14rem,60vh)] flex-1 flex-col items-center justify-center gap-3 text-sm text-muted-foreground">
            {tasksQuery.isLoading ? (
              <Loader2 aria-label={t("common.loading")} className="size-5 motion-safe:animate-spin" />
            ) : (
              <>
                <ListChecks aria-hidden className="size-8 opacity-60" />
                <p data-testid="tasks-empty">{t("tasks.empty")}</p>
              </>
            )}
          </div>
        )}

        {selectedTask && (
          <div className="flex min-h-0 flex-1 flex-col md:flex-row">
            {hasTaskList && <TaskList tasks={tasks} activeId={activeTaskId} onSelect={selectTask} />}
            <div
              key={selectedTask.id}
              data-testid={hasTaskList ? undefined : `task-item-${selectedTask.id}`}
              className="ks-scroll-stable min-h-0 min-w-0 flex-1 overflow-y-auto overscroll-contain py-5 pl-5 pr-3 [overflow-wrap:anywhere] sm:py-6 sm:pl-6 sm:pr-4"
            >
              <div className="space-y-5">
                <TaskProgress
                  task={selectedTask}
                  skillName={selectedTask.skillId ? skillNames.get(selectedTask.skillId) ?? selectedTask.skillId : undefined}
                >
                  {selectedTask.status === "running" && cancelButton}
                </TaskProgress>
                {isAgent && agent && (
                  <div className="space-y-2 rounded-xl border border-border p-3 text-xs">
                    {agent.model ? <AgentUsage run={agent}/> : <p>{t("workspaceControl.local")}</p>}
                    {agent.receiptId && <p className="select-text">{t("workspaceControl.receipt")} · {agent.receiptId}</p>}
                    {agent.errorCode && <p role="alert">{agent.errorCode === "rate_limited"
                      ? t("workspaceUsage.quota") : errorText({code:agent.errorCode, message:""})}</p>}
                    <Button type="button" size="sm" onClick={() => {
                      closeDrawer();
                      navigate("/playground?" + new URLSearchParams({sessionId: agent.sessionId,agentTask: agent.taskId}));
                    }}>
                      <ExternalLink />{t(agent.phase === "awaiting_approval" ? "workspaceControl.inspect" : "workspaceControl.session")}
                    </Button>
                  </div>
                )}
                {isAgent && agentQuery.error && <p role="alert">{errorText(agentQuery.error)}</p>}

                {!needsConfirmation && (selectedTask.status === "paused" ||
                  selectedTask.errorCode === "task_interrupted") && (
                  <div
                    data-testid="task-interrupted-notice"
                    className="flex items-start gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-xs text-amber-900 dark:text-amber-200"
                  >
                    <AlertTriangle className="mt-0.5 size-4 shrink-0" />
                    <span>{t("errors.task_interrupted")}</span>
                  </div>
                )}

                {(selectedTask.errorMessage || (selectedTask.kind === "review_v1" && selectedTask.errorCode)) && selectedTask.errorCode !== "task_interrupted" && (
                  <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">
                    {selectedTask.kind === "review_v1"
                      ? interrupted?.length
                        ? t(retryStep?.reviewReplyRejected ? "errors.review_reply_rejected" : "errors.review_usage_uncertain")
                        : errorText({ code: selectedTask.errorCode ?? "review_unavailable", message: "" })
                      : selectedTask.errorMessage}
                  </div>
                )}

                {checkpoint && (
                  <section className="space-y-2 rounded-xl border border-border bg-muted/40 p-3">
                    <h4 className="text-sm font-semibold">{checkpoint.title}</h4>
                    <p className="ks-hint">{t("tasks.checkpointHint")}</p>
                    <pre className="max-h-52 select-text overflow-auto whitespace-pre-wrap text-xs leading-relaxed [overflow-wrap:anywhere]">
                      {formatCheckpoint(checkpoint.checkpointPayloadJson!)}
                    </pre>
                  </section>
                )}

                {isGuide && selectedDetail && Boolean(selectedDetail.guideUnits?.length) && (
                  <GuideUnits key={selectedTask.id} detail={selectedDetail} />
                )}
                {isChapterTask && ["paused", "queued", "failed", "awaiting_approval"].includes(selectedTask.status) && (
                  <p className="text-xs leading-relaxed text-muted-foreground">{guideCopy.costHint}</p>
                )}
                <div className="flex flex-wrap gap-2 empty:hidden">
                  {selectedTask.status !== "running" && cancelButton}
                  {isAgent && ["queued","running","paused","failed"].includes(selectedTask.status) && (
                    ["failed", "paused"].includes(selectedTask.status) && confirmAgent === selectedTask.id ? (
                      <div className="space-y-2 text-xs" role="group" aria-label={t("common.confirm")}>
                        <p>{t("workspaceAgent.retryCost")}</p>
                        <Button type="button" size="sm" disabled={busyTaskId !== null}
                          onClick={() => {
                            setConfirmAgent(null);
                            void manageAgent(selectedTask.id, selectedTask.status === "failed" ? "retry" : "resume");
                          }}>{t("common.confirm")}</Button>
                        <Button type="button" size="sm" variant="outline" onClick={() => setConfirmAgent(null)}>
                          {t("common.cancel")}
                        </Button>
                      </div>
                    ) : <Button type="button" size="sm" variant="outline" disabled={busyTaskId !== null}
                      onClick={() => ["failed","paused"].includes(selectedTask.status)
                        ? setConfirmAgent(selectedTask.id) : void manageAgent(selectedTask.id, "pause")}>
                      {t(selectedTask.status === "failed" ? "tasks.actions.retryFailed" : selectedTask.status === "paused" ? "tasks.actions.resume" : "workspaceControl.pause")}
                    </Button>
                  )}

                  {retryStep && !workspace.restoring && (
                    <ConfirmReviewRetry
                      key={JSON.stringify([workspace.generation, selectedTask.id, retryStep.id, retryStep.attempts])}
                      title={retryStep.title}
                      disabled={busyTaskId !== null}
                      onConfirm={() => void handleRetryFailed(selectedTask.id, retryStep)}
                    />
                  )}

                  {!isAgent && !needsConfirmation && (selectedTask.status === "paused" ||
                    selectedTask.status === "queued" ||
                    canContinueCancelled) && (
                    <Button
                      type="button"
                      size="sm"
                      disabled={busyTaskId === selectedTask.id}
                      onClick={() => void handleResume(selectedTask.id)}
                    >
                      <Play className="size-3.5" />
                      {isChapterTask ? guideCopy.retry : t("tasks.actions.resume")}
                    </Button>
                  )}

                  {!isAgent && !needsConfirmation && selectedTask.status === "failed" && (
                    <Button
                      type="button"
                      size="sm"
                      disabled={busyTaskId === selectedTask.id}
                      onClick={() => void handleRetryFailed(selectedTask.id)}
                    >
                      <RotateCcw className="size-3.5" />
                      {isChapterTask ? guideCopy.retry : t("tasks.actions.retryFailed")}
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

                  {(selectedTask.status === "completed" || selectedTask.kind === "review_v1") && selectedTask.artifactId && (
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

                <TaskSteps key={`steps:${selectedTask.id}`} compact={isGuide}>
                  {detailQuery.isLoading ? (
                    <div className="text-xs text-muted-foreground">{t("common.loading")}</div>
                  ) : !selectedDetail || selectedDetail.steps.length === 0 ? (
                    <div className="text-xs text-muted-foreground">{t("tasks.noSteps")}</div>
                  ) : (
                    <ol>
                      {selectedDetail.steps.map((step) => {
                        const elapsedSec =
                          step.status === "running" && step.updatedAt > 0
                            ? Math.max(0, Math.floor((nowTick - step.updatedAt) / 1000))
                            : null;
                        return (
                          <li
                            key={step.id}
                            data-testid={`task-step-${step.id}`}
                            className="relative flex items-start gap-3 pb-5 last:pb-0 not-last:after:absolute not-last:after:top-[1.375rem] not-last:after:bottom-0.5 not-last:after:left-[7.5px] not-last:after:w-px not-last:after:bg-border"
                          >
                            <span className="mt-0.5 shrink-0">
                              <StatusIcon status={step.status} />
                            </span>
                            <div className="min-w-0 flex-1">
                              <div className="flex items-start justify-between gap-2">
                                <span className={cn("text-sm leading-5",
                                  step.status === "running" && "font-semibold",
                                  step.status === "pending" && "text-muted-foreground")}>
                                  {step.ord + 1}. {isAgent ? t(`workspaceControl.${step.stepKey}`) : step.title}
                                </span>
                                <span className={cn("shrink-0 text-xs leading-5", statusColor(step.status))}>
                                  {t(`tasks.stepStatus.${step.status}`)}
                                </span>
                              </div>
                              {elapsedSec !== null && (
                                <div className="mt-1 text-xs tabular-nums text-muted-foreground">
                                  {t("tasks.stepElapsed", { seconds: elapsedSec })}
                                </div>
                              )}
                              {!(interrupted?.length && step.errorCode === "review_usage_uncertain") &&
                                (step.errorMessage || (selectedTask.kind === "review_v1" && step.errorCode)) && (
                                <div className="mt-1 text-xs text-destructive">
                                  {selectedTask.kind === "review_v1"
                                    ? errorText({ code: step.errorCode ?? "review_incomplete", message: "" })
                                    : step.errorMessage}
                                </div>
                              )}
                            </div>
                          </li>
                        );
                      })}
                    </ol>
                  )}
                </TaskSteps>
                {!isAgent && <TaskUsage task={selectedTask} />}
              </div>
            </div>
          </div>
        )}

        {filter === "all" && importCount > 0 && <ImportTaskList standalone={!tasks.length} />}
      </aside>
    </div>
  );
}
