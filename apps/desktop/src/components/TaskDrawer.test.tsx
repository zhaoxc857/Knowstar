import { QueryClient } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Route } from "react-router";
import i18n from "@/i18n";
import { dispatchAgentStreamEvent } from "@/lib/agentIpc";
import type { TaskDetailView, TaskView } from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { applyTaskEventToCache, resetTaskAgentStreams, TaskDrawer } from "./TaskDrawer";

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
    resetTaskAgentStreams();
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

  it("invalidates researchArtifacts and researchPapers caches when a task completes", () => {
    const qc = new QueryClient();
    const spy = vi.spyOn(qc, "invalidateQueries").mockResolvedValue();

    applyTaskEventToCache(qc, {
      type: "completed",
      task: {
        ...TASKS[1],
        id: "t_research",
        skillId: "ks.research.quick-card",
        scopeKind: "paper",
        scopeId: "paper_1",
        status: "completed",
        artifactId: "art_r1",
      },
      artifactId: "art_r1",
    });

    const invalidatedKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
    expect(invalidatedKeys).toContainEqual(["researchArtifacts"]);
    expect(invalidatedKeys).toContainEqual(["researchPapers"]);
    expect(invalidatedKeys).toContainEqual(["researchPaper"]);
    expect(invalidatedKeys).toContainEqual(["researchPaperByMaterial"]);
    expect(invalidatedKeys).toContainEqual(["usageSummary"]);
    expect(invalidatedKeys).toContainEqual(["providerBalance"]);
    expect(invalidatedKeys).not.toContainEqual(["knowledgePoints"]);
    expect(invalidatedKeys).not.toContainEqual(["flashcards"]);
  });

  it("scopes invalidation by skillId, kind, and scopeKind while preserving usage/balance and agent charter", () => {
    const qc = new QueryClient();
    const spy = vi.spyOn(qc, "invalidateQueries").mockResolvedValue();

    // 1. Learning lecture-notes skill should NOT invalidate research or practice/flashcards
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
    expect(notesKeys).not.toContainEqual(["researchPapers"]);
    expect(notesKeys).not.toContainEqual(["questions"]);
    expect(notesKeys).not.toContainEqual(["flashcards"]);
    expect(notesKeys).not.toContainEqual(["knowledgePoints"]);

    spy.mockClear();

    // 2. Research-project agent task maps to researchArtifacts + researchCharter + usageSummary + providerBalance
    applyTaskEventToCache(qc, {
      type: "completed",
      task: {
        ...TASKS[3],
        id: "t_agent_proj",
        kind: "agent",
        skillId: "topic-explorer",
        scopeKind: "research_project",
        scopeId: "proj_1",
        status: "completed",
      },
      artifactId: "art_topic",
    });

    const agentKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
    expect(agentKeys).toContainEqual(["researchArtifacts"]);
    expect(agentKeys).toContainEqual(["researchCharter"]);
    expect(agentKeys).toContainEqual(["usageSummary"]);
    expect(agentKeys).toContainEqual(["providerBalance"]);
    expect(agentKeys).not.toContainEqual(["knowledgePoints"]);
    expect(agentKeys).not.toContainEqual(["flashcards"]);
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
    expect(screen.queryByTestId("task-open-approval-btn")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Approve and continue" }));
    await waitFor(() => expect(approve).toHaveBeenCalledWith(
      expect.objectContaining({ taskId: task.id, stepId: "review-1" }),
    ));
  });

  it("renders awaiting_approval badge cleanly and enables Cancel without interrupted notice or Resume", async () => {
    const awaitingTask: TaskView = {
      id: "t_awaiting",
      kind: "skill",
      skillId: "ks.research.literature-scout",
      scopeKind: "research_project",
      scopeId: "proj_1",
      title: "Literature Scout Checkpoint",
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
      route: "/research/proj_1",
      path: "/research/:projectId",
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

  it("sets aria-modal=true, navigates to research project for awaiting_approval tasks, and invalidates scoped research agent caches", async () => {
    const qc = new QueryClient();
    const spy = vi.spyOn(qc, "invalidateQueries").mockResolvedValue();

    const expectedByAgent: Record<string, ReadonlyArray<readonly unknown[]>> = {
      "literature-scout": [
        ["researchScreening", "proj_9"],
        ["researchScoutTasks", "proj_9"],
        ["researchEvidence", "proj_9"],
        ["researchPapers"],
        ["researchProjects"],
        ["citationGraph"],
        ["synthesisBibPreview"],
      ],
      "research-design-advisor": [
        ["researchCharter", "proj_9"],
        ["researchManuscriptLint", "proj_9"],
      ],
      "dataset-architect": [["researchDatasetSpecs", "proj_9"]],
      "experiment-analyst": [
        ["researchExperimentPlans", "proj_9"],
        ["researchResultFacts", "proj_9"],
      ],
      "manuscript-drafter": [
        ["researchManuscript", "proj_9"],
        ["researchClaimAudits", "proj_9"],
        ["researchManuscriptLint", "proj_9"],
      ],
      "claim-citation-auditor": [
        ["researchClaimAudits", "proj_9"],
        ["researchManuscript", "proj_9"],
        ["researchManuscriptLint", "proj_9"],
      ],
    };

    for (const [agentId, expectedKeys] of Object.entries(expectedByAgent)) {
      spy.mockClear();
      applyTaskEventToCache(qc, {
        type: "completed",
        task: {
          ...TASKS[3],
          id: `t_${agentId}`,
          kind: "agent",
          skillId: agentId,
          scopeKind: "research_project",
          scopeId: "proj_9",
          status: "completed",
        },
        artifactId: null,
      });

      const keys = spy.mock.calls.map((c) => c[0]?.queryKey);
      for (const expectedKey of expectedKeys) {
        expect(keys).toContainEqual(expectedKey);
      }
      expect(keys).toContainEqual(["homeDashboardSummary"]);
      expect(keys).toContainEqual(["usageSummary"]);
      expect(keys).toContainEqual(["providerBalance"]);
      expect(keys).not.toContainEqual(["knowledgePoints"]);
      expect(keys).not.toContainEqual(["flashcards"]);
    }

    const awaitingTask: TaskView = {
      ...TASKS[0],
      id: "t_hitl_jump",
      kind: "agent",
      skillId: "literature-scout",
      scopeKind: "research_project",
      scopeId: "proj_hitl_42",
      status: "awaiting_approval",
      errorCode: null,
    };

    mockIPC((cmd) => {
      if (cmd === "task_list") return [awaitingTask];
      if (cmd === "task_get") return { task: awaitingTask, steps: [] } satisfies TaskDetailView;
      return undefined;
    });

    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: "t_hitl_jump" });
    renderWithProviders(<TaskDrawer />, {
      route: "/courses",
      path: "/courses",
      extraRoutes: [
        <Route
          key="researchProj"
          path="/research/:projectId"
          element={<div data-testid="research-project-approval-dest" />}
        />,
      ],
    });

    const dialog = await screen.findByTestId("task-drawer");
    expect(dialog).toHaveAttribute("aria-modal", "true");
    fireEvent.click(await screen.findByTestId("task-open-approval-btn"));
    expect(await screen.findByTestId("research-project-approval-dest")).toBeInTheDocument();
    expect(useTaskDrawerStore.getState().isOpen).toBe(false);
  });

  it("renders live research agent streaming text, collapsible thinking trace, and tool pills, clearing on completion", async () => {
    const scoutTask: TaskView = {
      ...TASKS[1],
      id: "t_scout_live",
      kind: "agent",
      skillId: "literature-scout",
      scopeKind: "research_project",
      scopeId: "proj_live",
      title: "Literature Scout · Sparse Attention",
      status: "running",
    };

    mockIPC((cmd) => {
      if (cmd === "task_list") return [scoutTask];
      if (cmd === "task_get") {
        return {
          task: scoutTask,
          steps: [
            {
              id: "step_scout_1",
              taskId: "t_scout_live",
              stepKey: "literature_scout",
              ord: 0,
              title: "Literature Scout",
              stepKind: "agent_loop",
              status: "running",
              promptTokens: 0,
              completionTokens: 0,
              attempts: 1,
              errorCode: null,
              errorMessage: null,
              createdAt: 1000,
              updatedAt: 2000,
            },
          ],
        } satisfies TaskDetailView;
      }
      return undefined;
    });

    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: "t_scout_live" });
    renderWithProviders(<TaskDrawer />, {
      route: "/research/proj_live",
      path: "/research/:projectId",
    });

    await screen.findByTestId("task-drawer");

    act(() => {
      dispatchAgentStreamEvent({
        taskId: "t_scout_live",
        stepId: "step_scout_1",
        agentId: "literature-scout",
        event: { kind: "turn_started", turn: 1 },
      });
      dispatchAgentStreamEvent({
        taskId: "t_scout_live",
        stepId: "step_scout_1",
        agentId: "literature-scout",
        event: { kind: "reasoning_delta", turn: 1, delta: "Querying arXiv and OpenAlex in parallel." },
      });
      dispatchAgentStreamEvent({
        taskId: "t_scout_live",
        stepId: "step_scout_1",
        agentId: "literature-scout",
        event: {
          kind: "tool_started",
          turn: 1,
          callId: "call_search_1",
          toolName: "search_academic_providers",
          argsPreview: '{"query":"sparse attention"}',
        },
      });
    });

    expect(await screen.findByTestId("task-live-agent-stream")).toBeInTheDocument();
    expect(screen.getByTestId("task-live-tool-call_search_1")).toHaveAttribute(
      "data-status",
      "running",
    );

    // Collapsible thinking trace opens on click
    expect(screen.queryByTestId("task-live-thinking-content")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("task-live-thinking-toggle"));
    expect(screen.getByTestId("task-live-thinking-content")).toHaveTextContent(
      "Querying arXiv and OpenAlex in parallel.",
    );

    // Tool completes + live output streams
    act(() => {
      dispatchAgentStreamEvent({
        taskId: "t_scout_live",
        stepId: "step_scout_1",
        agentId: "literature-scout",
        event: {
          kind: "tool_finished",
          turn: 1,
          callId: "call_search_1",
          toolName: "search_academic_providers",
          isError: false,
          denied: false,
          outputPreview: "Found 12 candidate papers",
        },
      });
      dispatchAgentStreamEvent({
        taskId: "t_scout_live",
        stepId: "step_scout_1",
        agentId: "literature-scout",
        event: { kind: "text_delta", turn: 1, delta: "Synthesizing 12 candidate papers." },
      });
    });

    expect(screen.getByTestId("task-live-tool-call_search_1")).toHaveAttribute(
      "data-status",
      "done",
    );
    expect(screen.getByTestId("task-live-text")).toHaveTextContent(
      "Synthesizing 12 candidate papers.",
    );

    // Completing task clears live streaming panel cleanly
    const qc = new QueryClient();
    act(() => {
      applyTaskEventToCache(qc, {
        type: "completed",
        task: { ...scoutTask, status: "completed" },
        artifactId: null,
      });
    });

    await waitFor(() =>
      expect(screen.queryByTestId("task-live-agent-stream")).not.toBeInTheDocument(),
    );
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

    // 5. ks.learn.lecture-notes remains strictly scoped (never invalidates questions, flashcards, knowledgePoints, or researchPapers)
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
    expect(strictNotesKeys).not.toContainEqual(["researchPapers"]);
    expect(strictNotesKeys).not.toContainEqual(["questions"]);
    expect(strictNotesKeys).not.toContainEqual(["flashcards"]);
    expect(strictNotesKeys).not.toContainEqual(["knowledgePoints"]);
  });

  it("invalidates literature-scout awaiting_approval HITL checkpoint once per (taskId, status) and syncs claim-citation-auditor, manuscript-drafter, and ks.research.* skills", async () => {
    const qc = new QueryClient();
    const spy = vi.spyOn(qc, "invalidateQueries").mockResolvedValue();

    const scoutTask: TaskView = {
      ...TASKS[1],
      id: "t_scout_hitl_dedup",
      kind: "agent",
      skillId: "literature-scout",
      scopeKind: "research_project",
      scopeId: "proj_hitl",
      title: "Literature Scout Run",
      status: "running",
    };

    // 1. Start running task -> seeds ["tasks"] cache
    applyTaskEventToCache(qc, {
      type: "started",
      task: scoutTask,
    });
    spy.mockClear();

    // 2. HITL checkpoint step_started transitions task to awaiting_approval and invalidates screening + citationGraph
    applyTaskEventToCache(qc, {
      type: "step_started",
      taskId: scoutTask.id,
      stepId: "step_hitl",
      stepKey: "hitl_screening_approval",
      title: "PRISMA Screening Approval",
      completedSteps: 1,
      totalSteps: 2,
    });

    const hitlKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
    expect(hitlKeys).toContainEqual(["researchScreening", "proj_hitl"]);
    expect(hitlKeys).toContainEqual(["researchScoutTasks", "proj_hitl"]);
    expect(hitlKeys).toContainEqual(["researchEvidence", "proj_hitl"]);
    expect(hitlKeys).toContainEqual(["citationGraph"]);
    expect(hitlKeys).toContainEqual(["researchProjects"]);
    expect(
      qc.getQueryData<TaskView[]>(["tasks"])?.find((t) => t.id === scoutTask.id)?.status,
    ).toBe("awaiting_approval");

    // 3. Duplicate (taskId, "awaiting_approval") notification MUST NOT double-fire research invalidations
    spy.mockClear();
    applyTaskEventToCache(qc, {
      type: "step_started",
      taskId: scoutTask.id,
      stepId: "step_hitl",
      stepKey: "hitl_screening_approval",
      title: "PRISMA Screening Approval",
      completedSteps: 1,
      totalSteps: 2,
    });
    const dupHitlKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
    expect(dupHitlKeys).not.toContainEqual(["researchScreening", "proj_hitl"]);
    expect(dupHitlKeys).not.toContainEqual(["citationGraph"]);

    // 4. Transitioning (taskId, "awaiting_approval") -> (taskId, "completed") fires once for completed, then deduplicates
    spy.mockClear();
    applyTaskEventToCache(qc, {
      type: "completed",
      task: { ...scoutTask, status: "completed" },
      artifactId: null,
    });
    const completedScoutKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
    expect(completedScoutKeys).toContainEqual(["researchScreening", "proj_hitl"]);
    expect(completedScoutKeys).toContainEqual(["citationGraph"]);

    spy.mockClear();
    applyTaskEventToCache(qc, {
      type: "completed",
      task: { ...scoutTask, status: "completed" },
      artifactId: null,
    });
    expect(spy.mock.calls.map((c) => c[0]?.queryKey)).not.toContainEqual([
      "researchScreening",
      "proj_hitl",
    ]);

    // 5. claim-citation-auditor & manuscript-drafter invalidate claim audits, manuscript, and manuscript lint
    for (const agentId of ["claim-citation-auditor", "manuscript-drafter"] as const) {
      spy.mockClear();
      applyTaskEventToCache(qc, {
        type: "completed",
        task: {
          ...TASKS[3],
          id: `t_verify_${agentId}`,
          kind: "agent",
          skillId: agentId,
          scopeKind: "research_project",
          scopeId: "proj_ms_1",
          status: "completed",
        },
        artifactId: null,
      });
      const agentKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
      expect(agentKeys).toContainEqual(["researchClaimAudits", "proj_ms_1"]);
      expect(agentKeys).toContainEqual(["researchManuscript", "proj_ms_1"]);
      expect(agentKeys).toContainEqual(["researchManuscriptLint", "proj_ms_1"]);
      expect(agentKeys).not.toContainEqual(["flashcards"]);
    }

    // 6. ks.research.* skills invalidate synthesisBibPreview, researchProjects, artifact detail, and paper caches
    for (const skillId of [
      "ks.research.compare-matrix",
      "ks.research.literature-review",
      "ks.research.peer-review",
      "ks.research.repro-checklist",
    ] as const) {
      spy.mockClear();
      applyTaskEventToCache(qc, {
        type: "completed",
        task: {
          ...TASKS[3],
          id: `t_skill_${skillId}`,
          kind: "skill",
          skillId,
          scopeKind: "paper",
          scopeId: "paper_77",
          status: "completed",
          artifactId: "art_77",
        },
        artifactId: "art_77",
      });
      const skillKeys = spy.mock.calls.map((c) => c[0]?.queryKey);
      expect(skillKeys).toContainEqual(["researchArtifacts"]);
      expect(skillKeys).toContainEqual(["artifacts"]);
      expect(skillKeys).toContainEqual(["artifact", "art_77"]);
      expect(skillKeys).toContainEqual(["researchPaper", "paper_77"]);
      expect(skillKeys).toContainEqual(["researchProjects"]);
      expect(skillKeys).toContainEqual(["synthesisBibPreview"]);
      expect(skillKeys).not.toContainEqual(["questions"]);
    }
  });
});
