import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HomePage } from "@/features/home/HomePage";
import type { PlanDailyTaskView } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";

describe("HomePage Today's Tasks widget", () => {
  afterEach(() => {
    clearMocks();
    vi.restoreAllMocks();
  });

  it("renders today's tasks checklist and toggles task completion", async () => {
    let tasks: PlanDailyTaskView[] = [
      {
        id: "dt1",
        planId: "p1",
        planTitle: "Finals Prep",
        courseId: "c1",
        kpId: "kp1",
        kpTitle: "Limits",
        stage: "practice",
        title: "Practice: Limits",
        scheduledDate: "2026-12-02",
        ord: 0,
        completed: false,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

    mockIPC((cmd, args) => {
      if (cmd === "material_list") return [];
      if (cmd === "home_today_tasks") return tasks;
      if (cmd === "plan_daily_task_update_status") {
        const { taskId, completed } = args as { taskId: string; completed: boolean };
        tasks = tasks.map((t) => (t.id === taskId ? { ...t, completed } : t));
        return tasks.find((t) => t.id === taskId);
      }
      return undefined;
    });

    renderWithProviders(<HomePage />);
    const row = await screen.findByTestId("today-task-dt1");
    const checkbox = row.querySelector('input[type="checkbox"]') as HTMLInputElement;
    expect(checkbox.checked).toBe(false);

    fireEvent.click(checkbox);
    await waitFor(() => {
      expect((screen.getByTestId("today-task-dt1").querySelector('input[type="checkbox"]') as HTMLInputElement).checked).toBe(true);
    });
  });

  it("displays an accessible alert when toggling today's task fails", async () => {
    const task: PlanDailyTaskView = {
      id: "dt_err",
      planId: "p1",
      planTitle: "Finals Prep",
      courseId: "c1",
      kpId: "kp1",
      kpTitle: "Limits",
      stage: "practice",
      title: "Practice: Limits",
      scheduledDate: "2026-12-02",
      ord: 0,
      completed: false,
      createdAt: 1000,
      updatedAt: 1000,
    };

    mockIPC((cmd) => {
      if (cmd === "material_list") return [];
      if (cmd === "home_today_tasks") return [task];
      if (cmd === "plan_daily_task_update_status") {
        throw { code: "db", message: "task update failed" };
      }
      return undefined;
    });

    renderWithProviders(<HomePage />);
    const row = await screen.findByTestId("today-task-dt_err");
    fireEvent.click(row.querySelector('input[type="checkbox"]')!);
    expect(await screen.findByRole("alert")).toHaveTextContent("task update failed");
  });
});
