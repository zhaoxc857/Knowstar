import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { TaskView } from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { AppShell } from "./AppShell";

function makeTask(id: string, status: TaskView["status"]): TaskView {
  return {
    id,
    kind: "skill",
    skillId: "ks.learn.lecture-notes",
    scopeKind: "course",
    scopeId: "c1",
    title: `Task ${id}`,
    status,
    totalSteps: 2,
    completedSteps: status === "completed" ? 2 : 1,
    progressPct: status === "completed" ? 100 : 50,
    actualPromptTokens: 100,
    actualCompletionTokens: 50,
    actualCostCny: 0.001,
    errorCode: null,
    errorMessage: null,
    artifactId: null,
    createdAt: 1000,
    updatedAt: 1000,
  };
}

describe("AppShell sidebar tasks trigger & badge", () => {
  afterEach(() => {
    clearMocks();
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
  });

  it("displays active task count on sidebar-tasks-badge and opens TaskDrawer on click", async () => {
    const tasks: TaskView[] = [
      makeTask("t_run", "running"),
      makeTask("t_pause", "paused"),
      makeTask("t_queue", "queued"),
      makeTask("t_done", "completed"),
      makeTask("t_fail", "failed"),
    ];

    mockIPC((cmd) => {
      if (cmd === "settings_get") {
        return { uiLang: "zh-CN", outputLang: null, theme: "light", roles: {} };
      }
      if (cmd === "task_list") return tasks;
      if (cmd === "task_get") return { task: tasks[0], steps: [] };
      if (cmd === "providers_list") return [];
      if (cmd === "usage_summary") {
        return {
          todayPromptTokens: 0,
          todayCompletionTokens: 0,
          todayCostCny: 0,
          totalPromptTokens: 0,
          totalCompletionTokens: 0,
          totalCostCny: 0,
          totalRequests: 0,
        };
      }
      return undefined;
    });

    renderWithProviders(<AppShell />, { route: "/", path: "/" });

    const badge = await screen.findByTestId("sidebar-tasks-badge");
    expect(badge).toHaveTextContent("3");

    expect(screen.queryByTestId("task-drawer")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("sidebar-tasks-trigger"));

    expect(await screen.findByTestId("task-drawer")).toBeInTheDocument();
    expect(await screen.findByRole("heading", { name: "Task t_run" })).toBeInTheDocument();
    expect(useTaskDrawerStore.getState().isOpen).toBe(true);
  });
});
