import { QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HomeBentoWidgets } from "@/features/home/HomeBentoWidgets";
import {
  computeFocusStreak,
  FOCUS_TELEMETRY_STORAGE_KEY,
  getFocusTelemetrySnapshot,
  parseFocusTelemetryState,
  reconcileExternalPomodoroCompletion,
  recordFocusSessionCompletion,
  UI_STYLE_STORAGE_KEY,
} from "@/features/home/homeUiBridge";
import type { PlanDailyTaskView } from "@/lib/ipc";
import { createTestQueryClient, renderWithProviders } from "@/test/testUtils";

function baseProps() {
  return {
    completedTodayCount: 0,
    totalTodayCount: 2,
    coursesCount: 2,
    materialsCount: 5,
    plansCount: 1,
    artifactsCount: 3,
    todayTokens: 1200,
    totalRequests: 4,
    providerSummaryLabel: "DeepSeek",
    activeTaskCount: 0,
    onOpenQuickClip: vi.fn(),
    onOpenObsidianSync: vi.fn(),
    onOpenTaskDrawer: vi.fn(),
  };
}

describe("HomeBentoWidgets Pomodoro focus telemetry closure", () => {
  afterEach(() => {
    cleanup();
    clearMocks();
    vi.useRealTimers();
    vi.restoreAllMocks();
    window.localStorage.removeItem(UI_STYLE_STORAGE_KEY);
    window.localStorage.removeItem(FOCUS_TELEMETRY_STORAGE_KEY);
    delete document.documentElement.dataset.widgetStyle;
    delete document.documentElement.dataset.chromeLayout;
  });

  it("computes consecutive focus streaks and recovers cleanly from corrupt telemetry JSON", () => {
    expect(parseFocusTelemetryState("{corrupt!!")).toEqual({
      version: 1,
      byDate: {},
      pendingCompletionMinutes: null,
      pendingCompletionDateYmd: "",
    });

    const byDate = {
      "2026-12-11": { minutes: 25, sessions: 1 },
      "2026-12-12": { minutes: 45, sessions: 1 },
      "2026-12-13": { minutes: 15, sessions: 1 },
    };
    expect(computeFocusStreak(byDate, "2026-12-13")).toBe(3);
    // Yesterday keeps streak alive before today's first session
    expect(computeFocusStreak(byDate, "2026-12-14")).toBe(3);
    // Skipping a full day resets streak to 0
    expect(computeFocusStreak(byDate, "2026-12-15")).toBe(0);
  });

  it("reconciles external Pomodoro completion idempotently without double-counting", () => {
    const nowMs = new Date(2026, 11, 13, 14, 0, 0).getTime();
    const completedPomodoro = {
      presetMinutes: 25 as const,
      status: "completed" as const,
      remainingMs: 0,
      targetEndAtMs: null,
      completedSessionsToday: 1,
      lastSessionDateYmd: "2026-12-13",
    };

    expect(reconcileExternalPomodoroCompletion(completedPomodoro, nowMs)).toBe(true);
    expect(getFocusTelemetrySnapshot().byDate["2026-12-13"]).toEqual({
      minutes: 25,
      sessions: 1,
    });
    // Second call is a no-op
    expect(reconcileExternalPomodoroCompletion(completedPomodoro, nowMs)).toBe(false);
    expect(getFocusTelemetrySnapshot().byDate["2026-12-13"]).toEqual({
      minutes: 25,
      sessions: 1,
    });
  });

  it("records focus minutes & multi-day streak on Pomodoro completion and checks off today's next task via action banner", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(new Date(2026, 11, 13, 10, 0, 0));

    // Seed yesterday's focus session so completing today creates a 2-day streak
    recordFocusSessionCompletion(25, new Date(2026, 11, 12, 18, 0, 0).getTime(), 1);

    const todayTask: PlanDailyTaskView = {
      id: "dt-focus-1",
      planId: "p1",
      planTitle: "Finals Sprint",
      courseId: "c1",
      kpId: "kp1",
      kpTitle: "Eigenvalues",
      stage: "practice",
      title: "Practice Eigenvalues",
      scheduledDate: "2026-12-13",
      ord: 0,
      completed: false,
      createdAt: 1000,
      updatedAt: 1000,
    };

    const statusCalls: Array<{ taskId: string; completed: boolean }> = [];
    mockIPC((cmd, args) => {
      if (cmd === "plan_daily_task_update_status") {
        const payload = args as { taskId: string; completed: boolean };
        statusCalls.push(payload);
        return { ...todayTask, completed: payload.completed };
      }
      return undefined;
    });

    const queryClient = createTestQueryClient();
    queryClient.setQueryData(["todayTasks", "2026-12-13"], [todayTask]);
    render(
      <QueryClientProvider client={queryClient}>
        <MemoryRouter initialEntries={["/"]}>
          <HomeBentoWidgets {...baseProps()} />
        </MemoryRouter>
      </QueryClientProvider>,
    );

    // Before today's session completes: 0m today, 1-day streak alive from yesterday
    expect(screen.getByTestId("pomodoro-focus-telemetry")).toHaveTextContent(
      "今日专注 0 分钟 · 连续 1 天",
    );
    expect(screen.queryByTestId("pomodoro-completion-banner")).not.toBeInTheDocument();

    // Select 15m preset, start, and advance to completion
    fireEvent.click(screen.getByTestId("pomodoro-preset-15"));
    fireEvent.click(screen.getByTestId("pomodoro-start-pause-btn"));
    act(() => {
      vi.advanceTimersByTime(15 * 60 * 1000 + 1000);
    });

    expect(screen.getByTestId("pomodoro-focus-telemetry")).toHaveTextContent(
      "今日专注 15 分钟 · 连续 2 天",
    );
    const banner = screen.getByTestId("pomodoro-completion-banner");
    expect(banner).toHaveTextContent("已记录 +15 分钟专注（连续 2 天）");

    // Verify localStorage persistence
    const persisted = JSON.parse(
      window.localStorage.getItem(FOCUS_TELEMETRY_STORAGE_KEY) ?? "{}",
    ) as { byDate: Record<string, { minutes: number; sessions: number }> };
    expect(persisted.byDate["2026-12-13"]).toEqual({ minutes: 15, sessions: 1 });

    // Click "Log & Check Off Today Task" action button
    const checkoffBtn = screen.getByTestId("pomodoro-checkoff-task-btn");
    expect(checkoffBtn).toHaveTextContent("Practice Eigenvalues");
    fireEvent.click(checkoffBtn);

    await waitFor(() =>
      expect(statusCalls).toEqual([{ taskId: "dt-focus-1", completed: true }]),
    );
    expect(screen.queryByTestId("pomodoro-completion-banner")).not.toBeInTheDocument();
    expect(screen.getByTestId("pomodoro-checkoff-feedback")).toHaveTextContent(
      "Practice Eigenvalues",
    );
  });

  it("handles completion banner gracefully when no incomplete today tasks exist", () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(new Date(2026, 11, 13, 11, 0, 0));

    renderWithProviders(
      <HomeBentoWidgets {...baseProps()} totalTodayCount={0} completedTodayCount={0} />,
    );

    fireEvent.click(screen.getByTestId("pomodoro-preset-15"));
    fireEvent.click(screen.getByTestId("pomodoro-start-pause-btn"));
    act(() => {
      vi.advanceTimersByTime(15 * 60 * 1000 + 1000);
    });

    const checkoffBtn = screen.getByTestId("pomodoro-checkoff-task-btn");
    expect(checkoffBtn).toHaveTextContent("记录并勾选今日任务");
    fireEvent.click(checkoffBtn);

    expect(screen.queryByTestId("pomodoro-completion-banner")).not.toBeInTheDocument();
    expect(screen.getByTestId("pomodoro-checkoff-feedback")).toHaveTextContent("本次专注已记录");
  });
});
