import { QueryClient } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Route } from "react-router";
import i18n from "@/i18n";
import type { TaskDetailView, TaskView } from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { applyTaskEventToCache, TaskDrawer } from "./TaskDrawer";

const TASKS: TaskView[] = [
  {
    id: "t_paused",
    kind: "skill",
    skillId: "ks.learn.lecture-notes",
    scopeKind: "course",
    scopeId: "c1",
    title: "200-Page Linear Algebra Notes",
    status: "paused",
    totalSteps: 4,
    completedSteps: 2,
    progressPct: 50,
    actualPromptTokens: 4000,
    actualCompletionTokens: 1500,
    actualCostCny: 0.012,
    errorCode: "task_interrupted",
    errorMessage: null,
    artifactId: null,
    createdAt: 1000,
    updatedAt: 2000,
  },
  {
    id: "t_running",
    kind: "skill",
    skillId: "ks.learn.extract-kp",
    scopeKind: "course",
    scopeId: "c1",
    title: "Extract KPs",
    status: "running",
    totalSteps: 3,
    completedSteps: 1,
    progressPct: 33,
    actualPromptTokens: 1000,
    actualCompletionTokens: 400,
    actualCostCny: 0.003,
    errorCode: null,
    errorMessage: null,
    artifactId: null,
    createdAt: 1100,
    updatedAt: 2100,
  },
  {
    id: "t_failed",
    kind: "skill",
    skillId: "ks.learn.lecture-notes",
    scopeKind: "course",
    scopeId: "c1",
    title: "Failed Draft",
    status: "failed",
    totalSteps: 2,
    completedSteps: 1,
    progressPct: 50,
    actualPromptTokens: 500,
    actualCompletionTokens: 100,
    actualCostCny: 0.001,
    errorCode: "http",
    errorMessage: "Provider returned 503",
    artifactId: null,
    createdAt: 1200,
    updatedAt: 2200,
  },
  {
    id: "t_done",
    kind: "skill",
    skillId: "ks.learn.lecture-notes",
    scopeKind: "course",
    scopeId: "c1",
    title: "Completed Lecture Notes",
    status: "completed",
    totalSteps: 2,
    completedSteps: 2,
    progressPct: 100,
    actualPromptTokens: 2000,
    actualCompletionTokens: 800,
    actualCostCny: 0.006,
    errorCode: null,
    errorMessage: null,
    artifactId: "art_99",
    createdAt: 1300,
    updatedAt: 2300,
  },
];

describe("TaskDrawer", () => {
  afterEach(async () => {
    cleanup();
    clearMocks();
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    await i18n.changeLanguage("zh-CN");
  });

  it("displays paused/running/failed/completed tasks, runs resume/cancel/retry, and navigates to artifact", async () => {
    const called: Array<{ cmd: string; taskId?: string }> = [];

    mockIPC((cmd, args) => {
      if (cmd === "task_list") return TASKS;
      if (cmd === "task_get") {
        const { taskId } = args as { taskId: string };
        const task = TASKS.find((t) => t.id === taskId) ?? TASKS[0];
        const detail: TaskDetailView = {
          task,
          steps: [
            {
              id: `${task.id}_s1`,
              taskId: task.id,
              stepKey: "draft",
              ord: 0,
              title: "Draft Chapter 1",
              stepKind: "llm",
              status: task.status === "failed" ? "failed" : "completed",
              promptTokens: 500,
              completionTokens: 200,
              attempts: 1,
              errorCode: task.status === "failed" ? "http" : null,
              errorMessage: task.status === "failed" ? "Timeout" : null,
              createdAt: 1000,
              updatedAt: 2000,
            },
          ],
        };
        return detail;
      }
      if (cmd === "task_resume" || cmd === "task_cancel" || cmd === "task_retry_failed") {
        const { taskId } = args as { taskId: string };
        called.push({ cmd, taskId });
        return TASKS.find((t) => t.id === taskId);
      }
      return undefined;
    });

    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: "t_paused" });

    renderWithProviders(<TaskDrawer />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
      extraRoutes: [
        <Route
          key="artifact"
          path="/artifacts/:artifactId"
          element={<div data-testid="artifact-route">Artifact Target</div>}
        />,
      ],
    });

    await screen.findByTestId("task-drawer");
    await screen.findByTestId("task-interrupted-notice");
    expect(await screen.findByText("1. Draft Chapter 1")).toBeInTheDocument();

    // Resume paused task
    fireEvent.click(screen.getByRole("button", { name: "继续恢复" }));
    await waitFor(() =>
      expect(called).toContainEqual({ cmd: "task_resume", taskId: "t_paused" }),
    );

    // Select running task & cancel
    fireEvent.click(screen.getByTestId("task-item-t_running"));
    const cancelBtn = await screen.findByRole("button", { name: "取消任务" });
    fireEvent.click(cancelBtn);
    await waitFor(() =>
      expect(called).toContainEqual({ cmd: "task_cancel", taskId: "t_running" }),
    );

    // Select failed task & retry failed
    fireEvent.click(screen.getByTestId("task-item-t_failed"));
    const retryBtn = await screen.findByRole("button", { name: "重试失败步骤" });
    fireEvent.click(retryBtn);
    await waitFor(() =>
      expect(called).toContainEqual({ cmd: "task_retry_failed", taskId: "t_failed" }),
    );

    // Select completed task & open artifact
    fireEvent.click(screen.getByTestId("task-item-t_done"));
    const openBtn = await screen.findByRole("button", { name: "打开生成文档" });
    fireEvent.click(openBtn);
    expect(await screen.findByTestId("artifact-route")).toBeInTheDocument();
    expect(useTaskDrawerStore.getState().isOpen).toBe(false);
  });

  it("shows Cancel button and invokes task_cancel for paused and failed tasks", async () => {
    const cancelledIds: string[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "task_list") return TASKS;
      if (cmd === "task_get") {
        const { taskId } = args as { taskId: string };
        const task = TASKS.find((t) => t.id === taskId) ?? TASKS[0];
        return { task, steps: [] } as TaskDetailView;
      }
      if (cmd === "task_cancel") {
        const { taskId } = args as { taskId: string };
        cancelledIds.push(taskId);
        return { ...TASKS.find((t) => t.id === taskId)!, status: "cancelled" };
      }
      return undefined;
    });

    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: "t_paused" });
    renderWithProviders(<TaskDrawer />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    await screen.findByTestId("task-drawer");
    const cancelPausedBtn = await screen.findByRole("button", { name: "取消任务" });
    fireEvent.click(cancelPausedBtn);
    await waitFor(() => expect(cancelledIds).toContain("t_paused"));

    fireEvent.click(screen.getByTestId("task-item-t_failed"));
    const cancelFailedBtn = await screen.findByRole("button", { name: "取消任务" });
    fireEvent.click(cancelFailedBtn);
    await waitFor(() => expect(cancelledIds).toContain("t_failed"));
  });

  it("refreshes notes, usage and balance without refreshing unrelated practice data", () => {
    const qc = new QueryClient();
    const spy = vi.spyOn(qc, "invalidateQueries").mockResolvedValue();

    // Lecture notes should not invalidate practice or flashcards.
    applyTaskEventToCache(qc, {
      type: "completed",
      task: {
        ...TASKS[3],
        id: "t_notes",
        kind: "skill",
        skillId: "ks.learn.lecture-notes",
        scopeKind: "material",
        scopeId: "mat_1",
        status: "completed",
      },
      artifactId: "art_99",
    });

    const notesKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
    expect(notesKeys).toContainEqual(["artifacts"]);
    expect(notesKeys).toContainEqual(["usageSummary"]);
    expect(notesKeys).toContainEqual(["providerBalance"]);
    expect(notesKeys).not.toContainEqual(["questions"]);
    expect(notesKeys).not.toContainEqual(["flashcards"]);
    expect(notesKeys).not.toContainEqual(["knowledgePoints"]);
  });

  it("shows the exact skill checkpoint before approving the displayed step", async () => {
    const task: TaskView = { ...TASKS[0], status: "awaiting_approval" };
    const approve = vi.fn();
    mockIPC((cmd, args) => {
      if (cmd === "task_list") return [task];
      if (cmd === "task_get") return {
        task,
        steps: [{
          id: "review-1", taskId: task.id, ord: 1, title: "Outline",
          stepKey: "review", stepKind: "checkpoint", status: "paused",
          promptTokens: 0, completionTokens: 0, attempts: 1, errorCode: null, errorMessage: null,
          createdAt: 0, updatedAt: 0, checkpointPayloadJson: '{"draft":"Check this summary"}',
        }],
      } satisfies TaskDetailView;
      if (cmd === "task_approve_checkpoint") {
        approve(args);
        return { ...task, status: "running" };
      }
      return undefined;
    });
    await i18n.changeLanguage("en-US");
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: task.id });
    renderWithProviders(<TaskDrawer />);
    await screen.findByText(/Check this summary/);
    fireEvent.click(screen.getByRole("button", { name: "Approve and continue" }));
    await waitFor(() => expect(approve).toHaveBeenCalledWith(
      expect.objectContaining({ taskId: task.id, stepId: "review-1" }),
    ));
  });

  it("renders awaiting_approval badge cleanly and enables Cancel without interrupted notice or Resume", async () => {
    const awaitingTask: TaskView = {
      id: "t_awaiting",
      kind: "skill",
      skillId: "ks.learn.lecture-notes",
      scopeKind: "course",
      scopeId: "c1",
      title: "Notes checkpoint",
      status: "awaiting_approval",
      totalSteps: 3,
      completedSteps: 2,
      progressPct: 67,
      actualPromptTokens: 1200,
      actualCompletionTokens: 500,
      actualCostCny: 0.004,
      errorCode: null,
      errorMessage: null,
      artifactId: null,
      createdAt: 1400,
      updatedAt: 2400,
    };

    const called: Array<{ cmd: string; taskId?: string }> = [];
    mockIPC((cmd, args) => {
      if (cmd === "task_list") return [awaitingTask];
      if (cmd === "task_get") {
        return { task: awaitingTask, steps: [] } as TaskDetailView;
      }
      if (cmd === "task_cancel" || cmd === "task_resume") {
        const { taskId } = args as { taskId: string };
        called.push({ cmd, taskId });
        return { ...awaitingTask, status: "cancelled" };
      }
      return undefined;
    });

    await i18n.changeLanguage("en-US");
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: "t_awaiting" });

    renderWithProviders(<TaskDrawer />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    await screen.findByTestId("task-drawer");
    expect((await screen.findAllByText("Awaiting approval")).length).toBeGreaterThanOrEqual(2);
    expect(screen.queryByText("tasks.status.awaiting_approval")).toBeNull();
    expect(screen.queryByTestId("task-interrupted-notice")).toBeNull();
    expect(screen.queryByRole("button", { name: "Resume" })).toBeNull();

    const cancelBtn = screen.getByRole("button", { name: "Cancel" });
    expect(cancelBtn).toBeEnabled();
    fireEvent.click(cancelBtn);
    await waitFor(() =>
      expect(called).toContainEqual({ cmd: "task_cancel", taskId: "t_awaiting" }),
    );
    expect(called.some((c) => c.cmd === "task_resume")).toBe(false);
  });

  it("invalidates homeDashboardSummary across lifecycle events and closes 6-stage learning skill cache gaps while keeping lecture-notes strictly scoped", () => {
    const qc = new QueryClient();
    const spy = vi.spyOn(qc, "invalidateQueries").mockResolvedValue();

    // 1. started / failed / cancelled lifecycle events always refresh homeDashboardSummary
    for (const evType of ["started", "failed", "cancelled"] as const) {
      spy.mockClear();
      if (evType === "started") {
        applyTaskEventToCache(qc, {
          type: "started",
          task: { ...TASKS[1], status: "running" },
        });
      } else if (evType === "failed") {
        applyTaskEventToCache(qc, {
          type: "failed",
          task: { ...TASKS[2], status: "failed" },
          code: "http",
          message: "timeout",
        });
      } else {
        applyTaskEventToCache(qc, {
          type: "cancelled",
          task: { ...TASKS[1], status: "cancelled" },
        });
      }
      const lifecycleKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
      expect(lifecycleKeys).toContainEqual(["homeDashboardSummary"]);
    }

    // 2. ks.learn.extract-kp adds prereqCheck + homeDashboardSummary
    spy.mockClear();
    applyTaskEventToCache(qc, {
      type: "completed",
      task: {
        ...TASKS[3],
        id: "t_kp",
        skillId: "ks.learn.extract-kp",
        status: "completed",
      },
      artifactId: null,
    });
    const kpKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
    expect(kpKeys).toContainEqual(["knowledgePoints"]);
    expect(kpKeys).toContainEqual(["knowledgeGraph"]);
    expect(kpKeys).toContainEqual(["prereqCheck"]);
    expect(kpKeys).toContainEqual(["artifacts"]);
    expect(kpKeys).toContainEqual(["homeDashboardSummary"]);

    // 3. ks.review.flashcards adds knowledgeGraph + homeDashboardSummary
    spy.mockClear();
    applyTaskEventToCache(qc, {
      type: "completed",
      task: {
        ...TASKS[3],
        id: "t_fc",
        skillId: "ks.review.flashcards",
        status: "completed",
      },
      artifactId: null,
    });
    const fcKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
    expect(fcKeys).toContainEqual(["flashcards"]);
    expect(fcKeys).toContainEqual(["reviewDueCards"]);
    expect(fcKeys).toContainEqual(["knowledgeGraph"]);
    expect(fcKeys).toContainEqual(["artifacts"]);
    expect(fcKeys).toContainEqual(["homeDashboardSummary"]);

    // 4. ks.mistakes.classify adds knowledgeGraph + prereqCheck + homeDashboardSummary
    spy.mockClear();
    applyTaskEventToCache(qc, {
      type: "completed",
      task: {
        ...TASKS[3],
        id: "t_cls",
        skillId: "ks.mistakes.classify",
        status: "completed",
      },
      artifactId: null,
    });
    const clsKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
    expect(clsKeys).toContainEqual(["mistakes"]);
    expect(clsKeys).toContainEqual(["knowledgeGraph"]);
    expect(clsKeys).toContainEqual(["prereqCheck"]);
    expect(clsKeys).toContainEqual(["artifacts"]);
    expect(clsKeys).toContainEqual(["homeDashboardSummary"]);

    // Lecture notes refresh artifacts without refreshing unrelated learning data.
    spy.mockClear();
    applyTaskEventToCache(qc, {
      type: "completed",
      task: {
        ...TASKS[3],
        id: "t_notes_strict",
        skillId: "ks.learn.lecture-notes",
        status: "completed",
      },
      artifactId: "art_notes_strict",
    });
    const strictNotesKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
    expect(strictNotesKeys).toContainEqual(["artifacts"]);
    expect(strictNotesKeys).toContainEqual(["homeDashboardSummary"]);
    expect(strictNotesKeys).not.toContainEqual(["questions"]);
    expect(strictNotesKeys).not.toContainEqual(["flashcards"]);
    expect(strictNotesKeys).not.toContainEqual(["knowledgePoints"]);
  });
});
