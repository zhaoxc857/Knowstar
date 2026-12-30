import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useLocation } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TaskDrawer } from "@/components/TaskDrawer";
import i18n from "@/i18n";
import type { TaskView } from "@/lib/ipc";
import type { AgentRun, AgentSettings } from "@/lib/workspaceAgentIpc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { AgentGuides } from "./AgentGuides";
import { AgentPreferences, AgentReminders } from "./AgentPreferences";

const initialDrawer = useTaskDrawerStore.getState();

afterEach(() => {
  cleanup();
  clearMocks();
  vi.restoreAllMocks();
  vi.useRealTimers();
  useTaskDrawerStore.setState(initialDrawer);
});

const defaults: AgentSettings = {
  morning: false, evening: false, exam: false, due: false,
  morningHour: 8, eveningHour: 20, quietStart: 22, quietEnd: 7,
  maxDaily: 3, dailyTokens: 65536,
};

async function advance(ms: number) {
  await act(async () => { await vi.advanceTimersByTimeAsync(ms); });
}

async function renderPreferences() {
  vi.useFakeTimers();
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  const save = vi.fn((input: AgentSettings) => Promise.resolve(input));
  const reminders = vi.fn(() => [
    { kind: "due", day: "2026-12-29", count: 7 },
    { kind: "exam", day: "2026-12-29", count: 1 },
  ]);
  mockIPC((cmd, args) => {
    if (cmd === "workspace_agent_preferences") {
      const { input } = args as { input?: AgentSettings };
      return input ? save(input) : defaults;
    }
    if (cmd === "workspace_agent_reminders") return reminders();
    throw new Error("Unexpected command " + cmd);
  });
  renderWithProviders(<><AgentPreferences /><AgentReminders /></>);
  fireEvent.click(screen.getByText(i18n.t("workspaceControl.preferences")));
  await advance(10);
  const due = screen.getByRole("checkbox", { name: i18n.t("workspaceControl.due") });
  const submit = screen.getByRole("button", { name: i18n.t("workspaceControl.save") });
  return { due, submit, hidden, save, reminders };
}

describe("AgentPreferences and AgentReminders", () => {
  it("does not poll on startup, visibility changes or unsaved opt-ins", async () => {
    const { due, submit, save, reminders } = await renderPreferences();
    const toggles = screen.getAllByRole("checkbox");
    expect(toggles).toHaveLength(4);
    for (const toggle of toggles) expect(toggle).not.toBeChecked();
    expect(submit).toBeDisabled();
    await advance(120000);
    fireEvent.click(due);
    fireEvent(document, new Event("visibilitychange"));
    await advance(60000);
    expect(save).not.toHaveBeenCalled();
    expect(reminders).not.toHaveBeenCalled();
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("saves the daily budget, polls only when visible and stops after opt-out", async () => {
    const { due, submit, hidden, save, reminders } = await renderPreferences();
    hidden.mockReturnValue(true);
    fireEvent.click(due);
    fireEvent.change(screen.getByRole("spinbutton", { name: i18n.t("workspaceControl.dailyTokens") }),
      { target: { value: "12000" } });
    fireEvent.click(submit);
    await advance(10);
    expect(save).toHaveBeenCalledWith({ ...defaults, due: true, dailyTokens: 12000 });
    expect(screen.getByText(i18n.t("workspaceControl.saved"))).toBeVisible();
    await advance(60000);
    expect(reminders).not.toHaveBeenCalled();
    hidden.mockReturnValue(false);
    fireEvent(document, new Event("visibilitychange"));
    await advance(10);
    const notice = () => screen.queryByRole("status", { name: i18n.t("workspaceControl.preferences") });
    expect(screen.getByRole("link")).toHaveAccessibleName(i18n.t("workspaceControl.notice.due", { num: 7 }));
    expect(screen.getByRole("link")).toHaveAttribute("href", "/review-studio");
    fireEvent.click(screen.getByRole("button", { name: i18n.t("common.close") }));
    expect(notice()).toBeNull();
    await advance(60000);
    expect(notice()).toBeVisible();
    fireEvent.click(due);
    fireEvent.click(submit);
    await advance(10);
    expect(save).toHaveBeenLastCalledWith({ ...defaults, dailyTokens: 12000 });
    expect(notice()).toBeNull();
    fireEvent(document, new Event("visibilitychange"));
    await advance(120000);
    expect(reminders).toHaveBeenCalledTimes(2);
  });

  it("keeps failed edits retryable without activating reminders", async () => {
    const { due, submit, save, reminders } = await renderPreferences();
    save.mockRejectedValueOnce({ code: "invalid_input", message: "Invalid settings" });
    fireEvent.click(due);
    fireEvent.click(submit);
    await advance(60000);
    expect(screen.getByRole("alert")).toBeVisible();
    expect(due).toBeChecked();
    expect(submit).toBeEnabled();
    expect(reminders).not.toHaveBeenCalled();
  });
});

const guide: TaskView = {
  id: "guide-1", kind: "review_v1", skillId: null, scopeKind: "course", scopeId: "course-1",
  title: "Linear Algebra", status: "running", totalSteps: 7, completedSteps: 2, progressPct: 28,
  actualPromptTokens: 0, actualCompletionTokens: 0, actualCostCny: 0, errorCode: null,
  errorMessage: null, artifactId: null, createdAt: 1, updatedAt: 2,
};

describe("AgentGuides", () => {
  it("opens the linked task and refreshes its server progress after a session-scoped pause", async () => {
    const list = vi.fn().mockReturnValueOnce([guide]).mockReturnValue([{ ...guide, status: "paused", completedSteps: 3 }]);
    const pause = vi.fn().mockReturnValue({ ...guide, status: "paused" });
    mockIPC((cmd, args) => {
      if (cmd === "workspace_agent_guides") return list(args);
      if (cmd === "workspace_agent_pause_guide") return pause(args);
    });
    renderWithProviders(<AgentGuides sessionId="session-1" />);
    expect(await screen.findByText(i18n.t("tasks.status.running") + " · 2 / 7")).toBeVisible();
    expect(list).toHaveBeenCalledWith({ sessionId: "session-1" });
    fireEvent.click(screen.getByRole("button", { name: i18n.t("tasks.sidebarButton") }));
    expect(useTaskDrawerStore.getState()).toMatchObject({ isOpen: true, selectedTaskId: guide.id });
    const name = i18n.t("workspaceControl.pause");
    fireEvent.click(screen.getByRole("button", { name }));
    expect(await screen.findByText(i18n.t("tasks.status.paused") + " · 3 / 7")).toBeVisible();
    expect(pause).toHaveBeenCalledTimes(1);
    expect(pause).toHaveBeenCalledWith({ sessionId: "session-1", taskId: guide.id });
    expect(screen.queryByRole("button", { name })).toBeNull();
    expect(screen.queryByRole("link")).toBeNull();
  });

  it("keeps the last confirmed progress when a pause fails", async () => {
    mockIPC(cmd => {
      if (cmd === "workspace_agent_guides") return [guide];
      if (cmd === "workspace_agent_pause_guide") return Promise.reject({ code: "task_interrupted" });
    });
    renderWithProviders(<AgentGuides sessionId="session-1" />);
    const name = i18n.t("workspaceControl.pause");
    fireEvent.click(await screen.findByRole("button", { name }));
    expect(await screen.findByRole("alert")).toBeVisible();
    expect(screen.getByText(i18n.t("tasks.status.running") + " · 2 / 7")).toBeVisible();
    expect(screen.getByRole("button", { name })).toBeEnabled();
  });

  it("follows the current session to its encoded artifact link without leaking the previous task", async () => {
    mockIPC((cmd, args) => {
      if (cmd !== "workspace_agent_guides") return;
      if ((args as { sessionId: string }).sessionId === "session-1") return [guide];
      return [{ ...guide, id: "guide-2", title: "Calculus", status: "completed", completedSteps: 7,
        artifactId: "guide/2 ?preview" }];
    });
    const view = renderWithProviders(<AgentGuides sessionId="session-1" />);
    expect(await screen.findByText(guide.title)).toBeVisible();
    view.rerender(<AgentGuides sessionId="session-2" />);
    expect(await screen.findByRole("link", { name: i18n.t("tasks.actions.openArtifact") }))
      .toHaveAttribute("href", "/artifacts/guide%2F2%20%3Fpreview");
    expect(screen.queryByText(guide.title)).toBeNull();
    expect(screen.queryByRole("button", { name: i18n.t("workspaceControl.pause") })).toBeNull();
  });
});

function LocationProbe() {
  const { pathname, search } = useLocation();
  return <output data-testid="location">{pathname + search}</output>;
}

function renderDrawer(...statuses: TaskView["status"][]) {
  const tasks = statuses.map(status => ({
    ...guide, kind: "workspace_agent", id: "agent-" + status, status, title: "Agent " + status,
  }));
  const run = (task: TaskView): AgentRun => ({
    taskId: task.id, sessionId: "chat/1", attemptId: "attempt-1", seq: 1, userText: "Draft", message: "",
    status: task.status, phase: task.status, scope: { courseIds: ["course-1"], materialRevision: null },
    risk: "L2", intent: null, revision: 1, digest: "hash-1", expiresAt: null,
    changes: [], conflicts: [], omitted: [], days: [], receiptId: null, undoReceiptId: null, refs: [],
    model: "Tutor", tokens: 42, maxTokens: 8192, costCny: null, createdAt: 1, updatedAt: 2, errorCode: null,
  });
  const action = vi.fn();
  mockIPC((cmd, args) => {
    if (cmd === "task_list") return tasks;
    const task = tasks.find(t => t.id === (args as { taskId?: string })?.taskId);
    if (cmd === "task_get") return { task, steps: [] };
    if (cmd === "workspace_agent_get" && task) return run(task);
    if (cmd === "workspace_agent_action") {
      action(args);
      tasks[0] = { ...tasks[0], status: "queued" };
      return run(tasks[0]);
    }
  }, { shouldMockEvents: true });
  useTaskDrawerStore.getState().openDrawer(tasks[0].id);
  renderWithProviders(<><TaskDrawer /><LocationProbe /></>);
  return action;
}

describe("TaskDrawer agent controls", () => {
  it("filters pending previews and opens the originating session without approving", async () => {
    const action = renderDrawer("failed", "awaiting_approval");
    const filter = await screen.findByRole("button", { name: i18n.t("workspaceControl.awaiting_approval") });
    fireEvent.click(filter);
    expect(filter).toHaveAttribute("aria-pressed", "true");
    expect(screen.queryByText("Agent failed")).toBeNull();
    expect(screen.queryByRole("button", { name: i18n.t("tasks.actions.approve") })).toBeNull();
    fireEvent.click(await screen.findByRole("button", { name: i18n.t("workspaceControl.inspect") }));
    expect(screen.getByTestId("location")).toHaveTextContent("/playground?sessionId=chat%2F1&agentTask=agent-awaiting_approval");
    expect(useTaskDrawerStore.getState().isOpen).toBe(false);
    expect(action).not.toHaveBeenCalled();
  });

  it.each([
    ["failed", "tasks.actions.retryFailed", "retry"],
    ["paused", "tasks.actions.resume", "resume"],
  ] as const)("requires fresh cost consent for %s tasks", async (status, key, operation) => {
    const action = renderDrawer(status);
    const name = i18n.t(key);
    const confirm = i18n.t("common.confirm");
    fireEvent.click(await screen.findByRole("button", { name }));
    const consent = screen.getByRole("group", { name: confirm });
    expect(consent).toHaveTextContent(i18n.t("workspaceAgent.retryCost"));
    fireEvent.click(within(consent).getByRole("button", { name: i18n.t("common.cancel") }));
    expect(action).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name }));
    expect(action).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: confirm }));
    await waitFor(() => expect(action).toHaveBeenCalledTimes(1));
    expect(action).toHaveBeenCalledWith({ input: { taskId: "agent-" + status, action: operation } });
  });
});
