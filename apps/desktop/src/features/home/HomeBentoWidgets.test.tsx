import { QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HomeBentoWidgets } from "@/features/home/HomeBentoWidgets";
import { PomodoroMini } from "@/features/pomodoro/PomodoroMini";
import { hidePomodoroWindow, showPomodoroWindow } from "@/features/pomodoro/pomodoroWindow";
import {
  completeExpiredPomodoroIfNeeded,
  computeFocusStreak,
  FOCUS_TELEMETRY_STORAGE_KEY,
  getFocusTelemetrySnapshot,
  parseFocusTelemetryState,
  POMODORO_STORAGE_KEY,
  recordFocusSessionCompletion,
  selectPomodoroPreset,
  startPausePomodoro,
  UI_STYLE_STORAGE_KEY,
} from "@/stores/uiStyleStore";
import type { PlanDailyTaskView } from "@/lib/ipc";
import { createTestQueryClient, renderWithProviders } from "@/test/testUtils";

vi.mock("@/features/pomodoro/pomodoroWindow", () => ({
  showPomodoroWindow: vi.fn(async () => {}),
  hidePomodoroWindow: vi.fn(async () => {}),
}));

function baseProps() {
  return {
    completedTodayCount: 0,
    totalTodayCount: 2,
    coursesCount: 2,
    materialsCount: 5,
    plansCount: 1,
    artifactsCount: 3,
    dailyCost: "≈ ¥0.12",
    providerSummaryLabel: "DeepSeek",
    activeTaskCount: 0,
    onOpenQuickClip: vi.fn(),
    onOpenObsidianSync: vi.fn(),
    onOpenTaskDrawer: vi.fn(),
  };
}

it("keeps the four library destinations available without empty counters or an empty bar", () => {
  renderWithProviders(
    <HomeBentoWidgets
      {...baseProps()}
      coursesCount={0}
      materialsCount={0}
      plansCount={0}
      artifactsCount={0}
    />,
  );

  expect(screen.getByTestId("bento-widget-libraryTelemetry")).toBeVisible();
  expect(screen.queryByTestId("bento-library-bar")).not.toBeInTheDocument();
  expect(screen.getByTestId("bento-widget-libraryTelemetry")).not.toHaveTextContent("0");
  for (const id of ["courses", "materials", "plans", "artifacts"]) {
    expect(screen.getByTestId(`bento-library-seg-${id}`)).toBeEnabled();
  }
});

describe("HomeBentoWidgets Pomodoro focus telemetry closure", () => {
  afterEach(() => {
    cleanup();
    clearMocks();
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.clearAllMocks();
    window.localStorage.removeItem(UI_STYLE_STORAGE_KEY);
    window.localStorage.removeItem("knowstar.panel.home.overview");
    window.localStorage.removeItem(POMODORO_STORAGE_KEY);
    window.localStorage.removeItem(FOCUS_TELEMETRY_STORAGE_KEY);
    delete document.documentElement.dataset.widgetStyle;
    delete document.documentElement.dataset.chromeLayout;
  });

  it("opens on a fresh focus session, never on resume, and mirrors both timer controls", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 11, 13, 14));
    renderWithProviders(<HomeBentoWidgets {...baseProps()} />);
    expect(showPomodoroWindow).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("pomodoro-start-pause-btn"));
    expect(showPomodoroWindow).toHaveBeenCalledTimes(1);
    const mini = renderWithProviders(<PomodoroMini />);
    act(() => { vi.advanceTimersByTime(30_000); });
    expect(screen.getByTestId("pomodoro-mini-countdown")).toHaveTextContent("24:30");
    fireEvent.click(screen.getByTestId("pomodoro-mini-start-pause-btn"));
    expect(screen.getByTestId("pomodoro-start-pause-btn")).toHaveTextContent("继续");
    fireEvent.click(screen.getByTestId("pomodoro-mini-hide"));
    expect(hidePomodoroWindow).toHaveBeenCalledTimes(1);
    mini.unmount();
    fireEvent.click(screen.getByTestId("pomodoro-start-pause-btn"));
    act(() => { vi.advanceTimersByTime(15_000); });
    expect(showPomodoroWindow).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("pomodoro-countdown")).toHaveTextContent("24:15");
    fireEvent.click(screen.getByTestId("pomodoro-show-mini"));
    expect(showPomodoroWindow).toHaveBeenCalledTimes(2);
    renderWithProviders(<PomodoroMini />);
    expect(screen.getByTestId("pomodoro-mini-countdown")).toHaveTextContent("24:15");
    fireEvent.click(screen.getByTestId("pomodoro-mini-reset-btn"));
    expect(screen.getByTestId("pomodoro-countdown")).toHaveTextContent("25:00");
    fireEvent.click(screen.getByTestId("pomodoro-mini-break"));
    expect(screen.getByTestId("pomodoro-countdown")).toHaveTextContent("05:00");
    fireEvent.click(screen.getByTestId("pomodoro-start-pause-btn"));
    act(() => { vi.advanceTimersByTime(300_000); });
    expect(screen.getByTestId("pomodoro-mini-countdown")).toHaveTextContent("00:00");
    expect(screen.getByTestId("pomodoro-start-pause-btn")).toHaveTextContent("开始专注");
    expect(screen.queryByTestId("pomodoro-completion-banner")).toBeNull();
    expect(showPomodoroWindow).toHaveBeenCalledTimes(2);
    fireEvent.click(screen.getByTestId("pomodoro-start-pause-btn"));
    expect(showPomodoroWindow).toHaveBeenCalledTimes(3);
    expect(screen.getByTestId("pomodoro-mini-countdown")).toHaveTextContent("25:00");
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

  it("completes expired Pomodoro and records focus telemetry atomically and idempotently without double-counting", () => {
    const startMs = new Date(2026, 11, 13, 14, 0, 0).getTime();
    const expiredMs = startMs + 25 * 60 * 1000;

    selectPomodoroPreset(25);
    startPausePomodoro(startMs);

    expect(completeExpiredPomodoroIfNeeded(expiredMs)).toBe(true);
    expect(getFocusTelemetrySnapshot().byDate["2026-12-13"]).toEqual({
      minutes: 25,
      sessions: 1,
    });
    // Second call is a no-op
    expect(completeExpiredPomodoroIfNeeded(expiredMs + 1000)).toBe(false);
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
      minutes: 20,
      locked: true,
      sourcePlanIds: ["p1", "p2"],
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
    const invalidate = vi.spyOn(queryClient, "invalidateQueries");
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
    expect(checkoffBtn).toHaveTextContent("20 分钟");
    expect(checkoffBtn).toHaveTextContent("已锁定");
    expect(checkoffBtn).toHaveTextContent("2 份计划");
    fireEvent.click(checkoffBtn);

    await waitFor(() =>
      expect(statusCalls).toEqual([{ taskId: "dt-focus-1", completed: true }]),
    );
    for (const key of ["planSchedule", "todayTasks", "homeDashboardSummary", "reviewPlanState"]) {
      expect(invalidate).toHaveBeenCalledWith({ queryKey: [key] });
    }
    expect(screen.queryByTestId("pomodoro-completion-banner")).not.toBeInTheDocument();
    expect(screen.getByTestId("pomodoro-checkoff-feedback")).toHaveTextContent(
      "Practice Eigenvalues",
    );
  });

  it("logs focus without checking off another date's cached task when today is empty", () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(new Date(2026, 11, 13, 11, 0, 0));
    const queryClient = createTestQueryClient();
    queryClient.setQueryDefaults(["todayTasks"], { gcTime: Infinity });
    queryClient.setQueryData(
      ["todayTasks", "2026-12-12"],
      [{ id: "other", title: "Yesterday", completed: false }],
    );
    queryClient.setQueryData(["todayTasks", "2026-12-13"], []);
    const calls: string[] = [];
    mockIPC((cmd) => {
      calls.push(cmd);
      return undefined;
    });
    render(
      <QueryClientProvider client={queryClient}>
        <MemoryRouter>
          <HomeBentoWidgets {...baseProps()} totalTodayCount={0} />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    fireEvent.click(screen.getByTestId("pomodoro-preset-15"));
    fireEvent.click(screen.getByTestId("pomodoro-start-pause-btn"));
    act(() => {
      vi.advanceTimersByTime(15 * 60 * 1000 + 1000);
    });
    const button = screen.getByTestId("pomodoro-checkoff-task-btn");
    expect(button).not.toHaveTextContent("Yesterday");
    fireEvent.click(button);
    expect(screen.getByTestId("pomodoro-checkoff-feedback")).toHaveTextContent("本次专注已记录");
    expect(calls).not.toContain("plan_daily_task_update_status");
    expect(calls).not.toContain("home_today_tasks");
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
