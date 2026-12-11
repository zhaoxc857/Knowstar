import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HomePage, formatLocalDateYmd } from "@/features/home/HomePage";
import { formatLocalDateYmd as formatPlanLocalDateYmd } from "@/features/plans/PlanSchedulePanel";
import type { PlanDailyTaskView, StudyPlan } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";

describe("HomePage Study Plans & Today's Tasks view", () => {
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

  it("renders only Study Plans and Today's Tasks without extra clutter cards", async () => {
    const plan: StudyPlan = {
      id: "plan-finals",
      title: "Calculus & Linear Algebra Finals",
      goal: "Master eigenvalues and series convergence",
      deadline: Date.parse("2026-12-25T00:00:00Z"),
      courseId: null,
      materialIds: ["m1", "m2"],
      createdAt: 1000,
      updatedAt: 1000,
    };

    mockIPC((cmd) => {
      if (cmd === "plan_list") return [plan];
      if (cmd === "course_list") return [];
      if (cmd === "home_today_tasks") return [];
      return undefined;
    });

    renderWithProviders(<HomePage />);
    expect(await screen.findByTestId("home-today-tasks-card")).toBeInTheDocument();
    expect(await screen.findByTestId("home-study-plans-card")).toBeInTheDocument();
    expect(await screen.findByTestId("home-plan-card-plan-finals")).toHaveTextContent(
      "Calculus & Linear Algebra Finals",
    );

    expect(screen.queryByTestId("home-quick-import-card")).not.toBeInTheDocument();
    expect(screen.queryByTestId("home-research-hub-card")).not.toBeInTheDocument();
    expect(screen.queryByTestId("home-stage-launcher-preview")).not.toBeInTheDocument();
  });

  it("formats local YYYY-MM-DD (avoiding UTC midnight shift) and passes local date to home_today_tasks", async () => {
    const localMidnightPlus30m = new Date(2026, 11, 10, 0, 30, 0);
    expect(formatLocalDateYmd(localMidnightPlus30m)).toBe("2026-12-10");
    expect(formatPlanLocalDateYmd(localMidnightPlus30m)).toBe("2026-12-10");

    let requestedDate: string | null | undefined;
    mockIPC((cmd, args) => {
      if (cmd === "plan_list") return [];
      if (cmd === "course_list") return [];
      if (cmd === "home_today_tasks") {
        requestedDate = (args as { date?: string | null })?.date;
        return [];
      }
      return undefined;
    });

    renderWithProviders(<HomePage />);
    await screen.findByTestId("home-today-tasks-card");
    await waitFor(() => expect(requestedDate).toBe(formatLocalDateYmd()));
  });
});
