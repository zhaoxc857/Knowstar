import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MemoryRouter, Route } from "react-router";
import i18n from "@/i18n";
import type { TaskDetailView, TaskView } from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { createTestQueryClient, renderWithProviders } from "@/test/testUtils";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { cancelTaskAndRefresh, applyTaskEventToCache, applyTaskUpdateToCache, TaskDrawer } from "./TaskDrawer";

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
  it("shows one task once, with its overall progress and readable steps alongside a finished import", async () => {
    const task = { ...TASKS[1], kind: "review_v1", title: "复习讲义", progressPct: 54 };
    const step = { id: "draft", ord: 1, title: "撰写讲义", stepKind: "compose", status: "running", updatedAt: Date.now() };
    mockIPC((cmd) => {
      if (cmd === "task_list") return [task];
      if (cmd === "task_get") return { task, steps: [step] };
      if (cmd === "skill_list") return [{
        id: task.skillId, source: "builtin", stage: "review", scope: ["course"], name: { "zh-CN": task.title },
      }];
    });
    const qc = createTestQueryClient();
    materialImportQueue(qc).batches.setState([{
      id: 1, courseId: null, enableVision: false, state: "completed", current: 17, total: 17,
      fileName: "N10.pdf", progress: null, failures: [], ready: [], bundling: false,
    }], true);
    useTaskDrawerStore.getState().openDrawer(task.id);
    render(<QueryClientProvider client={qc}><MemoryRouter><TaskDrawer /></MemoryRouter></QueryClientProvider>);
    const timelineStep = await screen.findByTestId("task-step-draft");
    expect(screen.getByText("共 2 项")).toBeVisible();
    expect(screen.getByText("N10.pdf")).toBeVisible();
    expect(screen.getByText(task.title)).toBeVisible();
    expect(screen.getByRole("progressbar", { name: task.title })).toHaveValue(54);
    expect(screen.getByText("已完成 1 / 3 步")).toBeVisible();
    expect(timelineStep).toHaveTextContent("2. 撰写讲义");
    expect(timelineStep).toHaveTextContent("执行中");
    expect(timelineStep).not.toHaveTextContent("compose");
    fireEvent.click(screen.getByRole("button", { name: "移除导入记录" }));
    expect(screen.queryByTestId("import-task-list")).toBeNull();
    expect(screen.getByText("共 1 项")).toBeVisible();
    expect(timelineStep).toBeVisible();
  });

  it("keeps live progress when a stale detail response arrives, then accepts newer progress", async () => {
    const task = { ...TASKS[1], progressPct: 54 };
    const later = { ...task, progressPct: 80, updatedAt: task.updatedAt + 1 };
    mockIPC((cmd) => {
      if (cmd === "task_list") return [task];
      if (cmd === "task_get") return { task: TASKS[1], steps: [] };
    });
    const qc = createTestQueryClient();
    useTaskDrawerStore.getState().openDrawer(task.id);
    render(<QueryClientProvider client={qc}><MemoryRouter><TaskDrawer /></MemoryRouter></QueryClientProvider>);
    await screen.findByText("暂无步骤记录。");
    expect(screen.getByRole("progressbar")).toHaveValue(54);
    act(() => { qc.setQueryData(["task", task.id], { task: later, steps: [] }); });
    await waitFor(() => expect(screen.getByRole("progressbar")).toHaveValue(80));
  });

  it.each([
    { language: "zh-CN", prompt: 0, cost: 0, label: "用量未知", note: "请以服务商记录为准" },
    { language: "en-US", prompt: 123, cost: 0.006, label: "Recorded: 123", note: "Check your provider" },
  ])("distinguishes reported usage from the final review bill in $language", async ({ language, prompt, cost, label, note }) => {
    const task = {
      ...TASKS[3], kind: "review_v1", actualPromptTokens: prompt, actualCompletionTokens: 0, actualCostCny: cost,
    };
    mockIPC((cmd) => cmd === "task_list" ? [task] : { task, steps: [] });
    await i18n.changeLanguage(language);
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: task.id });
    renderWithProviders(<TaskDrawer />);
    await screen.findByTestId("task-item-" + task.id);
    expect(screen.getByText(new RegExp(label))).toBeVisible();
    expect(screen.getByText(new RegExp(note))).toBeVisible();
    expect(screen.queryByText(/已消耗 0 输入|^Cost ¥/)).toBeNull();
    if (cost) expect(screen.getByText("Estimated subtotal ¥0.0060")).toBeVisible();
    else expect(screen.queryByText(/¥0/)).toBeNull();
  });

  it("coalesces a review channel completion and a global update, ignoring stale starts", () => {
    const qc = new QueryClient();
    const spy = vi.spyOn(qc, "invalidateQueries").mockResolvedValue();
    const task = { ...TASKS[3], kind: "review_v1", skillId: "ks.review.study-guide" };
    qc.setQueryData(["reviewDraft"], "student input");
    applyTaskEventToCache(qc, {type:"completed",task,artifactId:task.artifactId});
    applyTaskUpdateToCache(qc, { ...task });
    applyTaskEventToCache(qc, {type:"started", task:{...task,status:"running",updatedAt:task.updatedAt - 1}});
    for (const name of ["artifacts","artifact","tasks","homeDashboardSummary",
      "questions","knowledgePoints","knowledgeGraph","reviewGuideState"]) {
      expect(spy.mock.calls.filter(([f]) => f?.queryKey?.[0] === name)).toHaveLength(1);
    }
    expect(qc.getQueryData(["tasks"])).toEqual([task]);
    expect(qc.getQueryData(["reviewDraft"])).toBe("student input");
  });

  it("refreshes even if task polling returned the final row before the event", () => {
    const qc = new QueryClient();
    const task = { ...TASKS[3], kind: "review_v1" };
    qc.setQueryData(["tasks"], [task]);
    qc.setQueryData(["artifacts"], []);
    applyTaskUpdateToCache(qc, task);
    expect(qc.getQueryState(["artifacts"])?.isInvalidated).toBe(true);
  });

  it("refreshes a general version even if a later review step failed", () => {
    const qc = new QueryClient();
    const spy = vi.spyOn(qc,"invalidateQueries").mockResolvedValue();
    const task = {...TASKS[2], kind:"review_v1", artifactId:"published"};
    applyTaskEventToCache(qc, {type:"failed",task,code:"review_incomplete",message:"private"});
    expect(spy).toHaveBeenCalledWith({queryKey:["artifacts"]});
    expect(spy).toHaveBeenCalledWith({queryKey:["artifact"]});
    for (const key of ["questions", "knowledgePoints", "knowledgeGraph", "reviewGuideState"]) {
      expect(spy).toHaveBeenCalledWith({queryKey:[key]});
    }
  });

  it("never repopulates a replacement workspace from an old cancel response", async () => {
    const qc = new QueryClient();
    const task = { ...TASKS[1], kind: "review_v1" };
    mockIPC(() => task);
    const done = cancelTaskAndRefresh(qc, task.id);
    materialImportQueue(qc).workspace.setState({ generation: 1 });
    await done;
    expect(qc.getQueryData(["tasks"])).toBeUndefined();
  });

  it("distinguishes a rejected reply from a lost response and still requires one explicit retry", async () => {
    const task = { ...TASKS[0], kind: "review_v1", status: "failed", errorCode: "review_quote_stale" };
    const step = { id: "invalid", ord: 1, title: "第二批", status: "failed", stepKind: "compose",
      attempts: 1, errorCode: "review_usage_uncertain", reviewReplyRejected: true, errorMessage: "sensitive" };
    const sent = vi.fn();
    mockIPC((cmd) => {
      if (cmd === "task_list") return [task];
      if (cmd === "task_get") return { task, steps: [step] };
      if (cmd === "task_retry_failed") sent();
    });
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: task.id });
    renderWithProviders(<TaskDrawer />);
    expect(await screen.findByText(/已收到模型回复/)).toBeVisible();
    expect(screen.queryByText(/结果未知|sensitive/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "核对重试" }));
    expect(screen.getByRole("button", { name: "确认重发并继续" })).toBeEnabled();
    expect(sent).not.toHaveBeenCalled();
  });

  it("requires a fresh estimate when a price change blocks a send", async () => {
    const task = { ...TASKS[0], kind: "review_v1", status: "failed", errorCode: "review_quote_stale" };
    const step = { id: "tariff", ord: 1, title: "第二页", status: "failed", stepKind: "analysis",
      attempts: 1, errorCode: "review_quote_stale", errorMessage: "sensitive" };
    mockIPC((cmd) => cmd === "task_list" ? [task] : { task, steps: [step] });
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: task.id });
    renderWithProviders(<TaskDrawer />);
    await screen.findByTestId("task-step-tariff");
    expect(screen.queryByRole("button", { name: /核对重试|确认重发|重试失败步骤/ })).toBeNull();
    expect(screen.queryByText(/可能已计费|sensitive/)).toBeNull();
    expect(screen.getAllByText(/估算已失效/)[0]).toBeVisible();
  });

  it.each(["paused", "failed"] as const)("explains possible charges on %s reviews and keeps the published document", async (status) => {
    const task = { ...TASKS[3], kind: "review_v1", status, errorCode: "review_quote_stale", errorMessage: "sensitive" };
    const step = { id: "pending", ord: 0, title: "第一页", status, stepKind: "analysis",
      attempts: 1, errorCode: "review_usage_uncertain" };
    mockIPC((cmd) => cmd === "task_list" ? [task] : { task, steps: [step] });
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: task.id });
    renderWithProviders(<TaskDrawer />);
    await screen.findByTestId("task-item-" + task.id);
    expect(screen.queryByText("sensitive")).toBeNull();
    expect(await screen.findByText(/可能已计费/)).toBeVisible();
    expect(screen.queryByTestId("task-interrupted-notice")).toBeNull();
    expect(screen.queryByRole("button", { name: /继续恢复|重试失败步骤/ })).toBeNull();
    expect(screen.getByRole("button", { name: "打开生成文档" })).toBeEnabled();
  });

  it.each(["paused", "failed", "cancelled"] as const)("confirms only the interrupted send of a %s review", async (status) => {
    const task = { ...TASKS[0], kind: "review_v1", status, errorCode: "review_quote_stale" };
    const calls: unknown[] = [];
    const step = {
      id: "s-two", taskId: task.id, stepKey: "two", stepKind: "analysis", ord: 1,
      title: "第二批", status: "paused", attempts: 3, promptTokens: 10, completionTokens: 0,
      errorCode: "review_usage_uncertain", errorMessage: null, createdAt: 1, updatedAt: 2,
    };
    mockIPC((cmd, args) => {
      if (cmd === "task_list") return [task, TASKS[1]];
      if (cmd === "task_get") return (args as { taskId: string }).taskId === task.id
        ? { task, steps: [step] } : { task: TASKS[1], steps: [] };
      if (cmd === "task_retry_failed" || cmd === "task_resume") calls.push(args);
    });
    const open = { isOpen: true, selectedTaskId: task.id };
    useTaskDrawerStore.setState(open);
    renderWithProviders(<TaskDrawer />);
    const review = () => screen.findByRole("button", { name: "核对重试" });
    const confirm = () => screen.queryByRole("button", { name: "确认重发并继续" });
    fireEvent.click(await review());
    expect(screen.getByText(/保留已完成的结果/)).toBeVisible();
    expect(confirm()).toBeEnabled();
    act(() => useTaskDrawerStore.setState({ selectedTaskId: TASKS[1].id }));
    act(() => useTaskDrawerStore.setState(open));
    expect(confirm()).toBeNull();
    fireEvent.click(await review());
    fireEvent.keyDown(window, { key: "Escape" });
    act(() => useTaskDrawerStore.setState(open));
    expect(confirm()).toBeNull();
    fireEvent.click(await review());
    expect(calls).toHaveLength(0);
    const button = confirm()!;
    fireEvent.click(button);
    fireEvent.click(button);
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toMatchObject({ taskId: task.id, reviewStepId: "s-two", reviewAttempts: 3 });
  });

  it.each(["running", "failed"] as const)("does not resume cancellation with a %s step", async (status) => {
    const task = { ...TASKS[0], kind: "review_v1", status: "cancelled", errorCode: "cancelled" };
    const step = { id: "blocked", ord: 0, title: "未结算步骤", status, stepKind: "analysis", attempts: 1 };
    mockIPC((cmd) => cmd === "task_list" ? [task] : { task, steps: [step] });
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: task.id });
    renderWithProviders(<TaskDrawer />);
    await screen.findByText(/未结算步骤/);
    expect(screen.queryByRole("button", { name: /继续恢复|重试失败步骤/ })).toBeNull();
  });

  it("continues a cancelled review between sends without authorizing a resend", async () => {
    const task = { ...TASKS[0], kind: "review_v1", status: "cancelled", errorCode: "cancelled" };
    const calls: string[] = [];
    mockIPC((cmd) => {
      if (cmd === "task_list") return [task];
      if (cmd === "task_get") return { task, steps: [] };
      if (cmd === "task_retry_failed" || cmd === "task_resume") calls.push(cmd);
    });
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: task.id });
    renderWithProviders(<TaskDrawer />);
    fireEvent.click(await screen.findByRole("button", { name: "继续恢复" }));
    await waitFor(() => expect(calls).toEqual(["task_resume"]));
  });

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
    expect(screen.getByTestId("task-drawer")).toHaveTextContent("费用 ¥0.01");
    expect(screen.getByTestId("task-drawer")).not.toHaveTextContent(/tokens|4000|1500|0\.012/i);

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

  it.each([
    { kind: "skill", skillId: "ks.review.cram-sheet", chapter: true },
    { kind: "skill", skillId: "ks.review.study-guide", chapter: true },
    { kind: "review_v1", skillId: "ks.review.study-guide", chapter: false },
    { kind: "skill", skillId: "ks.learn.lecture-notes", chapter: false },
  ])("limits chapter confirmation to classic $kind/$skillId resumes", async ({ kind, skillId, chapter }) => {
    const task = { ...TASKS[0], kind, skillId };
    const calls: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "task_list") return [task];
      if (cmd === "task_get") return { task, steps: [] };
      if (cmd === "task_resume") {
        calls.push(args);
        return task;
      }
      return [];
    });
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: task.id });
    renderWithProviders(<TaskDrawer />);
    const resume = await screen.findByRole("button", { name: chapter ? "继续未完成的步骤" : "继续恢复" });
    if (chapter) expect(screen.getByText(/可能产生模型费用/)).toBeVisible();
    else expect(screen.queryByText(/可能产生模型费用/)).toBeNull();
    expect(calls).toEqual([]);
    fireEvent.click(resume);
    await waitFor(() => expect(calls).toHaveLength(1));
    if (chapter) expect(calls[0]).toMatchObject({ taskId: task.id, confirmChapter: true });
    else expect(calls[0]).not.toMatchObject({ confirmChapter: true });
  });

  it("lets the user read saved guide units before explicitly resuming paid work", async () => {
    const task = { ...TASKS[2], skillId: "ks.review.study-guide" };
    const detail: TaskDetailView = {
      task,
      steps: [],
      guideUnits: [
        { index: 0, materialTitle: "Notes", title: "Completed unit", contentMd: "Kept text" },
        { index: 1, materialTitle: "Notes", title: "Pending unit", contentMd: null },
      ],
    };
    const calls: string[] = [];
    mockIPC((cmd) => {
      if (cmd === "task_list") return [task];
      if (cmd === "task_get") return detail;
      if (cmd === "task_retry_failed") {
        calls.push(cmd);
        return task;
      }
      return undefined;
    });
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: task.id });
    renderWithProviders(<TaskDrawer />);
    fireEvent.click(await screen.findByRole("button", { name: /Completed unit/ }));
    expect(await screen.findByText("Kept text", {}, { timeout: 5000 })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Pending unit/ })).toBeDisabled();
    expect(screen.getByText(/可能产生模型费用/)).toBeInTheDocument();
    expect(calls).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "继续未完成的步骤" }));
    await waitFor(() => expect(calls).toEqual(["task_retry_failed"]));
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
    expect(await screen.findByText("Awaiting approval")).toBeVisible();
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
